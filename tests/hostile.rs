//! X3: random and hostile input, and many clients at once.

mod common;

use std::io::Write;

use common::{Client, Local, Random, TOKEN, TempFolder};
use serde_json::{Value, json};

/// Requests of every kind, some sensible and some not.
fn request(random: &mut Random, run: &str) -> Value {
    let player = |random: &mut Random| json!(format!("p{}", random.below(12)));
    let reference = format!("{run}/{}", random.below(40));
    let kinds = [
        "join",
        "join",
        "join",
        "leave",
        "player",
        "queue",
        "matches",
        "formats",
        "answer",
        "answer",
        "answer",
        "start",
        "start",
        "left_early",
        "result",
        "result",
        "cancel",
        "clear",
        "clear",
        "penalty",
        "pardon",
        "rating",
        "top",
        "subscribe",
        "ping",
        "hello",
        "nothing",
    ];
    let what = kinds[random.below(kinds.len())];
    let mut message = json!({ "do": what });
    match what {
        "join" if random.below(3) == 0 => {
            let players: Vec<Value> = (0..random.below(6))
                .map(|_| json!({ "player": player(random) }))
                .collect();
            message["group"] = json!(format!("g{}", random.below(5)));
            message["players"] = json!(players);
            message["formats"] = json!(["4v4"]);
        }
        "join" => {
            message["player"] = player(random);
            let format = ["duel", "4v4", "chess"][random.below(3)];
            message["formats"] = json!([format]);
            if random.below(4) == 0 {
                message["rating"] = json!(random.next() as i32);
            }
        }
        "leave" | "player" | "penalty" | "pardon" => message["player"] = player(random),
        "answer" => {
            message["match"] = json!(reference);
            message["player"] = player(random);
            let answers = ["accept", "accept", "accept", "decline", "disconnected"];
            message["answer"] = json!(answers[random.below(5)]);
        }
        "start" | "cancel" | "clear" => message["match"] = json!(reference),
        "left_early" => {
            message["match"] = json!(reference);
            message["player"] = player(random);
        }
        "result" => {
            message["match"] = json!(reference);
            let sides = 1 + random.below(3);
            let ranks: Vec<usize> = (0..sides).map(|_| random.below(3)).collect();
            message["ranks"] = json!(ranks);
        }
        "rating" => {
            message["player"] = player(random);
            message["format"] = json!("duel");
        }
        "top" => message["format"] = json!("duel"),
        _ => {}
    }
    message
}

/// Damage a line in one of many ways.
fn damage(random: &mut Random, line: &mut Vec<u8>) {
    match random.below(8) {
        0 => {
            let at = random.below(line.len());
            line[at] = random.next() as u8;
        }
        1 => line.truncate(random.below(line.len())),
        2 => {
            let at = random.below(line.len());
            line.insert(at, b"{}[]\",:\\\0\xFF\n\r"[random.below(12)]);
        }
        3 => {
            let copy = line.clone();
            line.extend_from_slice(&copy);
        }
        4 => *line = vec![b'['; 1 + random.below(3000)],
        5 => {
            *line = (0..random.below(200))
                .map(|_| random.next() as u8)
                .collect()
        }
        6 => {
            let at = random.below(line.len());
            let piece = b"1e999, -0, 18446744073709551616, null, \"\\ud800\"";
            line.splice(at..at, piece.iter().copied());
        }
        _ => *line = vec![b'x'; 5000],
    }
}

/// The state must make sense whatever was sent.
fn check(client: &mut Client) {
    // A match may form between the two questions. Only answers from the same
    // moment, with the same event number, can be compared.
    let (queue, live) = (0..1000)
        .map(|_| {
            let queue = client.ok(json!({ "do": "queue" }));
            (queue, client.ok(json!({ "do": "matches" })))
        })
        .find(|(queue, live)| queue["next_event"] == live["next_event"])
        .expect("the server never came to rest");
    let mut everybody: Vec<String> = Vec::new();
    for group in queue["groups"].as_array().unwrap() {
        for player in group["players"].as_array().unwrap() {
            everybody.push(player["player"].as_str().unwrap().to_string());
        }
    }
    for running in live["matches"].as_array().unwrap() {
        everybody.extend(common::players_of(running));
    }
    let count = everybody.len();
    everybody.sort_unstable();
    everybody.dedup();
    assert_eq!(everybody.len(), count, "somebody is in two places");
}

