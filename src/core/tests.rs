use std::path::Path;

use super::*;
use crate::disk::{Disk, Folder};
use crate::inbox::Clock;
use crate::protocol::read_request;

/// A disk that forgets everything. The store has its own tests.
struct Nowhere;

impl Disk for Nowhere {
    fn names(&mut self) -> std::io::Result<Vec<String>> {
        Ok(Vec::new())
    }
    fn read(&mut self, _: &str) -> std::io::Result<Vec<u8>> {
        Ok(Vec::new())
    }
    fn append(&mut self, _: &str, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn sync(&mut self, _: &str) -> std::io::Result<()> {
        Ok(())
    }
    fn sync_folder(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn truncate(&mut self, _: &str, _: u64) -> std::io::Result<()> {
        Ok(())
    }
    fn rename(&mut self, _: &str, _: &str) -> std::io::Result<()> {
        Ok(())
    }
    fn remove(&mut self, _: &str) -> std::io::Result<()> {
        Ok(())
    }
}

const RUN: &str = "r1-0123456789abcdef";

fn core(more: &str) -> Core {
    let text = format!(
        r#"{{"token":{{"env":"X"}},"data_folder":"data",
            "places":[{{"server":"s","arena":"a","slot":"1"}},{{"server":"s","arena":"a","slot":"2"}}],
            {more}}}"#
    );
    let settings = Settings::parse(&text, Path::new("")).unwrap();
    let (store, _) = Store::open(Box::new(Nowhere), 100, 100).unwrap();
    Core::new(Arc::new(settings), store, RUN, 0).unwrap()
}

const DUEL: &str = r#""formats":[{"name":"duel","sides":2,"players":1,"ready_ms":10000}]"#;

fn conn() -> Arc<Conn> {
    Arc::new(Conn::new(1, None, 1 << 20, 100_000))
}

fn ask(core: &mut Core, at_ms: u64, line: &str) -> Value {
    let conn = conn();
    conn.begin_request(line.len());
    let (id, request) = read_request(line.as_bytes());
    core.handle(Arrived {
        at_ms,
        conn: Arc::clone(&conn),
        id,
        request,
        bytes: line.len(),
    })
    .unwrap();
    let lines = conn.take_lines();
    assert_eq!(lines.len(), 1);
    serde_json::from_str(&lines[0]).unwrap()
}

fn push(inbox: &Inbox, conn: &Arc<Conn>, line: &str) {
    let (id, request) = read_request(line.as_bytes());
    conn.begin_request(line.len());
    assert!(inbox.push(Arc::clone(conn), id, request, line.len()));
}

fn join(core: &mut Core, at_ms: u64, player: &str, rating: i32) {
    let line = json!({
        "do": "join", "player": player, "rating": rating, "formats": ["duel"]
    });
    let answer = ask(core, at_ms, &line.to_string());
    assert_eq!(answer["ok"], json!(true), "{answer}");
}

#[test]
fn t4_an_idle_server_never_wakes_by_itself() {
    let mut core = core(DUEL);
    assert_eq!(core.next_wake_ms(), None);
    // One player alone cannot get a match by waiting.
    join(&mut core, 5, "a", 1500);
    assert_eq!(core.next_wake_ms(), Some(0));
    core.search();
    assert_eq!(core.next_wake_ms(), None);
    // A ready check has an end.
    join(&mut core, 7, "b", 1500);
    core.search();
    core.search();
    assert_eq!(core.next_wake_ms(), Some(10_007));
    core.pass_time(10_007);
    assert_eq!(core.next_wake_ms(), None);
}

