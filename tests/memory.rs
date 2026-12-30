//! M1 to M7 with a whole server.

mod common;

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{Local, TempFolder};
use match_engine_server::disk::{Disk, Folder};
use match_engine_server::server::Parts;
use serde_json::json;

#[test]
fn m1_ratings_survive_a_stop() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let reference = client.play_duel("a", "b");
    client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
    server.stop().unwrap();
    let server = Local::start(&folder, json!({}));
    let top = server.client().ok(json!({ "do": "top", "format": "duel" }));
    let expected = json!([{ "player": "a", "rating": 1516 }, { "player": "b", "rating": 1484 }]);
    assert_eq!(top["players"], expected);
}

/// The client sends the result and never sees the answer. The next run knows.
#[test]
fn m2_a_result_counts_once_across_a_restart() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let counted = client.play_duel("a", "b");
    let unfinished = client.play_duel("c", "d");
    let report = json!({ "do": "result", "match": counted, "ranks": [1, 2] });
    client.send(report.clone());
    // Another client sees that it was saved; the first one hears nothing.
    let mut other = server.client();
    let rating = json!({ "do": "rating", "player": "a", "format": "duel" });
    while other.ok(rating.clone())["stored"] != json!(true) {}
    // Asking again tells what the lost answer said.
    let ratings = json!([
        [{ "player": "a", "before": 1500, "after": 1516 }],
        [{ "player": "b", "before": 1500, "after": 1484 }],
    ]);
    assert_eq!(other.ok(report)["ratings"], ratings);
    drop(client);
    server.stop().unwrap();

    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    let result = |reference, ranks| json!({ "do": "result", "match": reference, "ranks": ranks });
    for _ in 0..2 {
        let again = client.ok(result(&counted, [1, 2]));
        assert_eq!(again["result"], json!("already_counted"));
        assert_eq!(again["ratings"], ratings);
        client.refused(result(&counted, [2, 1]), "result_conflict");
        client.refused(result(&unfinished, [1, 2]), "match_lost");
    }
    client.refused(
        json!({ "do": "result", "match": counted, "ranks": [1, 2, 3] }),
        "wrong_number_of_sides",
    );
    assert_eq!(client.ok(rating)["rating"], json!(1516));
}

#[test]
fn m3_a_damaged_journal_stops_the_start_and_stays_as_it_is() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let reference = client.play_duel("a", "b");
    client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
    server.stop().unwrap();
    let path = folder.journal();
    let whole = std::fs::read(&path).unwrap();

    // Cut in the last record, as a crash would: accepted and reported.
    std::fs::write(&path, &whole[..whole.len() - 10]).unwrap();
    let server = Local::start(&folder, json!({}));
    let report = server.server.as_ref().unwrap().report().clone();
    let ignored = report.ignored.unwrap();
    assert_eq!(report.results, 0);
    let kept = std::fs::read(folder.data().join(&ignored.kept_in)).unwrap();
    assert!(whole[..whole.len() - 10].ends_with(&kept));
    assert_eq!(kept.len(), ignored.bytes);
    server.stop().unwrap();

    // A changed digit in the middle: refused, with the file and the line.
    let text = String::from_utf8(whole).unwrap();
    let bad = text.replace("1516", "1616");
    assert_ne!(bad, text);
    std::fs::write(&path, &bad).unwrap();
    let error = Local::start_with(&folder, json!({}), Parts::default())
        .err()
        .unwrap();
    assert!(error.contains("journal-000000000000.jsonl"), "{error}");
    assert!(error.contains("line 3: its checksum is wrong"), "{error}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
}

/// A backup program holds an old file, so that Windows does not delete it.
#[cfg(windows)]
#[test]
fn m5_an_old_file_that_somebody_holds_does_not_stop_the_server() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({ "limits": { "compact_after": 2 } }));
    let first = folder.journal();
    // Others may read and write, but not delete.
    let held = std::fs::File::options()
        .read(true)
        .share_mode(3)
        .open(&first)
        .unwrap();
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let mut play = || {
        let reference = client.play_duel("a", "b");
        client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
        client.ok(json!({ "do": "clear", "match": reference }));
    };
    for _ in 0..10 {
        play();
    }
    assert!(first.exists());
    drop(held);
    for _ in 0..4 {
        play();
    }
    assert!(!first.exists(), "it is tried again");
    server.stop().unwrap();
}

/// A real folder whose disk can be told to be full.
struct FullDisk {
    folder: Folder,
    is_full: Arc<AtomicBool>,
}

impl FullDisk {
    fn check(&self) -> io::Result<()> {
        if self.is_full.load(Ordering::SeqCst) {
            Err(io::ErrorKind::StorageFull.into())
        } else {
            Ok(())
        }
    }
}

