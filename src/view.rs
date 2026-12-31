//! How the things of the engine look in messages.

use std::collections::BTreeMap;

use match_engine::conduct::{ReadyAnswer, RenegKind, Standing};
use match_engine::engine::{
    EndReason, Engine, Event, EventKind, MatchRecord, MatchRef, MatchState, Place,
};
use match_engine::formation::{Entry, Player};
use match_engine::skill::{Skill, System};
use serde_json::{Map, Value, json};

use crate::settings::FormatEntry;
use crate::store::Change;

/// Build the fields of an object.
macro_rules! fields {
    ($($json:tt)+) => {
        match ::serde_json::json!({ $($json)+ }) {
            ::serde_json::Value::Object(map) => map,
            _ => ::serde_json::Map::new(),
        }
    };
}
pub(crate) use fields;

pub fn reference(reference: &MatchRef) -> String {
    format!("{}/{}", reference.instance, reference.number)
}

pub fn state(state: &MatchState) -> &'static str {
    match state {
        MatchState::ReadyCheck { .. } => "ready_check",
        MatchState::Ready { .. } => "ready",
        MatchState::Active => "active",
        MatchState::Ended { .. } => "ended",
    }
}

fn reason(reason: EndReason) -> &'static str {
    match reason {
        EndReason::ReadyCheckFailed => "ready_check_failed",
        EndReason::StartTimedOut => "start_timed_out",
        EndReason::Cancelled => "cancelled",
        EndReason::Settled => "settled",
    }
}

fn answer(answer: ReadyAnswer) -> &'static str {
    match answer {
        ReadyAnswer::Accepted => "accept",
        ReadyAnswer::Declined => "decline",
        ReadyAnswer::NoAnswer => "no_answer",
        ReadyAnswer::Disconnected => "disconnected",
        ReadyAnswer::Undecided => "undecided",
    }
}

fn reneg(kind: RenegKind) -> &'static str {
    match kind {
        RenegKind::Declined => "declined",
        RenegKind::NoAnswer => "no_answer",
        RenegKind::LeftEarly => "left_early",
    }
}

pub fn place(place: &Place) -> Value {
    json!({ "server": place.server, "arena": place.arena, "slot": place.slot })
}

pub fn players(players: &[Player]) -> Value {
    players
        .iter()
        .map(|p| json!({ "player": p.id, "rating": p.rating }))
        .collect()
}

/// A waiting group, as it is at the given time.
pub fn entry(entry: &Entry, now_ms: u64) -> Map<String, Value> {
    fields! {
        "group": entry.group.id(),
        "players": players(entry.group.members()),
        "formats": entry.formats,
        "waited_ms": now_ms.saturating_sub(entry.group.joined_ms()),
    }
}

/// Everything a zone needs to run a match.
pub fn record(record: &MatchRecord) -> Map<String, Value> {
    let ratings: BTreeMap<&str, i32> = record
        .entries
        .iter()
        .flat_map(|e| e.group.members())
        .map(|m| (m.id.as_str(), m.rating))
        .collect();
    let sides: Vec<Vec<Value>> = record
        .found
        .sides
        .iter()
        .map(|side| {
            side.players
                .iter()
                .map(|p| json!({ "player": p, "rating": ratings.get(p.as_str()) }))
                .collect()
        })
        .collect();
    let mut map = fields! {
        "match": reference(&record.reference),
        "format": record.found.format,
        "sides": sides,
        "state": state(&record.state),
        "formed_ms": record.formed_ms,
    };
    if let Some(at) = &record.place {
        map.insert("place".to_string(), place(at));
    }
    match record.state {
        MatchState::ReadyCheck { until_ms } => {
            let accepted: Vec<&String> = record.answers.keys().collect();
            map.insert("answer_before_ms".to_string(), json!(until_ms));
            map.insert("accepted".to_string(), json!(accepted));
        }
        MatchState::Ready { until_ms } => {
            map.insert("start_before_ms".to_string(), json!(until_ms));
        }
        MatchState::Active => {
            map.insert("left_early".to_string(), json!(record.left_early));
        }
        MatchState::Ended { at_ms, reason: why } => {
            map.insert("ended_ms".to_string(), json!(at_ms));
            map.insert("reason".to_string(), json!(reason(why)));
        }
    }
    if let Some(settlement) = &record.settlement {
        map.insert("ranks".to_string(), json!(settlement.ranking.places()));
        let changes = rating_changes(&changes(record));
        map.insert("ratings".to_string(), changes);
    }
    map
}

/// For each side, its players with their ratings before and after.
pub fn rating_changes(ratings: &[Vec<Change>]) -> Value {
    ratings
        .iter()
        .map(|side| -> Value { side.iter().map(rating_change).collect() })
        .collect()
}

fn rating_change(change: &Change) -> Value {
    let mut map = fields! {
        "player": change.player, "before": change.before, "after": change.after
    };
    if let Some((before, after)) = &change.skill {
        map.extend(fields! {
            "uncertainty_before": before.uncertainty.round() as i64,
            "uncertainty_after": after.uncertainty.round() as i64,
            "proven": after.proven(),
            "matches": after.matches,
        });
    }
    Value::Object(map)
}

