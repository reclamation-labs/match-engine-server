//! X2: an evening of 4v4 with the real program, killed again and again.
//!
//! The test is a zone. It keeps its own ratings, worked out by a formula
//! written here and not by the library, and counts a match only when the
//! server acknowledged it or a later run says that it is counted already.

mod common;

use std::collections::BTreeMap;

use common::{Client, Process, Random, TempFolder, players_of};
use serde_json::{Value, json};

const PILOTS: usize = 40;
const KILLS: usize = 10;

/// The zone's own view of the ratings.
struct Ledger(BTreeMap<String, i64>);

impl Ledger {
    fn rating(&self, player: &str) -> i64 {
        self.0.get(player).copied().unwrap_or(1500)
    }

    /// The rule as the library documents it: 32 points at stake, 400 points
    /// of difference are odds of ten to one, and everybody on a side moves by
    /// the same number of whole points.
    fn settle(&mut self, match_played: &Played) {
        let average = |side: &[String]| {
            side.iter().map(|p| self.rating(p)).sum::<i64>() as f64 / side.len() as f64
        };
        let [first, second] = &match_played.sides;
        let gap = average(first) - average(second);
        let expected = 1.0 / (1.0 + 10f64.powf(-gap / 400.0));
        let score = match match_played.ranks {
            [1, 2] => 1.0,
            [2, 1] => 0.0,
            _ => 0.5,
        };
        let change = (32.0 * (score - expected)).round() as i64;
        for (side, change) in [(first, change), (second, -change)] {
            for player in side {
                let rating = self.rating(player) + change;
                self.0.insert(player.clone(), rating);
            }
        }
    }

    fn compare(&self, client: &mut Client) {
        for pilot in 0..PILOTS {
            let player = name(pilot);
            let answer = client.ok(json!({ "do": "rating", "player": player, "format": "4v4" }));
            assert_eq!(answer["rating"], json!(self.rating(&player)), "{player}");
            assert_eq!(answer["stored"], json!(self.0.contains_key(&player)));
        }
    }
}

struct Played {
    reference: Value,
    sides: [Vec<String>; 2],
    ranks: [u32; 2],
}

impl Played {
    fn result(&self, id: usize) -> Value {
        json!({ "do": "result", "match": self.reference, "ranks": self.ranks, "id": id })
    }
}

fn name(pilot: usize) -> String {
    format!("pilot-{pilot:02}")
}

fn changes() -> Value {
    let places: Vec<Value> = (1..=5)
        .map(|n| json!({ "server": "zone", "arena": format!("match{n}"), "slot": "1" }))
        .collect();
    // Compacting often puts many snapshots in the way of the kills.
    json!({ "places": places, "limits": { "compact_after": 4 } })
}

/// Everybody who is absent joins, and five matches are played up to the point
/// where the results are known.
fn play_round(client: &mut Client, random: &mut Random) -> Vec<Played> {
    for pilot in 0..PILOTS {
        client.join(&name(pilot), "4v4");
    }
    let mut round = Vec::new();
    for _ in 0..PILOTS / 8 {
        let formed = client.event("match_formed");
        client.accept_all(&formed);
        client.ok(json!({ "do": "start", "match": formed["match"] }));
        let players = players_of(&formed);
        round.push(Played {
            reference: formed["match"].clone(),
            sides: [players[..4].to_vec(), players[4..].to_vec()],
            ranks: [[1, 2], [2, 1], [1, 1]][random.below(3)],
        });
    }
    round
}

#[test]
fn x2_an_evening_killed_many_times_loses_and_doubles_nothing() {
    let folder = TempFolder::new();
    let mut random = Random(0x0004_0004);
    let mut ledger = Ledger(BTreeMap::new());
    // Matches whose result was sent and not acknowledged.
    let mut open: Vec<Played> = Vec::new();
    // Every match counted, to report it again at the end.
    let mut counted: Vec<Played> = Vec::new();
    let mut lost = 0;
    let mut unheard = 0;
    let mut run = String::new();

    for life in 0..=KILLS {
        let mut process = Process::start(&folder, changes());
        assert_ne!(process.run, run);
        run = process.run.clone();
        let mut client = process.client();
        client.ok(json!({ "do": "subscribe" }));

        // First the results of the life before. What the new run knows was
        // saved just before the end; the rest never happened.
        for played in open.drain(..) {
            let answer = client.ask(played.result(0));
            if answer["result"] == json!("already_counted") {
                ledger.settle(&played);
                counted.push(played);
                unheard += 1;
            } else {
                assert_eq!(answer["error"]["code"], json!("match_lost"), "{answer}");
                lost += 1;
            }
        }
        ledger.compare(&mut client);

        // Two whole rounds in peace.
        for _ in 0..2 {
            for played in play_round(&mut client, &mut random) {
                let answer = client.ok(played.result(0));
                assert_eq!(answer["result"], json!("counted"));
                client.ok(json!({ "do": "clear", "match": played.reference }));
                ledger.settle(&played);
                counted.push(played);
            }
        }
        if life == KILLS {
            ledger.compare(&mut client);
            break;
        }

        // Then five results at once, and the end somewhere among them.
        let round = play_round(&mut client, &mut random);
        let mut all = String::new();
        for (id, played) in round.iter().enumerate() {
            all.push_str(&format!("{}\n", played.result(id)));
        }
        client.send_bytes(all.as_bytes());
        let wait_for = random.below(round.len());
        let mut acknowledged = 0;
        while acknowledged < wait_for {
            assert_eq!(client.answer()["result"], json!("counted"));
            acknowledged += 1;
        }
        process.child.kill().unwrap();
        process.child.wait().unwrap();
        // Some answers may still have been on their way.
        while let Some(line) = client.read_text() {
            // The last line may be cut.
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                break;
            };
            acknowledged += usize::from(message["result"] == json!("counted"));
        }
        for (at, played) in round.into_iter().enumerate() {
            if at < acknowledged {
                ledger.settle(&played);
                counted.push(played);
            } else {
                open.push(played);
            }
        }
    }

    // Every match of the whole evening is still known, once.
    let process = Process::start(&folder, changes());
    let mut client = process.client();
    for played in &counted {
        let answer = client.ok(played.result(0));
        assert_eq!(answer["result"], json!("already_counted"));
    }
    ledger.compare(&mut client);
    assert_eq!(counted.len() + lost, (KILLS + 1) * 10 + KILLS * 5);
    // The changes of a match add up to zero, so the sum never moves.
    let sum: i64 = (0..PILOTS).map(|p| ledger.rating(&name(p))).sum();
    assert_eq!(sum, 1500 * PILOTS as i64);
    println!(
        "{} matches counted, {unheard} of them without an answer, {lost} lost with their run",
        counted.len()
    );
}