impl Disk for FullDisk {
    fn names(&mut self) -> io::Result<Vec<String>> {
        self.folder.names()
    }
    fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        self.folder.read(name)
    }
    fn append(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if self.check().is_err() {
            // A full disk may still take a part.
            self.folder.append(name, &bytes[..bytes.len() / 2])?;
        }
        self.check()?;
        self.folder.append(name, bytes)
    }
    fn sync(&mut self, name: &str) -> io::Result<()> {
        self.folder.sync(name)
    }
    fn sync_folder(&mut self) -> io::Result<()> {
        self.folder.sync_folder()
    }
    fn truncate(&mut self, name: &str, bytes: u64) -> io::Result<()> {
        self.folder.truncate(name, bytes)
    }
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.folder.rename(from, to)
    }
    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.folder.remove(name)
    }
}

#[test]
fn m4_a_result_that_cannot_be_saved_is_not_acknowledged_and_the_server_stops() {
    let folder = TempFolder::new();
    let is_full = Arc::new(AtomicBool::new(false));
    let disk = FullDisk {
        folder: Folder::new(folder.data()),
        is_full: Arc::clone(&is_full),
    };
    let server = Local::start_with_disk(&folder, json!({}), Box::new(disk));
    let mut client = server.client();
    let mut watcher = server.client();
    watcher.ok(json!({ "do": "subscribe" }));
    client.ok(json!({ "do": "subscribe" }));
    let reference = client.play_duel("a", "b");
    is_full.store(true, Ordering::SeqCst);
    // As the program does, wait for the end from the beginning.
    let end = std::thread::spawn(move || server.wait());
    let result = json!({ "do": "result", "match": reference, "ranks": [1, 2] });
    // More requests are in line behind it. None of them is answered.
    client.send_bytes(format!("{result}\n{{\"do\":\"ping\"}}\n{result}\n").as_bytes());
    let answer = client.answer();
    assert_eq!(answer["error"]["code"], json!("storage_failed"));
    assert_eq!(client.read(), None);
    // Nobody was told about a result.
    while let Some(event) = watcher.read() {
        assert_ne!(event["event"], json!("match_ended"));
    }
    let error = end.join().unwrap().unwrap_err();
    assert!(error.contains("cannot save to journal-"), "{error}");

    // With space again, the next run starts and knows of no such result.
    let server = Local::start(&folder, json!({}));
    assert!(server.server.as_ref().unwrap().report().ignored.is_some());
    server.client().refused(result, "match_lost");
}

#[test]
fn m5_compacting_changes_nothing_that_can_be_seen() {
    let folder = TempFolder::new();
    let limits = json!({ "limits": { "compact_after": 3, "remember_results": 5 } });
    let mut played = Vec::new();
    let mut before = json!(null);
    for _ in 0..3 {
        let server = Local::start(&folder, limits.clone());
        let mut client = server.client();
        client.ok(json!({ "do": "subscribe" }));
        let top = json!({ "do": "top", "format": "duel" });
        if !played.is_empty() {
            assert_eq!(client.ok(top.clone()), before);
        }
        for _ in 0..7 {
            let reference = client.play_duel("a", "b");
            client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
            client.ok(json!({ "do": "clear", "match": reference }));
            played.push(reference);
        }
        // The engine of this run remembers longer than the store.
        for reference in played.iter().rev().take(5) {
            let again = json!({ "do": "result", "match": reference, "ranks": [1, 2] });
            assert_eq!(client.ok(again)["result"], json!("already_counted"));
        }
        let first = json!({ "do": "result", "match": played[0], "ranks": [1, 2] });
        if played.len() > 7 {
            client.refused(first, "match_too_old");
        }
        before = client.ok(top);
        server.stop().unwrap();
    }
    let files = std::fs::read_dir(folder.data()).unwrap().count();
    assert!(files <= 5, "{files} files, with the lock");
}

#[test]
fn m6_a_second_server_in_the_same_folder_is_refused() {
    let folder = TempFolder::new();
    let first = Local::start(&folder, json!({}));
    let second = Local::start_with(&folder, json!({}), Parts::default());
    assert!(second.err().unwrap().contains("another server"));
    first.stop().unwrap();
    Local::start(&folder, json!({}));
}

#[test]
fn m7_the_queue_matches_and_penalties_do_not_survive_and_that_is_said() {
    let folder = TempFolder::new();
    let changes = json!({ "penalties": { "left_early": 5 } });
    let server = Local::start(&folder, changes.clone());
    let old_run = server.run.clone();
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let playing = client.play_duel("a", "b");
    client.ok(json!({ "do": "left_early", "match": playing, "player": "b" }));
    client.join("c", "duel");
    server.stop().unwrap();

    let server = Local::start(&folder, changes);
    assert_ne!(server.run, old_run);
    let mut client = server.client();
    assert_eq!(client.ok(json!({ "do": "queue" }))["groups"], json!([]));
    assert_eq!(client.ok(json!({ "do": "matches" }))["matches"], json!([]));
    let penalty = client.ok(json!({ "do": "penalty", "player": "b" }));
    assert_eq!(penalty["points"], json!(0));
    client.refused(json!({ "do": "clear", "match": playing }), "other_run");
    client.refused(
        json!({ "do": "subscribe", "run": old_run, "from": 1 }),
        "events_other_run",
    );
    client.join("a", "duel");
    for document in [
        include_str!("../README.md"),
        include_str!("../docs/protocol.md"),
    ] {
        assert!(document.contains("The queue, the matches and the penalties are gone"));
    }
}