/// A skill in an answer.
pub fn skill(player: &str, skill: &Skill) -> Map<String, Value> {
    fields! {
        "player": player,
        "rating": skill.matchmaking(),
        "uncertainty": skill.uncertainty.round() as i64,
        "proven": skill.proven(),
        "matches": skill.matches,
    }
}

/// The rating changes of a match, in the form in which they are stored.
pub fn changes(record: &MatchRecord) -> Vec<Vec<Change>> {
    let sides = record.settlement.iter().flat_map(|s| &s.ratings);
    sides
        .map(|side| {
            side.iter()
                .map(|c| Change {
                    player: c.player.clone(),
                    before: c.before,
                    after: c.after,
                    skill: None,
                })
                .collect()
        })
        .collect()
}

pub fn standing(player: &str, standing: &Standing) -> Map<String, Value> {
    fields! {
        "player": player,
        "points": standing.points,
        "blocked_until_ms": standing.blocked_until_ms,
    }
}

pub fn format(entry: &FormatEntry) -> Value {
    let format = entry.settings.format();
    let sides: Vec<Value> = format
        .sides()
        .iter()
        .map(|s| json!({ "min": s.min, "max": s.max }))
        .collect();
    json!({
        "format": format.name(),
        "sides": sides,
        "max_size_difference": format.max_size_difference(),
        "ready_ms": entry.settings.ready_ms(),
        "start_ms": entry.settings.start_ms(),
        "rated": entry.is_rated(),
        "rating_list": entry.rating_list,
        "starting_rating": entry.starting_rating,
        "mmr": entry.mmr.map(|mmr| match mmr.rules.system {
            System::Elo(_) => "elo",
            System::Glicko(_) => "glicko",
            System::OpenSkill(_) => "openskill",
            System::Custom { .. } => "custom",
        }),
    })
}

/// An event. The engine must be in the state right after the call that caused
/// it, so that the match in the event is as the event left it. `was_played`
/// says whether a match that ended had been started.
/// `mmr` has the changes of a match with an MMR, which the engine does not know.
pub fn event(
    engine: &Engine,
    event: &Event,
    was_played: bool,
    mmr: Option<&[Vec<Change>]>,
) -> Map<String, Value> {
    let named = |number: u64| json!(reference(&engine.reference(number)));
    let whole = |number: u64| match engine.match_record(&engine.reference(number)) {
        Ok(found) => record(found),
        Err(_) => fields! { "match": named(number) },
    };
    let (name, mut map) = match &event.kind {
        EventKind::FormatRegistered { format } => {
            ("format_registered", fields! { "format": format })
        }
        EventKind::RatingModelRegistered { version } => {
            ("rating_model_registered", fields! { "version": version })
        }
        EventKind::Joined { group } => {
            let waiting = engine.queue().find(|e| e.group.id() == group);
            (
                "joined",
                waiting.map_or_else(
                    || fields! { "group": group },
                    |waiting| entry(waiting, event.at_ms),
                ),
            )
        }
        EventKind::LeftQueue { group, player } => {
            ("left_queue", fields! { "group": group, "player": player })
        }
        EventKind::RatingUpdated { player, rating } => (
            "rating_updated",
            fields! { "player": player, "rating": rating },
        ),
        EventKind::MatchFormed { number } => ("match_formed", whole(*number)),
        EventKind::Answered {
            number,
            player,
            answer: given,
        } => (
            "answered",
            fields! { "match": named(*number), "player": player, "answer": answer(*given) },
        ),
        EventKind::MatchReady { number } => ("match_ready", whole(*number)),
        EventKind::MatchStarted { number } => ("match_started", whole(*number)),
        EventKind::PlayerLeftEarly { number, player } => (
            "player_left_early",
            fields! { "match": named(*number), "player": player },
        ),
        EventKind::MatchEnded { number, .. } => {
            let mut map = whole(*number);
            map.insert("clear_needed".to_string(), json!(was_played));
            if let Some(changes) = mmr {
                map.insert("ratings".to_string(), rating_changes(changes));
            }
            ("match_ended", map)
        }
        EventKind::Requeued { number, group } => (
            "requeued",
            fields! { "match": named(*number), "group": group },
        ),
        EventKind::Dissolved {
            number,
            group,
            released,
            waiting_since_ms,
        } => (
            "dissolved",
            fields! {
                "match": named(*number),
                "group": group,
                "released": released,
                "waited_ms": event.at_ms.saturating_sub(*waiting_since_ms),
            },
        ),
        EventKind::Reneged {
            number,
            player,
            kind,
            standing: now,
        } => {
            let mut map = standing(player, now);
            map.insert("match".to_string(), named(*number));
            map.insert("kind".to_string(), json!(reneg(*kind)));
            ("reneged", map)
        }
        EventKind::StandingImproved {
            player,
            standing: now,
        } => ("standing_improved", standing(player, now)),
        EventKind::Pardoned { player } => ("pardoned", fields! { "player": player }),
        EventKind::PlaceCleared { number, place: at } => (
            "place_cleared",
            fields! { "match": named(*number), "place": place(at) },
        ),
    };
    map.insert("event".to_string(), json!(name));
    map.insert("number".to_string(), json!(event.number));
    map.insert("at_ms".to_string(), json!(event.at_ms));
    map
}
