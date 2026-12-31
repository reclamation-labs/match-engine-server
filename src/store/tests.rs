use std::sync::{Arc, Mutex};

use super::*;

/// A small generator of repeatable random numbers (xorshift).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }
}

/// How the computer stops.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Crash {
    /// Only the program dies. What was written is still there.
    Killed,
    /// Only what was flushed is sure to be there. Of the rest, any part.
    PowerCut,
}

#[derive(Clone, Default)]
struct Contents {
    written: Vec<u8>,
    flushed: Vec<u8>,
}

#[derive(Clone)]
enum NameChange {
    Add(String, usize),
    Rename(String, String),
    Remove(String),
}

#[derive(Default)]
struct Memory {
    contents: Vec<Contents>,
    names: BTreeMap<String, usize>,
    flushed_names: BTreeMap<String, usize>,
    unflushed: Vec<NameChange>,
    calls: usize,
    /// The call that fails, after doing a part of its work.
    fail_at: Option<usize>,
    failed: bool,
    /// Somebody holds the files, so that none can be removed.
    held: bool,
    random: u64,
}

fn change(names: &mut BTreeMap<String, usize>, change: &NameChange) {
    match change {
        NameChange::Add(name, at) => {
            names.insert(name.clone(), *at);
        }
        NameChange::Rename(from, to) => {
            if let Some(at) = names.remove(from) {
                names.insert(to.clone(), at);
            }
        }
        NameChange::Remove(name) => {
            names.remove(name);
        }
    }
}

impl Memory {
    fn begin(&mut self) -> io::Result<bool> {
        if self.failed {
            return Err(io::Error::other("used after a failure"));
        }
        self.calls += 1;
        self.failed = self.fail_at == Some(self.calls);
        Ok(self.failed)
    }

    fn end(&self) -> io::Result<()> {
        if self.failed {
            Err(io::Error::other("invented failure"))
        } else {
            Ok(())
        }
    }

    fn part(&mut self, whole: usize) -> usize {
        let mut random = Random(self.random);
        let part = random.below(whole + 1);
        self.random = random.0;
        part
    }

    fn rename_or_so(&mut self, what: NameChange) {
        change(&mut self.names, &what);
        self.unflushed.push(what);
    }

    /// What the next start finds.
    fn crash(&mut self, how: Crash) {
        if how == Crash::PowerCut {
            let kept = self.part(self.unflushed.len());
            let mut names = self.flushed_names.clone();
            for what in &self.unflushed[..kept] {
                change(&mut names, what);
            }
            self.names = names;
            for at in 0..self.contents.len() {
                let Contents { written, flushed } = self.contents[at].clone();
                let mut left = flushed.clone();
                if written.len() > flushed.len() {
                    let more = self.part(written.len() - flushed.len());
                    left.extend_from_slice(&written[flushed.len()..flushed.len() + more]);
                    // Some systems grow a file before its data is there.
                    if self.part(3) == 0 {
                        left.resize(left.len() + self.part(40), 0);
                    }
                }
                self.contents[at].written = left;
            }
        }
        // After a power cut, what is left is what is on the disk. After the
        // death of the program alone, nothing more is on the disk than before.
        if how == Crash::PowerCut {
            for contents in &mut self.contents {
                contents.flushed = contents.written.clone();
            }
            self.flushed_names = self.names.clone();
            self.unflushed.clear();
        }
        self.fail_at = None;
        self.failed = false;
    }
}

#[derive(Clone)]
struct MemoryDisk(Arc<Mutex<Memory>>);

impl MemoryDisk {
    fn new(seed: u64) -> Self {
        Self(Arc::new(Mutex::new(Memory {
            random: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            ..Memory::default()
        })))
    }

    fn with<T>(&self, action: impl FnOnce(&mut Memory) -> T) -> T {
        action(&mut self.0.lock().unwrap())
    }

    fn change_file(&self, name: &str, action: impl FnOnce(&mut Vec<u8>)) {
        self.with(|m| {
            let at = m.names[name];
            action(&mut m.contents[at].written);
        });
    }

    fn file(&self, name: &str) -> Vec<u8> {
        self.with(|m| m.contents[m.names[name]].written.clone())
    }

    fn files(&self) -> Vec<String> {
        self.with(|m| m.names.keys().cloned().collect())
    }

    /// A copy that shares nothing.
    fn copy(&self) -> Self {
        let copy = Self::new(1);
        for name in self.files() {
            copy.clone().append(&name, &self.file(&name)).unwrap();
        }
        copy.with(|m| m.crash(Crash::Killed));
        copy
    }
}

