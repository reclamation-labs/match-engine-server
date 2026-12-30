//! P1 to P6, V1 to V3, T2 and T3 over real connections.

mod common;

use match_engine_server::inbox::CLOCK_START_MS;

use common::{Client, Local, TempFolder, players_of};
use serde_json::{Value, json};

#[test]
fn p1_a_group_plays_on_one_side_and_the_lists_show_everybody() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let members = json!([{ "player": "a" }, { "player": "b" }, { "player": "c" }]);
    client.ok(json!({
        "do": "join", "group": "group:abc", "players": members, "formats": ["4v4"]
    }));
    for player in ["d", "e", "f", "g"] {
        client.join(player, "4v4");
    }
    let queue = client.ok(json!({ "do": "queue" }));
    assert_eq!(queue["groups"].as_array().unwrap().len(), 5);
    client.join("h", "4v4");
    let formed = client.event("match_formed");
    let sides = formed["sides"].as_array().unwrap();
    let side_of = |player: &str| {
        sides
            .iter()
            .position(|side| {
                side.as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["player"] == json!(player))
            })
            .unwrap()
    };
    assert_eq!(side_of("a"), side_of("b"));
    assert_eq!(side_of("a"), side_of("c"));
    let live = client.ok(json!({ "do": "matches" }));
    assert_eq!(live["matches"][0]["match"], formed["match"]);
    assert_eq!(client.ok(json!({ "do": "queue" }))["groups"], json!([]));
    let place = client.ok(json!({ "do": "player", "player": "e" }));
    assert_eq!(
        (&place["where"], &place["match"]),
        (&json!("match"), &formed["match"])
    );
    let formats = client.ok(json!({ "do": "formats" }));
    assert_eq!(formats["formats"][1]["format"], json!("4v4"));
}

#[test]
fn p1_the_queue_has_an_end() {
    let folder = TempFolder::new();
    let changes = json!({
        "formats": [{ "name": "three", "sides": 2, "players": 3 }],
        "search_limit": 100,
    });
    let server = Local::start(&folder, changes);
    let mut client = server.client();
    // Sides of three cannot be filled with groups of two, so all of them stay.
    for group in 0..1024 {
        client.ok(json!({
            "do": "join", "group": format!("g{group}"), "formats": ["three"],
            "players": [{ "player": format!("{group}a") }, { "player": format!("{group}b") }],
        }));
    }
    let one_more = json!({ "do": "join", "player": "late", "formats": ["three"] });
    client.refused(one_more, "queue_full");
}

#[test]
fn p2_a_match_goes_from_ready_check_to_a_clear_place() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    // Someone declines, the other one is back in the queue.
    client.join("a", "duel");
    client.join("b", "duel");
    let formed = client.event("match_formed");
    client.ok(json!({
        "do": "answer", "match": formed["match"], "player": "a", "answer": "decline"
    }));
    let ended = client.event("match_ended");
    assert_eq!(ended["clear_needed"], json!(false));
    assert_eq!(client.event("requeued")["group"], json!("b"));
    assert_eq!(client.event("place_cleared")["match"], formed["match"]);
    // Saying it all the same does no harm.
    let clear = client.ok(json!({ "do": "clear", "match": formed["match"] }));
    assert_eq!(clear["cleared_now"], json!(false));
    // The next one is played, cancelled and never counted.
    client.join("c", "duel");
    let formed = client.event("match_formed");
    client.accept_all(&formed);
    client.ok(json!({ "do": "start", "match": formed["match"] }));
    client.refused(
        json!({ "do": "start", "match": formed["match"] }),
        "wrong_state",
    );
    client.ok(json!({ "do": "cancel", "match": formed["match"] }));
    // This one was played, so only the zone knows when its place is clear.
    assert_eq!(client.event("match_ended")["clear_needed"], json!(true));
    let held = client.ok(json!({ "do": "matches" }));
    assert_eq!(held["to_clear"][0]["match"], formed["match"]);
    let result = json!({ "do": "result", "match": formed["match"], "ranks": [1, 2] });
    let refused = client.refused(result, "wrong_state");
    assert_eq!(refused["error"]["state"], json!("ended"));
    let rating = client.ok(json!({ "do": "rating", "player": "b", "format": "duel" }));
    assert_eq!(rating["stored"], json!(false));
}

