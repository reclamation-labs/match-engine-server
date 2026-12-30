//! C1 to C8 over real connections.

mod common;

use std::io::Write;
use std::net::TcpStream;

use common::{Client, Local, TOKEN, TempFolder};
use serde_json::{Value, json};

fn hello() -> Value {
    json!({ "do": "hello", "protocol": 1, "token": TOKEN })
}

/// A format with sides of 32 and names of 64 bytes, for long messages.
fn big_teams(limits: Value) -> Value {
    json!({
        "formats": [{ "name": "big", "sides": 2, "players": 32 }],
        "limits": limits,
    })
}

fn big_join(name: &str) -> Value {
    let players: Vec<Value> = (0..32)
        .map(|n| json!({ "player": format!("{name}-{n:0>58}") }))
        .collect();
    json!({ "do": "join", "group": name, "players": players, "formats": ["big"] })
}

#[test]
fn c2_nothing_is_answered_before_hello() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    for (first, code) in [
        (json!({ "do": "ping" }).to_string(), "hello_expected"),
        (
            json!({ "protocol": 1, "token": TOKEN }).to_string(),
            "hello_expected",
        ),
        (
            json!({ "do": "hello", "token": TOKEN }).to_string(),
            "bad_message",
        ),
        (
            json!({ "do": "hello", "protocol": 1 }).to_string(),
            "bad_message",
        ),
        (
            json!({ "do": "hello", "protocol": 0, "token": TOKEN }).to_string(),
            "unsupported_protocol",
        ),
        (
            json!({ "do": "hello", "protocol": 1, "token": format!("{TOKEN}x") }).to_string(),
            "bad_token",
        ),
        ("GET / HTTP/1.1".to_string(), "bad_json"),
    ] {
        let mut client = Client::connect(server.address);
        // What follows in the same breath is not answered either.
        client.send_bytes(format!("{first}\n{}\n{{\"do\":\"queue\"}}\n", hello()).as_bytes());
        let answer = client.read().unwrap();
        assert_eq!(answer["error"]["code"], json!(code), "{first}");
        assert_eq!(client.read(), None, "{first}");
    }
    let mut client = Client::connect(server.address);
    let answer = client.ask(hello());
    assert_eq!(answer["run"], json!(server.run));
    assert_eq!(answer["server"], json!("0.1.0"));
}

#[test]
fn c5_answers_keep_the_order_and_the_ids_of_the_requests() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({ "limits": { "max_waiting_requests": 3 } }));
    let mut client = server.client();
    let mut all = String::new();
    for id in 0..2000 {
        // Good ones, refused ones and unreadable ones.
        let line = match id % 4 {
            0 => json!({ "do": "ping", "id": id }).to_string(),
            1 => json!({ "do": "leave", "player": "nobody", "id": id }).to_string(),
            2 => json!({ "do": "nothing", "id": id }).to_string(),
            _ => "{".to_string(),
        };
        all.push_str(&line);
        all.push('\n');
    }
    client.send_bytes(all.as_bytes());
    for id in 0..2000 {
        let answer = client.answer();
        let expected = match id % 4 {
            0 => Value::Null,
            1 => json!("not_queued"),
            2 => json!("unknown_request"),
            _ => json!("bad_json"),
        };
        assert_eq!(answer["error"]["code"], expected);
        if id % 4 == 3 {
            assert_eq!(answer.get("id"), None);
        } else {
            assert_eq!(answer["id"], json!(id));
        }
    }
}

#[test]
fn c5_names_with_every_kind_of_character_come_back_unchanged() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let names = [
        "\"quotes\" and \\ backslashes \\u0041",
        "emoji \u{1F680} and \u{2028} line separators",
        "{\"do\":\"ping\"}",
        "Åsa / <b>&amp;",
        " ",
        "null",
    ];
    for pair in names.chunks(2) {
        let reference = client.play_duel(pair[0], pair[1]);
        let answer = client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
        let mut found: Vec<&str> = answer["ratings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|side| side[0]["player"].as_str().unwrap())
            .collect();
        found.sort_unstable();
        let mut expected = pair.to_vec();
        expected.sort_unstable();
        assert_eq!(found, expected);
        client.ok(json!({ "do": "clear", "match": reference }));
    }
    // They are also unchanged after a restart.
    drop(client);
    server.stop().unwrap();
    let server = Local::start(&folder, json!({}));
    let top = server.client().ok(json!({ "do": "top", "format": "duel" }));
    let mut found: Vec<&str> = top["players"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["player"].as_str().unwrap())
        .collect();
    found.sort_unstable();
    let mut expected = names.to_vec();
    expected.sort_unstable();
    assert_eq!(found, expected);
    // A name with a control character is refused.
    for name in ["line\nfeed", "bell\u{7}", ""] {
        let join = json!({ "do": "join", "player": name, "formats": ["duel"] });
        server.client().refused(join, "invalid_id");
    }
}