#[test]
fn t3_time_is_a_reason_to_search_only_while_it_makes_a_difference() {
    let mut core = core(
        r#""formats":[{"name":"duel","sides":2,"players":1,"patience_ms":0,
            "balance_limit":{"start":100,"points_per_sec":10,"ceiling":200}}]"#,
    );
    join(&mut core, 0, "a", 1500);
    join(&mut core, 0, "b", 1650);
    let mut now = 0;
    let mut searches = 0;
    // The limit reaches 150 points after five seconds.
    loop {
        core.search();
        searches += 1;
        if core.engine.live_matches().count() > 0 {
            break;
        }
        now = core.next_wake_ms().unwrap();
        core.pass_time(now);
    }
    assert_eq!((now, searches), (5_000, 6));

    // 300 points are never allowed, and after ten seconds that is certain.
    join(&mut core, now, "c", 1500);
    join(&mut core, now, "d", 1800);
    let mut wakes = Vec::new();
    loop {
        core.search();
        let deadline = core.engine.next_deadline_ms();
        match core.next_wake_ms() {
            Some(wake) if Some(wake) != deadline => {
                wakes.push(wake);
                core.pass_time(wake);
            }
            _ => break,
        }
    }
    assert_eq!(wakes, (6..=15).map(|s| s * 1000).collect::<Vec<u64>>());
}

#[test]
fn t3_players_kept_for_a_larger_format_are_released_in_time() {
    let mut core = core(
        r#""look_ahead":{"keep":{"max_missing":1,"max_keep_ms":7000}},
           "formats":[{"name":"duel","sides":2,"players":1,"rating_list":"all"},
                      {"name":"team","sides":2,"players":2,"rating_list":"all"}]"#,
    );
    for player in ["a", "b", "c"] {
        let line = json!({ "do": "join", "player": player, "formats": ["duel", "team"] });
        ask(&mut core, 0, &line.to_string());
    }
    core.search();
    assert_eq!(core.engine.live_matches().count(), 0);
    assert_eq!(core.next_wake_ms(), Some(7_000));
    core.pass_time(7_000);
    core.search();
    assert_eq!(core.engine.live_matches().count(), 1);
}

#[test]
fn t3_one_step_forms_one_match_and_only_for_a_free_place() {
    let mut core = core(DUEL);
    for player in 0..8 {
        join(&mut core, 0, &format!("p{player}"), 1500);
    }
    core.search();
    assert_eq!(core.engine.live_matches().count(), 1);
    assert_eq!(core.next_wake_ms(), Some(0));
    core.search();
    assert_eq!(core.engine.live_matches().count(), 2);
    // Both places are taken, so nothing is due before the deadline.
    core.search();
    assert_eq!(core.engine.live_matches().count(), 2);
    assert_eq!(core.next_wake_ms(), Some(10_000));

    // A match that was never started gives its place back at once.
    let of = |what: &str, number: u32| {
        json!({ "do": what, "match": format!("{RUN}/{number}") }).to_string()
    };
    ask(&mut core, 1, &of("cancel", 1));
    core.search();
    assert_eq!(core.engine.live_matches().count(), 2);
    // One that was started holds it until it is said to be clear.
    let sides = core
        .engine
        .live_matches()
        .next()
        .unwrap()
        .found
        .sides
        .clone();
    for player in sides {
        let line = json!({
            "do": "answer", "match": format!("{RUN}/2"), "player": player.players[0],
            "answer": "accept"
        });
        ask(&mut core, 1, &line.to_string());
    }
    ask(&mut core, 1, &of("start", 2));
    ask(&mut core, 1, &of("cancel", 2));
    core.search();
    assert_eq!(core.engine.live_matches().count(), 1);
    ask(&mut core, 2, &of("clear", 2));
    core.search();
    assert_eq!(core.engine.live_matches().count(), 2);
}

/// Who has the next turn, without an engine.
fn turns(inbox: &Inbox, deadline_ms: Option<u64>, count: usize) -> Vec<(u64, u64)> {
    (0..count)
        .map(|_| match inbox.next(None, deadline_ms) {
            Next::Handle(arrived) => (arrived.conn.number(), arrived.at_ms),
            _ => panic!("somebody is in line"),
        })
        .collect()
}