/// Whatever ends matches before their start, no place stays taken, although
/// the client never says `clear`.
#[test]
fn p2_matches_that_were_never_started_do_not_use_up_the_places() {
    let folder = TempFolder::new();
    let server = Local::start_manual(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    client.join("a", "duel");
    client.join("b", "duel");
    let mut now = 0;
    // Three times as many as there are places.
    for round in 0..9 {
        let formed = client.event("match_formed");
        let reference = &formed["match"];
        let reason = match round % 3 {
            0 => {
                client.ok(json!({
                    "do": "answer", "match": reference, "player": "a", "answer": "decline"
                }));
                client.join("a", "duel");
                "ready_check_failed"
            }
            1 => {
                client.accept_all(&formed);
                now += 60_000;
                server.set_clock(now);
                "start_timed_out"
            }
            _ => {
                client.ok(json!({ "do": "cancel", "match": reference }));
                "cancelled"
            }
        };
        let ended = client.event("match_ended");
        assert_eq!(ended["reason"], json!(reason));
        assert_eq!(ended["clear_needed"], json!(false));
        let cleared = client.event("place_cleared");
        assert_eq!(&cleared["match"], reference);
        assert_eq!(cleared["place"], formed["place"]);
    }
}

/// A zone keeps the waiting time of its players over a restart by telling it.
#[test]
fn p1_a_player_can_bring_waiting_time_along() {
    let folder = TempFolder::new();
    let server = Local::start_manual(&folder, json!({}));
    let mut client = server.client();
    server.set_clock(500);
    let mut join = |player: &str, waited: Value| {
        client.ok(json!({
            "do": "join", "player": player, "formats": ["4v4"], "waited_ms": waited
        }));
        client.ok(json!({ "do": "player", "player": player }))["waited_ms"].clone()
    };
    assert_eq!(join("new", json!(0)), json!(0));
    assert_eq!(join("patient", json!(90_000)), json!(90_000));
    // More than an hour counts as an hour.
    assert_eq!(join("ancient", json!(3_600_001)), json!(3_600_000));
    assert_eq!(join("absurd", json!(u64::MAX)), json!(3_600_000));
    server.set_clock(700);
    let queue = client.ok(json!({ "do": "queue" }));
    let waited = |at: usize| &queue["groups"][at]["waited_ms"];
    let all: Vec<&Value> = (0..4).map(waited).collect();
    let mut sorted: Vec<u64> = all.iter().map(|w| w.as_u64().unwrap()).collect();
    sorted.sort_unstable();
    assert_eq!(sorted, [200, 90_200, 3_600_200, 3_600_200]);
}

/// A result before the start is refused and does no harm.
#[test]
fn p2_a_result_needs_a_started_match() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    client.join("a", "duel");
    client.join("b", "duel");
    let formed = client.event("match_formed");
    let result = json!({ "do": "result", "match": formed["match"], "ranks": [1, 2] });
    client.refused(result.clone(), "wrong_state");
    client.accept_all(&formed);
    client.refused(result.clone(), "wrong_state");
    client.ok(json!({ "do": "start", "match": formed["match"] }));
    client.ok(result);
}