impl Disk for MemoryDisk {
    fn names(&mut self) -> io::Result<Vec<String>> {
        self.with(|m| {
            m.begin()?;
            m.end()?;
            Ok(m.names.keys().cloned().collect())
        })
    }

    fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        self.with(|m| {
            m.begin()?;
            m.end()?;
            let at = *m.names.get(name).ok_or(io::ErrorKind::NotFound)?;
            Ok(m.contents[at].written.clone())
        })
    }

    fn append(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.with(|m| {
            let fails = m.begin()?;
            let count = if fails {
                m.part(bytes.len())
            } else {
                bytes.len()
            };
            let at = match m.names.get(name) {
                Some(&at) => at,
                None => {
                    m.contents.push(Contents::default());
                    let at = m.contents.len() - 1;
                    m.rename_or_so(NameChange::Add(name.to_string(), at));
                    at
                }
            };
            m.contents[at].written.extend_from_slice(&bytes[..count]);
            m.end()
        })
    }

    fn sync(&mut self, name: &str) -> io::Result<()> {
        self.with(|m| {
            // It is not known whether a failed flush did its work.
            if !m.begin()? || m.part(1) == 1 {
                let at = m.names[name];
                m.contents[at].flushed = m.contents[at].written.clone();
            }
            m.end()
        })
    }

    fn sync_folder(&mut self) -> io::Result<()> {
        self.with(|m| {
            if !m.begin()? || m.part(1) == 1 {
                m.flushed_names = m.names.clone();
                m.unflushed.clear();
            }
            m.end()
        })
    }

    fn truncate(&mut self, name: &str, bytes: u64) -> io::Result<()> {
        self.with(|m| {
            if !m.begin()? || m.part(1) == 1 {
                let at = m.names[name];
                m.contents[at].written.truncate(bytes as usize);
                m.contents[at].flushed = m.contents[at].written.clone();
            }
            m.end()
        })
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.with(|m| {
            if !m.begin()? || m.part(1) == 1 {
                m.rename_or_so(NameChange::Rename(from.to_string(), to.to_string()));
            }
            m.end()
        })
    }

    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.with(|m| {
            if m.held {
                return Err(io::Error::other("somebody has it open"));
            }
            if !m.begin()? || m.part(1) == 1 {
                m.rename_or_so(NameChange::Remove(name.to_string()));
            }
            m.end()
        })
    }
}

fn open(disk: &MemoryDisk, compact_after: u64) -> Result<(Store, Report), StoreError> {
    Store::open(Box::new(disk.clone()), 1000, compact_after)
}

fn settled(run: &str, number: u64, before: i32) -> Settled {
    let change = |player: &str, before: i32, after: i32| Change {
        player: player.to_string(),
        before,
        after,
        skill: None,
    };
    Settled {
        reference: MatchRef {
            instance: run.to_string(),
            number,
        },
        format: "duel".to_string(),
        ranking: Ranking::from_places(&[1, 2]).unwrap(),
        list: Some("duel".to_string()),
        ratings: vec![
            vec![change("a \"quoted\" \u{2028} name", before, before + 1)],
            vec![change("b", -before, -before - 1)],
        ],
        at_s: 1_798_750_000,
    }
}

/// Settle matches 1 to `count` in one run. Match n makes the rating n.
fn fill(disk: &MemoryDisk, count: u64, compact_after: u64) -> String {
    let (mut store, _) = open(disk, compact_after).unwrap();
    let run = store.begin_run().unwrap();
    for number in 1..=count {
        store
            .settle(settled(&run, number, number as i32 - 1))
            .unwrap();
        store.compact_if_due().unwrap();
    }
    run
}

fn count(store: &Store) -> i32 {
    store
        .rating("duel", "a \"quoted\" \u{2028} name")
        .unwrap_or(0)
}

#[test]
fn m1_ratings_and_results_come_back() {
    let disk = MemoryDisk::new(1);
    let run = fill(&disk, 5, 1000);
    let (store, report) = open(&disk, 1000).unwrap();
    assert_eq!(count(&store), 5);
    assert_eq!(store.rating("duel", "b"), Some(-5));
    assert_eq!((report.players, report.results), (2, 5));
    assert_eq!(report.ignored, None);
    for number in 1..=5 {
        // With everything that was in it.
        let whole = settled(&run, number, number as i32 - 1);
        let found = store.remembered(&whole.reference);
        assert_eq!(found, Remembered::Counted(Arc::new(whole)));
    }
    let other = settled(&run, 6, 0).reference;
    assert_eq!(store.remembered(&other), Remembered::NotCounted);
}