#[test]
fn c6_the_number_of_connections_is_limited() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({ "limits": { "max_connections": 3 } }));
    let mut clients: Vec<Client> = (0..3).map(|_| server.client()).collect();
    let mut fourth = Client::connect(server.address);
    let answer = fourth.read().unwrap();
    assert_eq!(answer["error"]["code"], json!("too_many_connections"));
    assert_eq!(fourth.read(), None);
    // The others do not notice, and a free seat can be taken.
    for client in &mut clients {
        client.ok(json!({ "do": "ping" }));
    }
    clients.pop();
    connect_when_free(&server);
}

/// Connect again and again until there is a free seat.
fn connect_when_free(server: &Local) -> Client {
    let start = std::time::Instant::now();
    loop {
        let mut client = Client::connect(server.address);
        // The server may have hung up already.
        let _ = client.stream.write_all(format!("{}\n", hello()).as_bytes());
        if client
            .read()
            .is_some_and(|answer| answer["ok"] == json!(true))
        {
            return client;
        }
        assert!(start.elapsed() < common::PATIENCE, "no seat became free");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn c6_hello_must_come_in_time_even_letter_by_letter() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({ "limits": { "hello_ms": 300 } }));
    let mut silent = Client::connect(server.address);
    let mut slow = Client::connect(server.address);
    let mut writing = slow.stream.try_clone().unwrap();
    let typing = std::thread::spawn(move || {
        // Never finishes a line, and stops when the server hangs up.
        while writing.write_all(b"x").is_ok() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
    for client in [&mut silent, &mut slow] {
        let answer = client.read().unwrap();
        assert_eq!(answer["error"]["code"], json!("hello_timeout"));
        assert_eq!(client.read(), None);
    }
    drop(slow);
    typing.join().unwrap();
}

/// Whoever says nothing for too long is gone, also a subscriber who gets
/// events all the time. One who sends `ping` stays.
#[test]
fn c6_silent_connections_are_closed_and_ping_keeps_them() {
    let folder = TempFolder::new();
    let limits = json!({ "limits": { "idle_ms": 2000, "max_connections": 3 } });
    let server = Local::start(&folder, limits);
    let mut alive = server.client();
    let mut silent = server.client();
    let mut watching = server.client();
    watching.ok(json!({ "do": "subscribe" }));
    let start = std::time::Instant::now();
    // Half a line and empty lines are not messages.
    silent.send_bytes(b"\n\n{\"do\":");
    let mut events = 0;
    let mut closed = 0;
    while closed < 2 {
        assert!(start.elapsed() < common::PATIENCE);
        alive.join("a", "duel");
        alive.ok(json!({ "do": "leave", "player": "a" }));
        std::thread::sleep(std::time::Duration::from_millis(5));
        let message = watching.read().unwrap();
        if message.get("event").is_some() {
            events += 1;
            continue;
        }
        for (client, first) in [(&mut watching, message), (&mut silent, Value::Null)] {
            let refusal = if first.is_null() {
                client.read().unwrap()
            } else {
                first
            };
            assert_eq!(refusal["error"]["code"], json!("idle_timeout"));
            assert_eq!(client.read(), None);
            closed += 1;
        }
    }
    assert!(events > 0);
    assert!(start.elapsed() >= std::time::Duration::from_millis(2000));
    alive.ok(json!({ "do": "ping" }));
    connect_when_free(&server);
}

/// What had been sent before the stop is worked off, not thrown away: here a
/// result behind many slow requests, on a connection that may only have a few
/// in line.
#[test]
fn s4_requests_sent_before_a_stop_are_still_answered() {
    let folder = TempFolder::new();
    let changes = json!({ "limits": { "max_waiting_requests": 3 } });
    let server = Local::start(&folder, changes.clone());
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let reference = client.play_duel("a", "b");
    let result = json!({ "do": "result", "match": reference, "ranks": [1, 2] });
    let mut all = "{\"do\":\"queue\"}\n".repeat(500);
    all.push_str(&format!("{result}\n"));
    client.send_bytes(all.as_bytes());
    // The first answer shows that the server has begun with them.
    client.answer();
    server.stop().unwrap();
    for _ in 1..500 {
        client.answer();
    }
    assert_eq!(client.answer()["result"], json!("counted"));
    while client.read().is_some() {}
    let server = Local::start(&folder, changes);
    assert_eq!(
        server.client().ok(result)["result"],
        json!("already_counted")
    );
}

#[test]
fn c6_a_line_may_be_as_long_as_the_limit_and_no_longer() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({ "limits": { "max_line_bytes": 1024 } }));
    let mut client = server.client();
    let ping = json!({ "do": "ping" }).to_string();
    let padded = |length: usize| format!("{ping}{}\n", " ".repeat(length - ping.len()));
    client.send_bytes(padded(1024).as_bytes());
    assert_eq!(client.answer()["ok"], json!(true));
    client.send_bytes(padded(1025).as_bytes());
    let answer = client.answer();
    assert_eq!(answer["error"]["code"], json!("line_too_long"));
    assert_eq!(answer["error"]["max_bytes"], json!(1024));
    // Exactly one error for a very long line, and the next line works.
    client.send_bytes(padded(3_000_000).as_bytes());
    assert_eq!(client.answer()["error"]["code"], json!("line_too_long"));
    client.ok(json!({ "do": "ping" }));
}

