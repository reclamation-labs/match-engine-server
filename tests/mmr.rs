//! Formats with an MMR, over a real connection.

mod common;

use common::{Client, Local, TempFolder};
use match_engine::ladder::{Ladder, Pilot, Report};
use match_engine::ratings::Ranking;
use match_engine::subspace;
use serde_json::{Value, json};

fn formats() -> Value {
    json!({ "formats": [
        { "mode": "eg-baseduel-1v1" },
        { "mode": "eg-baseduel-4v4", "name": "bd" },
        { "name": "own", "sides": 2, "players": 1, "starting_rating": 1000, "after_match": "requeue",
          "rating": { "mmr": "openskill", "margin": 0.5, "placement_matches": 2,
                      "teammates": { "weight": 0.5, "points_for_double": 200 } } },
        { "name": "plain", "sides": 2, "players": 1, "rating": "elo" },
    ] })
}

/// Play a match and return what the result answered and the event about it.
fn play(client: &mut Client, players: &[&str], format: &str, details: Value) -> (Value, Value) {
    for player in players {
        let place = client.ok(json!({ "do": "player", "player": player }));
        if place["where"] == json!("absent") {
            client.join(player, format);
        }
    }
    let formed = client.event("match_formed");
    client.accept_all(&formed);
    client.ok(json!({ "do": "start", "match": formed["match"] }));
    let mut result = json!({ "do": "result", "match": formed["match"], "ranks": [1, 2] });
    for (name, value) in details.as_object().unwrap() {
        result[name] = value.clone();
    }
    let answer = client.ok(result);
    let ended = client.event("match_ended");
    client.ok(json!({ "do": "clear", "match": formed["match"] }));
    (answer, ended)
}

#[test]
fn p7_a_match_moves_skills_as_the_library_does_and_they_survive() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, formats());
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let players = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let pilots: Vec<Value> = players
        .iter()
        .enumerate()
        .map(|(at, p)| json!({ "player": p, "performance": at + 1 }))
        .collect();
    let details = json!({ "margin": 0.6, "pilots": pilots });
    let (answer, ended) = play(&mut client, &players, "bd", details);
    assert_eq!(
        answer["ratings"], ended["ratings"],
        "the event says the same"
    );

    let rules = subspace::mode("eg-baseduel-4v4").unwrap().ladder_rules();
    let mut ladder = Ladder::new(rules).unwrap();
    let sides: Vec<Vec<Pilot>> = answer["ratings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|side| {
            let one = |c: &Value| {
                let name = c["player"].as_str().unwrap();
                let did = players.iter().position(|p| *p == name).unwrap() + 1;
                Pilot::new(name).with_performance(did as f64)
            };
            side.as_array().unwrap().iter().map(one).collect()
        })
        .collect();
    ladder
        .record(Report::new("m", 0, sides, Ranking::winner(0, 2).unwrap()).with_margin(0.6))
        .unwrap();
    let check = |client: &mut Client| {
        for player in players {
            let found = client.ok(json!({ "do": "rating", "player": player, "format": "bd" }));
            let skill = ladder.standing(player).unwrap().skill;
            assert_eq!(found["rating"], json!(skill.matchmaking()));
            assert_eq!(found["proven"], json!(skill.proven()));
            assert_eq!(found["matches"], json!(1));
            assert_eq!(found["placed"], json!(false));
            assert_eq!(found["stored"], json!(true));
        }
    };
    check(&mut client);
    // Reporting again changes nothing and says the same.
    let again = json!({ "do": "result", "match": ended["match"], "ranks": [1, 2] });
    let again = client.ok(again);
    assert_eq!(again["result"], json!("already_counted"));
    assert_eq!(again["ratings"], answer["ratings"]);

    drop(client);
    server.stop().unwrap();
    let server = Local::start(&folder, formats());
    check(&mut server.client());
}

#[test]
fn p8_placement_chances_and_even_teams() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, formats());
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let top = json!({ "do": "top", "format": "own" });
    let unknown = client.ok(json!({ "do": "rating", "player": "a", "format": "own" }));
    assert_eq!(unknown["rating"], json!(1000));
    assert_eq!(unknown["stored"], json!(false));
    let (first, _) = play(&mut client, &["a", "b"], "own", json!({}));
    assert_eq!(client.ok(top.clone())["players"], json!([]));
    // Both are back in the queue, with their new ratings.
    let winner = first["ratings"][0][0].clone();
    let second = client.event("match_formed");
    let waited = second["sides"].to_string();
    assert!(waited.contains(&winner["after"].to_string()), "{waited}");
    client.accept_all(&second);
    client.ok(json!({ "do": "start", "match": second["match"] }));
    client.ok(json!({ "do": "result", "match": second["match"], "ranks": [1, 1] }));
    let board = client.ok(top);
    assert_eq!(board["players"].as_array().unwrap().len(), 2);
    assert_eq!(board["players"][0]["player"], winner["player"]);

    let loser = first["ratings"][1][0]["player"].clone();
    let sides = json!([[winner["player"]], [loser]]);
    let chance = client.ok(json!({ "do": "chance", "format": "own", "sides": sides }));
    assert!(chance["chances"][0].as_f64().unwrap() > 0.5);
    let all = json!([winner["player"], loser, "new-1", "new-2"]);
    let teams = client.ok(json!({ "do": "teams", "format": "own", "players": all }));
    let with_winner = teams["sides"].as_array().unwrap().iter();
    let mut with_winner = with_winner.filter(|s| s.as_array().unwrap().contains(&winner["player"]));
    assert!(
        with_winner
            .next()
            .unwrap()
            .as_array()
            .unwrap()
            .contains(&loser)
    );

    for (request, code) in [
        (
            json!({ "do": "chance", "format": "plain", "sides": [["a"], ["b"]] }),
            "no_mmr",
        ),
        (
            json!({ "do": "teams", "format": "plain", "players": ["a", "b"] }),
            "no_mmr",
        ),
        (
            json!({ "do": "chance", "format": "own", "sides": [["a"], ["a"]] }),
            "bad_message",
        ),
        (
            json!({ "do": "chance", "format": "own", "sides": [["a"]] }),
            "bad_message",
        ),
        (
            json!({ "do": "chance", "format": "own", "sides": [["a"], []] }),
            "bad_message",
        ),
        (
            json!({ "do": "teams", "format": "own", "players": ["a"] }),
            "bad_message",
        ),
        (
            json!({ "do": "teams", "format": "own", "players": ["a", ""] }),
            "bad_message",
        ),
        (
            json!({ "do": "teams", "format": "none", "players": ["a", "b"] }),
            "unknown_format",
        ),
    ] {
        client.refused(request, code);
    }
}