#[test]
fn p2_a_ranking_with_ties_counts_for_many_sides() {
    let folder = TempFolder::new();
    let changes = json!({
        "formats": [{ "name": "ffa", "sides": 4, "players": 1, "rating": { "fixed_step": 30 } }]
    });
    let server = Local::start(&folder, changes);
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    for player in ["a", "b", "c", "d"] {
        client.join(player, "ffa");
    }
    let formed = client.event("match_formed");
    client.accept_all(&formed);
    client.ok(json!({ "do": "start", "match": formed["match"] }));
    let result = |ranks: Value| json!({ "do": "result", "match": formed["match"], "ranks": ranks });
    let answer = client.ok(result(json!([7, 3, 7, 9])));
    // Ten points for each pair: one win over three, a tie of two, one last.
    let gains: Vec<i64> = answer["ratings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|side| side[0]["after"].as_i64().unwrap() - side[0]["before"].as_i64().unwrap())
        .collect();
    assert_eq!(gains, [0, 30, 0, -30]);
    assert_eq!(client.event("match_ended")["ranks"], json!([2, 1, 2, 3]));
    // The same order in other numbers is the same result.
    let again = client.ok(result(json!([2, 1, 2, 3])));
    assert_eq!(again["result"], json!("already_counted"));
    let other = client.refused(result(json!([2, 1, 3, 3])), "result_conflict");
    assert_eq!(other["error"]["recorded"], json!([2, 1, 2, 3]));
}

#[test]
fn p3_penalties_block_and_a_pardon_ends_that() {
    let folder = TempFolder::new();
    let changes = json!({
        "penalties": { "left_early": 4, "ladder": [{ "from_points": 1, "wait_ms": 3_600_000 }] }
    });
    let server = Local::start(&folder, changes);
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let reference = client.play_duel("a", "b");
    let left = json!({ "do": "left_early", "match": reference, "player": "b" });
    assert_eq!(client.ok(left.clone())["recorded_now"], json!(true));
    assert_eq!(client.ok(left)["recorded_now"], json!(false));
    client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
    let penalty = client.ok(json!({ "do": "penalty", "player": "b" }));
    assert_eq!(penalty["points"], json!(4));
    let join = json!({ "do": "join", "player": "b", "formats": ["duel"] });
    let refused = client.refused(join.clone(), "blocked");
    assert_eq!(
        refused["error"]["players"],
        json!([{ "player": "b", "until_ms": penalty["blocked_until_ms"] }])
    );
    assert_eq!(
        client.ok(json!({ "do": "pardon", "player": "b" }))["forgiven"],
        json!(true)
    );
    client.ok(join);
    client.refused(json!({ "do": "penalty", "player": "" }), "invalid_id");
}

#[test]
fn p4_a_player_joins_with_the_stored_rating() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let reference = client.play_duel("a", "b");
    client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
    client.ok(json!({ "do": "clear", "match": reference }));
    assert_eq!(
        client.join("a", "duel")["players"][0]["rating"],
        json!(1516)
    );
    // Each format has its own list here.
    assert_eq!(client.join("b", "4v4")["players"][0]["rating"], json!(1500));
    client.ok(json!({ "do": "leave", "player": "a" }));
    // A given rating is used for this stay and does not change the list.
    let join = json!({ "do": "join", "player": "a", "rating": 1800, "formats": ["duel"] });
    assert_eq!(client.ok(join)["players"][0]["rating"], json!(1800));
    let rating = json!({ "do": "rating", "player": "a", "format": "duel" });
    assert_eq!(client.ok(rating)["rating"], json!(1516));
    let top = client.ok(json!({ "do": "top", "format": "duel", "count": 1 }));
    assert_eq!(top["players"], json!([{ "player": "a", "rating": 1516 }]));
    client.refused(json!({ "do": "top", "format": "chess" }), "unknown_format");
    let nobody = json!({ "do": "rating", "player": "a\n", "format": "duel" });
    client.refused(nobody, "invalid_id");
}