/// The heart of the promise. The disk fails at every single call of a busy
/// time with many snapshots, the computer dies in two ways, and the next start
/// must find everything that was acknowledged, and at most the one result more
/// that was being saved. Then it must be able to go on.
#[test]
fn m1_m5_a_crash_at_any_moment_loses_nothing_acknowledged() {
    const RESULTS: u64 = 25;
    let mut crashes = 0;
    for how in [Crash::Killed, Crash::PowerCut] {
        for seed in 1..=12 {
            for fail_at in 1.. {
                let disk = MemoryDisk::new(seed * 1000 + fail_at as u64);
                disk.with(|m| m.fail_at = Some(fail_at));
                let mut saved = 0;
                let mut run = String::new();
                let result = (|| {
                    let (mut store, _) = open(&disk, 4)?;
                    run = store.begin_run()?;
                    for number in 1..=RESULTS {
                        store.settle(settled(&run, number, number as i32 - 1))?;
                        saved = number as i32;
                        store.compact_if_due()?;
                    }
                    Ok::<(), StoreError>(())
                })();
                if result.is_ok() {
                    // The failure would come after the end.
                    assert!(fail_at > 100, "{fail_at}");
                    break;
                }
                crashes += 1;
                let case = format!("{how:?}, seed {seed}, call {fail_at}");
                disk.with(|m| m.crash(how));

                let (mut store, report) = open(&disk, 4).unwrap_or_else(|e| panic!("{case}: {e}"));
                let found = count(&store);
                assert!(
                    found == saved || found == saved + 1,
                    "{case}: {saved} acknowledged, {found} found"
                );
                assert_eq!(report.results, found as usize, "{case}");
                // The one in between can be reported again.
                let next = settled(&run, saved as u64 + 1, saved);
                match store.remembered(&next.reference) {
                    Remembered::Counted(_) => assert_eq!(found, saved + 1, "{case}"),
                    _ => assert_eq!(found, saved, "{case}"),
                }
                // Going on, for a short or a longer time, until the power is
                // cut. What was found after the first crash was perhaps never
                // flushed, and now it must be.
                let more = seed as i32 % 10;
                let run = store.begin_run().unwrap();
                for number in 1..=more as u64 {
                    let before = found + number as i32 - 1;
                    store.settle(settled(&run, number, before)).unwrap();
                    store.compact_if_due().unwrap();
                }
                drop(store);
                disk.with(|m| m.crash(Crash::PowerCut));
                let (store, _) = open(&disk, 4).unwrap_or_else(|e| panic!("{case}: {e}"));
                assert_eq!(count(&store), found + more, "{case}");
            }
        }
    }
    assert!(crashes > 1000, "{crashes}");
}

/// The same while a folder left by a crash is being opened.
#[test]
fn m3_a_crash_while_recovering_loses_nothing() {
    for how in [Crash::Killed, Crash::PowerCut] {
        for torn in [0, 1, 30] {
            for fail_at in 1..40 {
                let disk = MemoryDisk::new(fail_at as u64);
                fill(&disk, 8, 4);
                let last = disk
                    .files()
                    .into_iter()
                    .rfind(|n| n.starts_with("j"))
                    .unwrap();
                disk.change_file(&last, |file| {
                    let line = line(&json!({ "never": "finished, and long enough to cut" }));
                    file.extend_from_slice(&line.as_bytes()[..torn]);
                });
                disk.with(|m| {
                    m.crash(Crash::Killed);
                    m.calls = 0;
                    m.fail_at = Some(fail_at);
                });
                let _ = open(&disk, 4).and_then(|(mut store, _)| store.begin_run());
                disk.with(|m| m.crash(how));
                let (store, _) = open(&disk, 4).unwrap();
                assert_eq!(count(&store), 8);
            }
        }
    }
}