#[test]
fn t3_connections_take_turns_and_each_keeps_its_order() {
    let inbox = Inbox::new(Clock::manual(0));
    let conns = [1, 2, 3].map(|n| Arc::new(Conn::new(n, None, 1 << 20, 100_000)));
    // The first one floods, the others come later with one or two requests.
    for (at, conn) in [(1, 0), (2, 0), (3, 0), (4, 0), (5, 1), (6, 2), (7, 1)] {
        inbox.set_clock(at);
        push(&inbox, &conns[conn], r#"{"do":"queue"}"#);
    }
    assert_eq!(
        turns(&inbox, None, 7),
        [(1, 1), (2, 5), (3, 6), (1, 2), (2, 7), (1, 3), (1, 4)]
    );
}

/// Taking turns must not put a late request before one that came in time.
#[test]
fn t2_requests_from_before_a_deadline_go_first() {
    let inbox = Inbox::new(Clock::manual(0));
    let conns = [1, 2].map(|n| Arc::new(Conn::new(n, None, 1 << 20, 100_000)));
    for (at, conn) in [(1, 0), (2, 0), (3, 0), (10, 1), (10, 0), (11, 1)] {
        inbox.set_clock(at);
        push(&inbox, &conns[conn], r#"{"do":"queue"}"#);
    }
    assert_eq!(
        turns(&inbox, Some(10), 6),
        [(1, 1), (1, 2), (1, 3), (2, 10), (1, 10), (2, 11)]
    );
}

/// The same with a real ready check: the answer in time comes last in a long
/// line, and another connection has a request from after the deadline.
#[test]
fn t2_a_late_request_of_another_client_does_not_end_the_ready_check() {
    let mut core = core(DUEL);
    join(&mut core, 0, "a", 1500);
    join(&mut core, 0, "b", 1500);
    core.search();
    let inbox = Inbox::new(Clock::manual(0));
    let (first, second) = (conn(), Arc::new(Conn::new(2, None, 1 << 20, 100)));
    for _ in 0..5 {
        push(&inbox, &first, r#"{"do":"ping"}"#);
    }
    inbox.set_clock(9_999);
    for player in ["a", "b"] {
        let line = json!({
            "do": "answer", "match": format!("{RUN}/1"), "player": player, "answer": "accept"
        });
        push(&inbox, &first, &line.to_string());
    }
    inbox.set_clock(10_000);
    push(&inbox, &second, r#"{"do":"ping"}"#);
    inbox.stop();
    run(&mut core, &inbox).unwrap();
    let last: Value = serde_json::from_str(first.take_lines().last().unwrap()).unwrap();
    assert_eq!(last["state"], json!("ready"), "{last}");
    assert_eq!(second.take_lines().len(), 1);
}

#[test]
fn s4_a_stopping_server_works_off_its_line_within_a_time_limit() {
    for (time, answered) in [
        (std::time::Duration::from_secs(60), 11),
        (std::time::Duration::ZERO, 0),
    ] {
        let mut core = core(DUEL);
        let inbox = Inbox::new(Clock::manual(0));
        let conn = conn();
        for _ in 0..10 {
            push(&inbox, &conn, r#"{"do":"ping"}"#);
        }
        inbox.stop_within(time);
        // This one was on its way through the network.
        push(&inbox, &conn, r#"{"do":"ping"}"#);
        run(&mut core, &inbox).unwrap();
        assert_eq!(conn.take_lines().len(), answered);
        // Now it is over, and nothing is taken that would not be answered.
        assert!(!inbox.push(Arc::clone(&conn), None, Request::Ping, 1));
    }
}

/// The engine thread was busy while an answer arrived in time and the deadline
/// passed. The answer counts, and one that came at the deadline does not.
#[test]
fn t2_answers_that_arrived_in_time_count_although_handled_late() {
    for (arrives, state) in [(9_999, "ready"), (10_000, "ended")] {
        let mut core = core(DUEL);
        join(&mut core, 0, "a", 1500);
        join(&mut core, 0, "b", 1500);
        core.search();

        let inbox = Inbox::new(Clock::manual(0));
        let conn = conn();
        let ask = |player: &str| {
            let line = json!({
                "do": "answer", "match": format!("{RUN}/1"), "player": player, "answer": "accept"
            });
            push(&inbox, &conn, &line.to_string());
        };
        inbox.set_clock(1_000);
        ask("a");
        inbox.set_clock(arrives);
        ask("b");
        // Only now does the engine thread come back to its line.
        inbox.set_clock(30_000);
        let record = std::thread::scope(|scope| {
            scope.spawn(|| run(&mut core, &inbox).unwrap());
            while !conn.is_answered() {
                std::thread::yield_now();
            }
            inbox.stop();
            conn.take_lines()
        });
        let last: Value = serde_json::from_str(&record[1]).unwrap();
        if state == "ready" {
            assert_eq!(last["state"], json!("ready"), "{last}");
        } else {
            assert_eq!(last["error"]["code"], json!("wrong_state"), "{last}");
        }
    }
}

/// Requests that never stop coming do not put the search off forever.
#[test]
fn t3_a_steady_stream_of_requests_does_not_stop_the_search() {
    let mut core = core(DUEL);
    let inbox = Inbox::new(Clock::manual(0));
    let conn = conn();
    let push = |line: &str| push(&inbox, &conn, line);
    push(r#"{"do":"join","player":"a","formats":["duel"]}"#);
    push(r#"{"do":"join","player":"b","formats":["duel"]}"#);
    for _ in 0..REQUESTS_BEFORE_SEARCH {
        push(r#"{"do":"ping"}"#);
    }
    push(r#"{"do":"matches"}"#);
    let lines = std::thread::scope(|scope| {
        scope.spawn(|| run(&mut core, &inbox).unwrap());
        while !conn.is_answered() {
            std::thread::yield_now();
        }
        inbox.stop();
        conn.take_lines()
    });
    let last: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(last["matches"].as_array().unwrap().len(), 1, "{last}");
}

#[test]
fn t1_the_steady_clock_starts_at_one_hour_and_never_goes_back() {
    let clock = Inbox::new(Clock::steady());
    let mut last = clock.now_ms();
    assert!((CLOCK_START_MS..CLOCK_START_MS + 60_000).contains(&last));
    for _ in 0..10_000 {
        let now = clock.now_ms();
        assert!(now >= last);
        last = now;
    }
    // A manual clock refuses to go back too.
    let manual = Inbox::new(Clock::manual(0));
    manual.set_clock(50);
    manual.set_clock(20);
    assert_eq!(manual.now_ms(), 50);
}

#[test]
fn v2_the_event_log_is_bounded_and_knows_what_it_has() {
    let mut log = EventLog::default();
    assert_eq!(log.oldest(), 1);
    for number in 1..=10 {
        log.add(format!("{number}").into(), 4);
    }
    assert_eq!((log.oldest(), log.newest), (7, 10));
    let since = |from| log.since(from).map(|l| l.to_string()).collect::<Vec<_>>();
    assert_eq!(since(9), ["9", "10"]);
    assert_eq!(since(11), Vec::<String>::new());
    let long: Arc<str> = "x".repeat(MAX_EVENT_BYTES / 2).into();
    for _ in 0..5 {
        log.add(Arc::clone(&long), 1000);
    }
    assert_eq!(log.lines.len(), 2);
}

/// Settings and folders are only touched by the server itself.
#[test]
fn m6_the_real_folder_does_what_the_store_needs() {
    let path = std::env::temp_dir().join(format!("mes-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let mut folder = Folder::new(path.clone());
    folder.append("a", b"one").unwrap();
    folder.append("a", b"two").unwrap();
    folder.sync("a").unwrap();
    folder.sync_folder().unwrap();
    folder.append("b", b"other").unwrap();
    folder.truncate("a", 4).unwrap();
    folder.append("a", b"!").unwrap();
    assert_eq!(folder.read("a").unwrap(), b"onet!");
    folder.rename("a", "b").unwrap();
    folder.append("b", b"?").unwrap();
    assert_eq!(folder.names().unwrap(), ["b"]);
    assert_eq!(folder.read("b").unwrap(), b"onet!?");
    folder.remove("b").unwrap();
    assert!(folder.names().unwrap().is_empty());
    std::fs::remove_dir_all(&path).unwrap();
}