#[test]
fn p7_substitutes_count_for_their_part_and_wrong_details_change_nothing() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, formats());
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    client.join("a", "eg-baseduel-1v1");
    client.join("b", "eg-baseduel-1v1");
    let formed = client.event("match_formed");
    client.accept_all(&formed);
    client.ok(json!({ "do": "start", "match": formed["match"] }));
    let first = formed["sides"][0][0]["player"].clone();
    let report = |more: Value| {
        let mut result = json!({ "do": "result", "match": formed["match"], "ranks": [1, 2] });
        for (name, value) in more.as_object().unwrap() {
            result[name] = value.clone();
        }
        result
    };
    for wrong in [
        json!({ "margin": 1.5 }),
        json!({ "stake": -1 }),
        json!({ "margin": "wide" }),
        json!({ "pilots": [{ "player": "sub" }] }),
        json!({ "pilots": [{ "player": "sub", "side": 3 }] }),
        json!({ "pilots": [{ "player": "sub", "side": 1, "share": 0 }] }),
        json!({ "pilots": [{ "player": first, "side": 2 }] }),
        json!({ "pilots": [{ "player": first }, { "player": first }] }),
        json!({ "pilots": [{ "player": first, "performance": -1 }] }),
        json!({ "pilots": [{ "player": first, "goals": 3 }] }),
    ] {
        client.refused(report(wrong), "bad_message");
    }
    let running = client.ok(json!({ "do": "matches" }));
    assert_eq!(running["matches"][0]["state"], json!("active"));
    let answer = client.ok(report(json!({ "pilots": [
        { "player": first, "share": 0.75 },
        { "player": "sub", "side": 1, "share": 0.25 },
    ] })));
    let side = answer["ratings"][0].as_array().unwrap();
    let gain =
        |at: usize| side[at]["after"].as_i64().unwrap() - side[at]["before"].as_i64().unwrap();
    assert_eq!(side[1]["player"], json!("sub"));
    assert!(gain(0) > 2 * gain(1) && gain(1) > 0);
}

/// A substitute who waits for something else keeps the rating of that.
#[test]
fn p7_a_rating_goes_to_nobody_who_waits_for_another_list() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, formats());
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    client.join("sub", "own");
    let sub = json!({ "pilots": [{ "player": "sub", "side": 1, "share": 0.5 }] });
    play(&mut client, &["a", "b"], "eg-baseduel-1v1", sub);
    let queue = client.ok(json!({ "do": "queue" }));
    assert_eq!(queue["groups"][0]["players"][0]["rating"], json!(1000));
}

#[test]
fn p7_a_zone_that_changes_from_elo_keeps_its_ratings() {
    let folder = TempFolder::new();
    let elo = json!({ "formats": [
        { "name": "duel", "sides": 2, "players": 1, "rating": "elo" }
    ] });
    let mmr = json!({ "formats": [
        { "name": "duel", "sides": 2, "players": 1, "rating": { "mmr": "glicko" } }
    ] });
    let server = Local::start(&folder, elo);
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let (answer, _) = play(&mut client, &["a", "b"], "duel", json!({}));
    let winner = answer["ratings"][0][0]["player"].clone();
    drop(client);
    server.stop().unwrap();
    let server = Local::start(&folder, mmr);
    let mut client = server.client();
    let found = client.ok(json!({ "do": "rating", "player": winner, "format": "duel" }));
    assert_eq!(
        (&found["rating"], &found["uncertainty"]),
        (&json!(1516), &json!(300))
    );
    assert_eq!(found["matches"], json!(0));
}

#[test]
fn p7_a_match_without_a_stake_moves_nothing() {
    let folder = TempFolder::new();
    let server = Local::start(&folder, formats());
    let mut client = server.client();
    client.ok(json!({ "do": "subscribe" }));
    let bots = json!({ "stake": 0 });
    let (answer, _) = play(&mut client, &["a", "b"], "eg-baseduel-1v1", bots);
    assert_eq!(answer["ratings"][0][0]["after"], json!(1500));
    let found = client.ok(json!({ "do": "rating", "player": "a", "format": "eg-baseduel-1v1" }));
    assert_eq!(
        (&found["rating"], &found["matches"]),
        (&json!(1500), &json!(0))
    );
}