/// Hostile clients, one after the other, each with its own fixed seed. After
/// each the server answers a polite one as if nothing had happened.
#[test]
fn x3_random_input_never_stops_the_server() {
    let folder = TempFolder::new();
    let limits = json!({ "limits": { "max_line_bytes": 2048, "compact_after": 5 } });
    let server = Local::start(&folder, limits);
    let mut polite = server.client();
    for seed in 1..=150 {
        let mut random = Random(seed * 0x9E37_79B9);
        let mut hostile = Client::connect(server.address);
        let mut lines = Vec::new();
        if seed % 5 != 0 {
            let hello = json!({ "do": "hello", "protocol": 1, "token": TOKEN });
            lines.extend_from_slice(format!("{hello}\n").as_bytes());
        }
        for _ in 0..100 {
            let mut line = request(&mut random, &server.run).to_string().into_bytes();
            if random.below(3) == 0 && !line.is_empty() {
                damage(&mut random, &mut line);
            }
            line.push(b'\n');
            lines.extend_from_slice(&line);
        }
        // It may be thrown out while it is still sending.
        if hostile.stream.write_all(&lines).is_ok()
            && hostile.stream.shutdown(std::net::Shutdown::Write).is_ok()
        {
            // Everything that comes back is a whole message.
            while let Some(message) = hostile.read() {
                assert!(message.get("ok").is_some() || message.get("event").is_some());
            }
        }
        check(&mut polite);
    }
    drop(polite);
    server.stop().unwrap();
    // What was saved during all this can be read again.
    let server = Local::start(&folder, json!({}));
    check(&mut server.client());
}

/// Many clients at once, each playing duels of its own, while others come and
/// go. Every one gets only its own answers.
#[test]
fn x3_many_clients_at_once() {
    const CLIENTS: usize = 30;
    const DUELS: usize = 10;
    let folder = TempFolder::new();
    let places: Vec<Value> = (0..CLIENTS)
        .map(|n| json!({ "server": "zone", "arena": format!("{n}"), "slot": "1" }))
        .collect();
    // With the longest wait first and no rating limits, whoever comes in pairs
    // is matched, though not always with the partner.
    let changes = json!({ "places": places, "limits": { "max_connections": 200 } });
    let server = Local::start(&folder, changes);
    let mut watcher = server.client();
    watcher.ok(json!({ "do": "subscribe" }));
    std::thread::scope(|scope| {
        for number in 0..CLIENTS {
            let server = &server;
            scope.spawn(move || {
                let mut client = server.client();
                for round in 0..DUELS {
                    let id = format!("{number}/{round}");
                    let player = format!("p{number}");
                    let join = json!({
                        "do": "join", "player": player, "formats": ["duel"], "id": id
                    });
                    assert_eq!(client.ok(join)["id"], json!(id));
                    let asked = json!({ "do": "player", "player": player, "id": id });
                    let answer = client.ok(asked);
                    assert_eq!(answer["id"], json!(id));
                    assert_eq!(answer["player"], json!(player));
                    if round % 4 == 3 {
                        client = server.client();
                    }
                    // Out of the queue or out of the match, however it is.
                    loop {
                        let place = client.ok(json!({ "do": "player", "player": player }));
                        match place["where"].as_str().unwrap() {
                            "absent" => break,
                            "queue" => {
                                client.ask(json!({ "do": "leave", "player": player }));
                            }
                            _ => {
                                client.ask(json!({
                                    "do": "answer", "match": place["match"], "player": player,
                                    "answer": "disconnected"
                                }));
                                client.ask(json!({ "do": "clear", "match": place["match"] }));
                            }
                        }
                    }
                }
            });
        }
    });
    let last = watcher.ok(json!({ "do": "queue" }));
    assert_eq!(last["groups"], json!([]));
    let numbers: Vec<u64> = watcher
        .events
        .iter()
        .map(|e| e["number"].as_u64().unwrap())
        .collect();
    let next = last["next_event"].as_u64().unwrap();
    assert_eq!(numbers, (3..next).collect::<Vec<u64>>());
    assert!(numbers.len() >= CLIENTS * DUELS * 2);
}