#[test]
fn p5_formats_can_share_a_rating_list() {
    let folder = TempFolder::new();
    let changes = json!({ "formats": [
        { "name": "duel", "sides": 2, "players": 1, "rating": "elo", "rating_list": "all" },
        { "name": "fast", "sides": 2, "players": 1, "rating": "elo", "rating_list": "all" },
        { "name": "fun", "sides": 2, "players": 1, "rating_list": "all" },
    ]});
    let server = Local::start(&folder, changes);
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let reference = client.play_duel("a", "b");
    client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
    client.ok(json!({ "do": "clear", "match": reference }));
    let join = json!({ "do": "join", "player": "a", "formats": ["fast", "duel"] });
    assert_eq!(client.ok(join)["players"][0]["rating"], json!(1516));
    client.ok(json!({ "do": "leave", "player": "a" }));

    // An unrated match reads the list but never writes it, whatever ratings
    // the players brought along.
    for (player, rating) in [("a", 3000), ("c", 100)] {
        let join = json!({ "do": "join", "player": player, "rating": rating, "formats": ["fun"] });
        client.ok(join);
    }
    let formed = client.event("match_formed");
    client.accept_all(&formed);
    client.ok(json!({ "do": "start", "match": formed["match"] }));
    client.ok(json!({ "do": "result", "match": formed["match"], "ranks": [1, 2] }));
    for (player, rating, stored) in [("a", 1516, true), ("c", 1500, false)] {
        let answer = client.ok(json!({ "do": "rating", "player": player, "format": "fun" }));
        assert_eq!(answer["rating"], json!(rating));
        assert_eq!(answer["stored"], json!(stored));
    }
}

#[test]
fn p6_any_client_can_report_any_match() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut first = server.client();
    let mut second = server.client();
    first.ok(json!({ "do": "subscribe" }));
    let reference = first.play_duel("a", "b");
    let result = json!({ "do": "result", "match": reference, "ranks": [2, 1] });
    assert_eq!(second.ok(result.clone())["result"], json!("counted"));
    assert_eq!(first.ok(result)["result"], json!("already_counted"));
}

#[test]
fn v1_every_subscriber_gets_every_event_in_order() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut watchers: Vec<Client> = (0..3).map(|_| server.client()).collect();
    for watcher in &mut watchers {
        watcher.ok(json!({ "do": "subscribe" }));
    }
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    for _ in 0..20 {
        let reference = client.play_duel("a", "b");
        client.ok(json!({ "do": "result", "match": reference, "ranks": [1, 2] }));
        client.ok(json!({ "do": "clear", "match": reference }));
    }
    let last = client.ok(json!({ "do": "queue" }))["next_event"]
        .as_u64()
        .unwrap()
        - 1;
    let seen: Vec<Vec<Value>> = watchers
        .iter_mut()
        .map(|watcher| {
            // Three formats and one event before the first one would be four.
            let mut events = Vec::new();
            while events
                .last()
                .is_none_or(|e: &Value| e["number"] != json!(last))
            {
                events.push(watcher.read().unwrap());
            }
            events
        })
        .collect();
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[0], seen[2]);
    let numbers: Vec<u64> = seen[0]
        .iter()
        .map(|e| e["number"].as_u64().unwrap())
        .collect();
    assert_eq!(numbers, (3..=last).collect::<Vec<u64>>());
}

/// A client that keeps losing its connection sees the same events as one that
/// never does: none twice and none missing.
#[test]
fn v2_a_client_that_comes_back_misses_nothing() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut steady = server.client();
    steady.ok(json!({ "do": "subscribe" }));
    let mut seen: Vec<Value> = Vec::new();
    let mut next = 3;
    for round in 0..10 {
        let mut shaky = server.client();
        let answer = shaky.ok(json!({ "do": "subscribe", "run": server.run, "from": next }));
        assert_eq!(answer["next_event"], json!(next));
        steady.join(&format!("p{round}"), "4v4");
        steady.ok(json!({ "do": "leave", "player": format!("p{round}") }));
        // It reads some of what there is and is gone.
        for _ in 0..=(round % 3) {
            let last = steady.ok(json!({ "do": "queue" }))["next_event"]
                .as_u64()
                .unwrap();
            if next < last {
                let event = shaky.read().unwrap();
                next = event["number"].as_u64().unwrap() + 1;
                seen.push(event);
            }
        }
    }
    let mut shaky = server.client();
    shaky.ok(json!({ "do": "subscribe", "run": server.run, "from": next }));
    let last = steady.ok(json!({ "do": "queue" }))["next_event"]
        .as_u64()
        .unwrap();
    while next < last {
        seen.push(shaky.read().unwrap());
        next += 1;
    }
    assert_eq!(seen, steady.events);
}