/// The end is taken away, but not lost: nobody can say here whether a crash or
/// an interrupted copy cut it.
#[test]
fn m3_an_unfinished_last_record_is_moved_away_and_reported() {
    let disk = MemoryDisk::new(1);
    let run = fill(&disk, 3, 1000);
    let whole = disk.file("journal-000000000000.jsonl");
    let start = whole[..whole.len() - 1]
        .iter()
        .rposition(|&b| b == b'\n')
        .unwrap()
        + 1;
    for length in start..whole.len() {
        let copy = disk.copy();
        copy.change_file("journal-000000000000.jsonl", |f| f.truncate(length));
        let (mut store, report) = open(&copy, 1000).unwrap();
        assert_eq!(count(&store), 2);
        let name = "journal-000000000000.jsonl";
        let expected = (length > start).then(|| Ignored {
            file: name.to_string(),
            bytes: length - start,
            kept_in: format!("removed-from-{name}.1"),
        });
        assert_eq!(report.ignored, expected);
        if let Some(ignored) = expected {
            assert_eq!(copy.file(&ignored.kept_in), whole[start..length]);
        }
        // The match can be counted now, and the journal goes on.
        store.settle(settled(&run, 3, 2)).unwrap();
        let (store, report) = open(&copy, 1000).unwrap();
        assert_eq!(count(&store), 3);
        assert_eq!(report.ignored, None);
    }
    // A file that grew before its data arrived.
    let copy = disk.copy();
    copy.change_file("journal-000000000000.jsonl", |f| f.extend([0; 500]));
    let (store, report) = open(&copy, 1000).unwrap();
    assert_eq!(count(&store), 3);
    let ignored = report.ignored.unwrap();
    assert_eq!(copy.file(&ignored.kept_in), [0; 500]);
    // The next one gets another file.
    copy.change_file("journal-000000000000.jsonl", |f| f.extend(b"half"));
    let (_, report) = open(&copy, 1000).unwrap();
    let next = report.ignored.unwrap();
    assert_ne!(next.kept_in, ignored.kept_in);
    assert_eq!(copy.file(&next.kept_in), b"half");
    assert_eq!(copy.file(&ignored.kept_in), [0; 500]);
    // The same bytes again, as after a start that could not shorten the
    // journal, do not get one more file each time.
    let files = copy.files().len();
    for _ in 0..3 {
        copy.change_file("journal-000000000000.jsonl", |f| f.extend(b"half"));
        let (_, report) = open(&copy, 1000).unwrap();
        assert_eq!(report.ignored.unwrap().kept_in, next.kept_in);
    }
    assert_eq!(copy.files().len(), files);
}

/// Change every byte of every file. Either the start is refused and nothing is
/// touched, or nothing was lost.
#[test]
fn m3_any_other_damage_stops_the_start() {
    let disk = MemoryDisk::new(1);
    fill(&disk, 10, 4);
    let files = disk.files();
    assert_eq!(files.len(), 4, "two generations: {files:?}");
    let (newest_journal, newest_snapshot) = (&files[1], &files[3]);
    for name in [newest_journal, newest_snapshot] {
        for at in 0..disk.file(name).len() {
            for bit in [0x01, 0x20, 0x80] {
                let copy = disk.copy();
                copy.change_file(name, |f| f[at] ^= bit);
                let before = copy.file(name);
                match open(&copy, 4) {
                    Err(StoreError::Damaged { file, .. }) => assert_eq!(&file, name),
                    Err(error) => panic!("{name}, byte {at}: {error}"),
                    Ok(_) => panic!("{name}, byte {at}: the damage was not seen"),
                }
                assert_eq!(copy.file(name), before);
            }
        }
    }
}

#[test]
fn m3_missing_and_foreign_files_stop_the_start() {
    let disk = MemoryDisk::new(1);
    fill(&disk, 10, 4);
    let files = disk.files();
    let remove = |disk: &MemoryDisk, name: &str| disk.clone().remove(name).unwrap();
    let refused = |disk: &MemoryDisk| match open(disk, 4) {
        Err(error @ StoreError::Damaged { .. }) => error.to_string(),
        Err(error) => panic!("{error}"),
        Ok(_) => panic!("the damage was not seen"),
    };

    // The newest journal is gone.
    let copy = disk.copy();
    remove(&copy, &files[1]);
    assert!(refused(&copy).contains("missing"));

    // Without the newest snapshot, the generation before leads to the same.
    let copy = disk.copy();
    remove(&copy, &files[3]);
    assert_eq!(count(&open(&copy, 4).unwrap().0), 10);

    // Without both snapshots there is a gap.
    remove(&copy, &files[2]);
    assert!(refused(&copy).contains("missing"));

    // A line in the middle was cut out.
    let copy = disk.copy();
    copy.change_file(&files[1], |f| {
        let first = f.iter().position(|&b| b == b'\n').unwrap() + 1;
        let second = f[first..].iter().position(|&b| b == b'\n').unwrap() + 1;
        f.drain(first..first + second);
    });
    assert!(refused(&copy).contains("it should be record"));

    // Files of a later version.
    let copy = disk.copy();
    copy.change_file(&files[3], |f| {
        *f = line(&json!({ "snapshot": 3, "after": 8 })).into_bytes();
    });
    assert!(refused(&copy).contains("version 3"));
}