#[test]
fn c7_a_client_that_does_not_read_is_disconnected_and_nobody_waits_for_it() {
    let folder = TempFolder::new();
    let limits = json!({ "max_outbox_bytes": 65536, "write_ms": 600_000 });
    let server = Local::start(&folder, big_teams(limits));
    let mut slow = server.client();
    slow.ok(json!({ "do": "subscribe" }));
    let mut busy = server.client();
    // Far more than the outbox and the buffers of the system can hold.
    let join = big_join("a");
    let leave = json!({ "do": "leave", "player": join["players"][0]["player"] });
    let mut events = 0;
    for _ in 0..8_000 {
        busy.ok(join.clone());
        busy.ok(leave.clone());
        events += 2;
    }
    let mut read = 0;
    while slow.read().is_some() {
        read += 1;
    }
    assert!(read < events, "{read} of {events} events");
    // Coming back works.
    server.client().ok(json!({ "do": "subscribe" }));
}

#[test]
fn c7_a_client_that_never_reads_its_answers_gives_its_seat_free() {
    let folder = TempFolder::new();
    let limits = json!({
        "max_outbox_bytes": 65536, "write_ms": 200, "max_connections": 1
    });
    let server = Local::start(&folder, big_teams(limits));
    let mut greedy = server.client();
    for n in 0..60 {
        greedy.ok(big_join(&format!("g{n}")));
    }
    // It keeps its connection, asks for long answers and reads none of them.
    let asking = std::thread::spawn(move || {
        while greedy
            .stream
            .write_all(b"{\"do\":\"queue\"}\n{\"do\":\"queue\"}\n")
            .is_ok()
        {}
        greedy
    });
    connect_when_free(&server).ok(json!({ "do": "ping" }));
    drop(asking.join());
}

#[test]
fn c8_a_lost_connection_changes_nothing() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut first = server.client();
    first.ok(json!({ "do": "subscribe" }));
    let playing = first.play_duel("a", "b");
    first.join("waiting", "duel");
    let before = first.ok(json!({ "do": "matches" }));
    drop(first);

    let mut second = server.client();
    assert_eq!(second.ok(json!({ "do": "matches" })), before);
    let place = second.ok(json!({ "do": "player", "player": "waiting" }));
    assert_eq!(place["where"], json!("queue"));
    // The new connection finishes what the old one began.
    second.ok(json!({ "do": "left_early", "match": playing, "player": "b" }));
    second.ok(json!({ "do": "result", "match": playing, "ranks": [1, 2] }));
    second.ok(json!({ "do": "clear", "match": playing }));
}

#[test]
fn c8_a_client_that_stops_sending_still_gets_its_answers() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = Client::connect(server.address);
    let mut all = format!("{}\n", hello());
    for id in 0..500 {
        all.push_str(&format!("{{\"do\":\"ping\",\"id\":{id}}}\n"));
    }
    // The last line is not finished, so it is not a message.
    all.push_str("{\"do\":\"join\",\"player\":\"half\",\"formats\":[\"duel\"]}");
    client.send_bytes(all.as_bytes());
    client.end();
    assert_eq!(client.read().unwrap()["ok"], json!(true));
    for id in 0..500 {
        assert_eq!(client.read().unwrap()["id"], json!(id));
    }
    assert_eq!(client.read(), None);
    let place = server
        .client()
        .ok(json!({ "do": "player", "player": "half" }));
    assert_eq!(place["where"], json!("absent"));
}

#[test]
fn c4_a_loopback_server_does_not_listen_elsewhere() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    assert!(server.address.ip().is_loopback());
    // Another loopback address of this computer is not answered either.
    let other = std::net::SocketAddr::from(([127, 0, 0, 2], server.address.port()));
    let wait = std::time::Duration::from_secs(3);
    assert!(TcpStream::connect_timeout(&other, wait).is_err());
}