/// The state and the events fit together: whoever subscribes, reads the state
/// and drops events below `next_event` counts nothing twice.
#[test]
fn v2_the_state_says_which_events_it_contains() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({ "limits": { "keep_events": 1 } }));
    let mut client = server.client();
    client.join("a", "4v4");
    let old = json!({ "do": "subscribe", "run": server.run, "from": 1 });
    client.refused(old, "events_gone");
    let subscribed = client.ok(json!({ "do": "subscribe" }));
    let queue = client.ok(json!({ "do": "queue" }));
    assert_eq!(queue["next_event"], subscribed["next_event"]);
    client.join("b", "4v4");
    assert_eq!(client.event("joined")["number"], queue["next_event"]);
}

#[test]
fn v3_a_match_event_is_enough_to_run_the_match() {
    let folder = TempFolder::new();
    let server = Local::start_manual(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    server.set_clock(700);
    client.join("a", "duel");
    client.join("b", "duel");
    let formed = client.event("match_formed");
    assert_eq!(formed["format"], json!("duel"));
    assert_eq!(
        formed["place"],
        json!({ "server": "zone", "arena": "one", "slot": "1" })
    );
    assert_eq!(formed["answer_before_ms"], json!(CLOCK_START_MS + 15_700));
    assert_eq!(players_of(&formed), ["a", "b"]);
    server.set_clock(1_000);
    client.accept_all(&formed);
    let ready = client.event("match_ready");
    assert_eq!(ready["start_before_ms"], json!(CLOCK_START_MS + 61_000));
    assert_eq!(ready["sides"], formed["sides"]);
    // The zone does not start it. Nobody is to blame and everybody is back.
    server.set_clock(61_000);
    assert_eq!(
        client.event("match_ended")["reason"],
        json!("start_timed_out")
    );
    client.event("requeued");
    client.event("requeued");
}

#[test]
fn t2_the_last_moment_counts_and_the_deadline_does_not() {
    let folder = TempFolder::new();
    let server = Local::start_manual(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    client.join("a", "duel");
    client.join("b", "duel");
    let formed = client.event("match_formed");
    let answer = |player: &str| json!({ "do": "answer", "match": formed["match"], "player": player, "answer": "accept" });
    server.set_clock(14_999);
    client.ok(answer("a"));
    server.set_clock(15_000);
    client.refused(answer("b"), "wrong_state");
}

#[test]
fn t3_matches_are_formed_without_being_asked_for_free_places_only() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, json!({}));
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    for player in 0..6 {
        client.join(&format!("p{player}"), "duel");
    }
    let first = client.event("match_formed");
    let second = client.event("match_formed");
    assert_ne!(first["place"], second["place"]);
    client.accept_all(&first);
    client.ok(json!({ "do": "start", "match": first["match"] }));
    // The third pair waits until a place is said to be clear.
    client.ok(json!({ "do": "cancel", "match": first["match"] }));
    let queue = client.ok(json!({ "do": "queue" }));
    assert_eq!(queue["groups"].as_array().unwrap().len(), 2);
    client.ok(json!({ "do": "clear", "match": first["match"] }));
    assert_eq!(client.event("match_formed")["place"], first["place"]);
}

/// With the real clock, a ready check ends by itself.
#[test]
fn t1_deadlines_pass_without_any_request() {
    let folder = TempFolder::new();
    let changes = json!({
        "formats": [{ "name": "duel", "sides": 2, "players": 1, "ready_ms": 50 }]
    });
    let server = Local::start(&folder, changes);
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    client.join("a", "duel");
    client.join("b", "duel");
    let formed = client.event("match_formed");
    let ended = client.event("match_ended");
    assert_eq!(ended["reason"], json!("ready_check_failed"));
    assert!(ended["at_ms"].as_u64() >= formed["answer_before_ms"].as_u64());
}