/// Every file knows its folder, so a file of another one is noticed even if
/// its name and its record numbers fit.
#[test]
fn m3_a_file_from_another_folder_stops_the_start() {
    let disks = [MemoryDisk::new(1), MemoryDisk::new(2)];
    disks.iter().for_each(|disk| {
        fill(disk, 10, 4);
    });
    let files = disks[0].files();
    assert_eq!(files, disks[1].files());
    // The newest generation. Older files are not read.
    for name in [&files[1], &files[3]] {
        let copy = disks[0].copy();
        copy.change_file(name, |f| *f = disks[1].file(name));
        match open(&copy, 4) {
            Err(error @ StoreError::Damaged { .. }) => {
                let text = error.to_string();
                assert!(text.contains("another data folder"), "{text}");
            }
            Err(error) => panic!("{error}"),
            Ok(_) => panic!("{name} was accepted"),
        }
    }
    // The id stays the same over compacting and restarts.
    let id = |disk: &MemoryDisk| open(disk, 4).unwrap().0.folder;
    let before = id(&disks[0]);
    fill(&disks[0], 10, 4);
    assert_eq!(id(&disks[0]), before);
    assert_ne!(id(&disks[1]), before);
}

/// An old file that somebody holds is no reason to stop. It goes as soon as
/// that is possible, while running or at the next start.
#[test]
fn m5_old_files_that_cannot_be_removed_are_tried_again() {
    for restart in [false, true] {
        let disk = MemoryDisk::new(1);
        disk.with(|m| m.held = true);
        disk.clone()
            .append("snapshot-000000000002.tmp", b"never finished")
            .unwrap();
        let (mut store, _) = open(&disk, 4).unwrap();
        let run = store.begin_run().unwrap();
        for number in 1..=30 {
            store
                .settle(settled(&run, number, number as i32 - 1))
                .unwrap();
            store.compact_if_due().unwrap();
        }
        assert!(disk.files().len() > 10, "{:?}", disk.files());
        disk.with(|m| m.held = false);
        if restart {
            drop(store);
            store = open(&disk, 4).unwrap().0;
        } else {
            store.compact().unwrap();
        }
        assert_eq!(disk.files().len(), 4, "{:?}", disk.files());
        assert_eq!(count(&store), 30);
    }
}

#[test]
fn m4_nothing_is_saved_after_a_failure() {
    let disk = MemoryDisk::new(1);
    let (mut store, _) = open(&disk, 1000).unwrap();
    let run = store.begin_run().unwrap();
    disk.with(|m| m.fail_at = Some(m.calls + 1));
    let error = store.settle(settled(&run, 1, 0)).unwrap_err();
    assert!(error.to_string().contains("cannot save"), "{error}");
    assert_eq!(count(&store), 0);
    // Even if the disk works again.
    disk.with(|m| m.failed = false);
    assert!(matches!(
        store.settle(settled(&run, 1, 0)),
        Err(StoreError::Stopped)
    ));
    assert!(matches!(store.begin_run(), Err(StoreError::Stopped)));
}

#[test]
fn m5_only_two_generations_are_kept() {
    let disk = MemoryDisk::new(1);
    fill(&disk, 100, 10);
    let files = disk.files();
    assert_eq!(files.len(), 4, "{files:?}");
    assert_eq!(count(&open(&disk, 10).unwrap().0), 100);
}

#[test]
fn m5_old_results_are_forgotten_in_order_and_said_to_be_old() {
    let disk = MemoryDisk::new(1);
    let mut runs = Vec::new();
    for _ in 0..3 {
        let (mut store, _) = Store::open(Box::new(disk.clone()), 3, 4).unwrap();
        let run = store.begin_run().unwrap();
        for number in 1..=2 {
            store.settle(settled(&run, number, 0)).unwrap();
            store.compact_if_due().unwrap();
        }
        runs.push(run);
    }
    let (store, report) = Store::open(Box::new(disk), 3, 4).unwrap();
    assert_eq!(report.results, 3);
    let known = |run: usize, number| store.remembered(&settled(&runs[run], number, 0).reference);
    assert_eq!(known(0, 2), Remembered::TooOld);
    assert_eq!(known(1, 1), Remembered::TooOld);
    assert!(matches!(known(1, 2), Remembered::Counted(_)));
    assert!(matches!(known(2, 2), Remembered::Counted(_)));
    // Nothing of the last run was forgotten, so this is certain.
    assert_eq!(known(2, 3), Remembered::NotCounted);
}

#[test]
fn s3_every_run_has_a_new_name() {
    let disk = MemoryDisk::new(1);
    let mut names = std::collections::BTreeSet::new();
    for number in 1..=50 {
        let (mut store, _) = open(&disk, 7).unwrap();
        let run = store.begin_run().unwrap();
        assert_eq!(run_number(&run), Some(number));
        assert!(names.insert(run));
        store.compact_if_due().unwrap();
    }
    // Also in a new folder, where the counting begins again.
    for _ in 0..50 {
        let (mut store, _) = open(&MemoryDisk::new(1), 7).unwrap();
        assert!(names.insert(store.begin_run().unwrap()));
    }
}

#[test]
fn p4_the_top_of_a_list_is_sorted_and_ties_are_stable() {
    let mut state = State::default();
    let ratings = state.ratings.entry("duel".to_string()).or_default();
    for (player, rating) in [("c", 5), ("a", 5), ("d", 9), ("b", 5), ("e", -1)] {
        ratings.insert(player.to_string(), rating);
    }
    let disk = MemoryDisk::new(1);
    let (mut store, _) = open(&disk, 1000).unwrap();
    store.state = state;
    assert_eq!(store.top("duel", 3), [("d", 9), ("a", 5), ("b", 5)]);
    assert_eq!(store.top("duel", 100).len(), 5);
    assert_eq!(store.top("none", 3), []);
}

#[test]
fn m1_the_checksum_is_the_usual_crc_32() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
}

/// Skills go through the journal and the snapshot to the last digit, and
/// folders of version 0.1 are read as before.
#[test]
fn m1_skills_survive_and_old_folders_are_read() {
    let skill = |rating: f64| Skill {
        rating,
        uncertainty: 1.0 / 3.0 + 80.0,
        matches: 7,
    };
    let disk = MemoryDisk::new(1);
    for compact_after in [1000, 1] {
        let (mut store, _) = open(&disk, compact_after).unwrap();
        let run = store.begin_run().unwrap();
        for number in 1..=3 {
            let mut one = settled(&run, number, 1500);
            for change in one.ratings.iter_mut().flatten() {
                let after = skill(1500.0 + number as f64 / 7.0);
                change.skill = Some((skill(1500.0), after));
            }
            store.settle(one).unwrap();
            store.compact_if_due().unwrap();
        }
        let (store, report) = open(&disk, compact_after).unwrap();
        assert_eq!(report.players, 2);
        let held = store.held("duel", "b").unwrap();
        assert_eq!(held.skill, skill(1500.0 + 3.0 / 7.0));
        assert_eq!(held.at_s, 1_798_750_000);
        assert_eq!(store.rating("duel", "b"), None);
        assert_eq!(store.board("duel", 7, 1)[0].0, "a \"quoted\" \u{2028} name");
        assert!(store.board("duel", 8, 9).is_empty());
    }
    // Version 0.1 wants whole numbers here and version 1 there. It would lose
    // the uncertainty without a word, so it must find neither.
    let mut one = settled("r1-00", 1, 1500);
    one.ratings[0][0].skill = Some((skill(1500.0), skill(1516.0)));
    let written = one.to_json();
    assert!(written["ratings"][0][0][1].is_array());
    assert!(written["ratings"][1][0][1].is_i64());
    let mut state = State::default();
    assert_eq!(state.to_snapshot("x")["snapshot"], 1);
    state.remember(Arc::new(one));
    let held = Held {
        skill: skill(1516.0),
        at_s: 0,
    };
    let list = state.skills.entry("duel".to_string()).or_default();
    list.insert("a".to_string(), held);
    assert_eq!(state.to_snapshot("x")["snapshot"], 2);
    let old = json!({
        "run": "r1-00", "match": 1, "format": "duel", "ranks": [1, 2], "list": "duel",
        "ratings": [[["a", 1500, 1516]], [["b", 1500, 1484]]],
    });
    let read = Settled::from_json(old).unwrap();
    assert_eq!((read.ratings[0][0].after, read.at_s), (1516, 0));
    assert_eq!(read.ratings[0][0].skill, None);
}
