//! Messages: reading requests, and the codes of refusals. The meaning of each
//! is described in `docs/protocol.md`.

use match_engine::conduct::ReadyAnswer;
use match_engine::engine::{EngineError, MatchRef};
use match_engine::format::{MAX_SIDE_PLAYERS, MAX_SIDES};
use match_engine::formation::{FormationError, MAX_FORMATS, MAX_GROUP_PLAYERS};
use serde_json::{Map, Value, json};

use crate::fields::{Fields, Problem, decimal, number, rating, read_json, short_list, text};
use crate::view;

/// The version of the messages. A client names it in `hello`.
pub const PROTOCOL: u64 = 1;

/// Most entries `top` gives at once.
pub const MAX_TOP: u64 = 100;

/// Most bytes in an `id` that is a string.
const MAX_ID_BYTES: usize = 64;

macro_rules! codes {
    ($($name:ident => $text:literal,)*) => {
        /// The stable name of a refusal.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Code { $($name,)* }

        impl Code {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            pub fn name(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }
        }
    };
}

codes! {
    // The connection.
    BadJson => "bad_json",
    BadMessage => "bad_message",
    BadToken => "bad_token",
    HelloAgain => "hello_again",
    HelloExpected => "hello_expected",
    HelloTimeout => "hello_timeout",
    IdleTimeout => "idle_timeout",
    Internal => "internal",
    LineTooLong => "line_too_long",
    NotUtf8 => "not_utf8",
    StorageFailed => "storage_failed",
    TooManyConnections => "too_many_connections",
    UnknownRequest => "unknown_request",
    UnsupportedProtocol => "unsupported_protocol",
    // The queue.
    AlreadyQueued => "already_queued",
    Blocked => "blocked",
    DifferentRatingLists => "different_rating_lists",
    DuplicateGroup => "duplicate_group",
    DuplicatePlayer => "duplicate_player",
    GroupTooLarge => "group_too_large",
    InMatch => "in_match",
    InvalidId => "invalid_id",
    NoFormat => "no_format",
    NoMmr => "no_mmr",
    NoPlayers => "no_players",
    NotQueued => "not_queued",
    QueueFull => "queue_full",
    UnknownFormat => "unknown_format",
    // Matches.
    MatchLost => "match_lost",
    MatchNotEnded => "match_not_ended",
    MatchTooOld => "match_too_old",
    NotInMatch => "not_in_match",
    OtherRun => "other_run",
    ResultConflict => "result_conflict",
    UnknownMatch => "unknown_match",
    WrongNumberOfSides => "wrong_number_of_sides",
    WrongState => "wrong_state",
    // Events.
    AlreadySubscribed => "already_subscribed",
    EventsGone => "events_gone",
    EventsNotYet => "events_not_yet",
    EventsOtherRun => "events_other_run",
}

/// Why a request was refused.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: Code,
    pub text: String,
    /// More fields for the error, for programs.
    pub details: Map<String, Value>,
}

impl Refusal {
    pub fn new(code: Code, text: impl std::fmt::Display) -> Self {
        Self {
            code,
            text: text.to_string(),
            details: Map::new(),
        }
    }

    pub fn with(mut self, field: &str, value: impl Into<Value>) -> Self {
        self.details.insert(field.to_string(), value.into());
        self
    }
}

impl From<Problem> for Refusal {
    fn from(problem: Problem) -> Self {
        Self::new(Code::BadMessage, problem)
    }
}

impl From<EngineError> for Refusal {
    fn from(error: EngineError) -> Self {
        use EngineError as E;
        use FormationError as F;
        let text = error.to_string();
        let plain = |code| Self::new(code, &text);
        match &error {
            E::InvalidId => plain(Code::InvalidId),
            E::AlreadyQueued { player } => {
                plain(Code::AlreadyQueued).with("player", player.as_str())
            }
            E::InMatch { player, reference } => plain(Code::InMatch)
                .with("player", player.as_str())
                .with("match", view::reference(reference)),
            E::NotQueued { player } => plain(Code::NotQueued).with("player", player.as_str()),
            E::DuplicateGroup { group } => {
                plain(Code::DuplicateGroup).with("group", group.as_str())
            }
            E::Blocked { players } => {
                let players: Vec<Value> = players
                    .iter()
                    .map(|(player, until)| json!({ "player": player, "until_ms": until }))
                    .collect();
                plain(Code::Blocked).with("players", players)
            }
            E::GroupTooLarge { .. } => plain(Code::GroupTooLarge),
            E::Full => plain(Code::QueueFull),
            E::WrongInstance => plain(Code::OtherRun),
            E::UnknownMatch => plain(Code::UnknownMatch),
            E::ForgottenMatch => plain(Code::MatchTooOld),
            E::WrongState { state } => Self::new(
                Code::WrongState,
                format!("not possible while the match is {}", view::state(state)),
            )
            .with("state", view::state(state)),
            E::NotInMatch { player } => plain(Code::NotInMatch).with("player", player.as_str()),
            E::WrongNumberOfSides { expected, .. } => {
                plain(Code::WrongNumberOfSides).with("expected", *expected)
            }
            E::ResultConflict { recorded } => {
                plain(Code::ResultConflict).with("recorded", recorded.places())
            }
            E::MatchNotEnded => plain(Code::MatchNotEnded),
            E::Formation(F::GroupSize { players: 0 }) => plain(Code::NoPlayers),
            E::Formation(F::GroupSize { .. }) => plain(Code::GroupTooLarge),
            E::Formation(F::DuplicatePlayer(player)) => {
                plain(Code::DuplicatePlayer).with("player", player.as_str())
            }
            E::Formation(F::NoFormat(_)) => plain(Code::NoFormat),
            E::Formation(F::UnknownFormat { format, .. }) => {
                plain(Code::UnknownFormat).with("format", format.as_str())
            }
            // The server does not make calls that lead to the others.
            _ => plain(Code::Internal),
        }
    }
}

/// What a client asks for. `hello` is handled before all others and is not
/// here.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Ping,
    Join {
        /// The name of a group, or `None` for one player alone.
        group: Option<String>,
        players: Vec<(String, Option<i32>)>,
        formats: Vec<String>,
        waited_ms: Option<u64>,
    },
    Leave {
        player: String,
    },
    Player {
        player: String,
    },
    Queue,
    Matches,
    Formats,
    Answer {
        reference: MatchRef,
        player: String,
        answer: ReadyAnswer,
    },
    Start {
        reference: MatchRef,
    },
    LeftEarly {
        reference: MatchRef,
        player: String,
    },
    Result {
        reference: MatchRef,
        ranks: Vec<u32>,
        details: Details,
    },
    Cancel {
        reference: MatchRef,
    },
    Clear {
        reference: MatchRef,
    },
    Penalty {
        player: String,
    },
    Pardon {
        player: String,
    },
    Rating {
        player: String,
        format: String,
    },
    Top {
        format: String,
        count: usize,
    },
    /// Who would win, for sides of player names.
    Chance {
        format: String,
        sides: Vec<Vec<String>>,
    },
    /// Two even teams out of these.
    Teams {
        format: String,
        players: Vec<String>,
    },
    /// With the number to begin with and the run it belongs to.
    Subscribe {
        from: Option<(String, u64)>,
    },
    /// A line that could not be read as a request. It waits in line like the
    /// others, so that answers keep the order of the requests.
    Refused(Refusal),
}

/// What a result can say besides the ranks. Only formats with an MMR use it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Details {
    pub margin: Option<f64>,
    pub stake: Option<f64>,
    pub pilots: Vec<PilotDetails>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PilotDetails {
    pub player: String,
    /// The side, from 1, of somebody who came in for another player.
    pub side: Option<usize>,
    pub share: f64,
    pub performance: Option<f64>,
}

/// The first message of a client.
#[derive(Debug)]
pub struct Hello {
    pub protocol: u64,
    pub token: String,
}

/// Read a line as a JSON object, and take its `id` out.
fn open(line: &[u8]) -> (Option<Value>, Result<Fields, Refusal>) {
    let Ok(line) = std::str::from_utf8(line) else {
        let refusal = Refusal::new(Code::NotUtf8, "the line is not UTF-8");
        return (None, Err(refusal));
    };
    // The error of the parser says where, and does not repeat the line.
    let mut value: Value = match read_json(line) {
        Ok(value) => value,
        Err(Ok(problem)) => return (None, Err(problem.into())),
        Err(Err(e)) => return (None, Err(Refusal::new(Code::BadJson, e))),
    };
    let id = value.as_object_mut().and_then(|map| map.remove("id"));
    match id {
        Some(Value::String(id)) if id.len() > MAX_ID_BYTES => {
            let text = format!("id: must be at most {MAX_ID_BYTES} bytes long");
            (None, Err(Refusal::new(Code::BadMessage, text)))
        }
        Some(id) if !(id.is_string() || id.is_u64() || id.is_i64()) => {
            let text = "id: must be a string or a whole number";
            (None, Err(Refusal::new(Code::BadMessage, text)))
        }
        id => (id, Fields::new(value, "").map_err(Refusal::from)),
    }
}

/// Read the first line of a connection.
pub fn read_hello(line: &[u8]) -> (Option<Value>, Result<Hello, Refusal>) {
    let (id, fields) = open(line);
    let hello = fields.and_then(|mut fields| {
        if fields.optional("do").as_ref().and_then(Value::as_str) != Some("hello") {
            let text = "the first message must be hello";
            return Err(Refusal::new(Code::HelloExpected, text));
        }
        let protocol = fields.number("protocol", 0, u64::MAX)?;
        // Another version may have other fields, so look at nothing else.
        if protocol != PROTOCOL {
            let text = format!("this server speaks protocol {PROTOCOL}");
            return Err(
                Refusal::new(Code::UnsupportedProtocol, text).with("supported", vec![PROTOCOL])
            );
        }
        let token = fields.text("token")?;
        fields.end()?;
        Ok(Hello { protocol, token })
    });
    (id, hello)
}

/// Read any later line.
pub fn read_request(line: &[u8]) -> (Option<Value>, Request) {
    let (id, fields) = open(line);
    let request = fields
        .and_then(read_fields)
        .unwrap_or_else(Request::Refused);
    (id, request)
}

fn read_fields(mut fields: Fields) -> Result<Request, Refusal> {
    let what = fields.text("do")?;
    let request = match what.as_str() {
        "ping" => Request::Ping,
        "join" => join(&mut fields)?,
        "leave" => Request::Leave {
            player: fields.text("player")?,
        },
        "player" => Request::Player {
            player: fields.text("player")?,
        },
        "queue" => Request::Queue,
        "matches" => Request::Matches,
        "formats" => Request::Formats,
        "answer" => Request::Answer {
            reference: reference(&mut fields)?,
            player: fields.text("player")?,
            answer: answer(&mut fields)?,
        },
        "start" => Request::Start {
            reference: reference(&mut fields)?,
        },
        "left_early" => Request::LeftEarly {
            reference: reference(&mut fields)?,
            player: fields.text("player")?,
        },
        "result" => Request::Result {
            reference: reference(&mut fields)?,
            ranks: ranks(&mut fields)?,
            details: details(&mut fields)?,
        },
        "cancel" => Request::Cancel {
            reference: reference(&mut fields)?,
        },
        "clear" => Request::Clear {
            reference: reference(&mut fields)?,
        },
        "penalty" => Request::Penalty {
            player: fields.text("player")?,
        },
        "pardon" => Request::Pardon {
            player: fields.text("player")?,
        },
        "rating" => Request::Rating {
            player: fields.text("player")?,
            format: fields.text("format")?,
        },
        "top" => Request::Top {
            format: fields.text("format")?,
            count: fields.number_or("count", 10, 1, MAX_TOP)? as usize,
        },
        "chance" => Request::Chance {
            format: fields.text("format")?,
            sides: short_list(fields.required("sides")?, "sides", MAX_SIDES)?
                .into_iter()
                .enumerate()
                .map(|(at, side)| names(side, &format!("sides[{at}]"), MAX_SIDE_PLAYERS))
                .collect::<Result<_, _>>()?,
        },
        "teams" => Request::Teams {
            format: fields.text("format")?,
            players: names(fields.required("players")?, "players", 2 * MAX_SIDE_PLAYERS)?,
        },
        "subscribe" => subscribe(&mut fields)?,
        "hello" => {
            let text = "hello was said already";
            return Err(Refusal::new(Code::HelloAgain, text));
        }
        _ => {
            let text = "do: there is no such request";
            return Err(Refusal::new(Code::UnknownRequest, text));
        }
    };
    fields.end()?;
    Ok(request)
}

fn join(fields: &mut Fields) -> Result<Request, Problem> {
    let (group, players) = match fields.optional("group") {
        None => {
            let player = fields.text("player")?;
            (None, vec![(player, optional_rating(fields)?)])
        }
        Some(group) => {
            let mut players = Vec::new();
            for (at, item) in short_list(fields.required("players")?, "players", MAX_GROUP_PLAYERS)?
                .into_iter()
                .enumerate()
            {
                let mut member = Fields::new(item, &format!("players[{at}]"))?;
                players.push((member.text("player")?, optional_rating(&mut member)?));
                member.end()?;
            }
            (Some(text(group, "group")?), players)
        }
    };
    let formats = short_list(fields.required("formats")?, "formats", MAX_FORMATS)?
        .into_iter()
        .enumerate()
        .map(|(at, item)| text(item, &format!("formats[{at}]")))
        .collect::<Result<_, _>>()?;
    let waited_ms = match fields.optional("waited_ms") {
        None => None,
        Some(value) => Some(number(&value, "waited_ms", 0, u64::MAX)?),
    };
    Ok(Request::Join {
        group,
        players,
        formats,
        waited_ms,
    })
}

fn optional_rating(fields: &mut Fields) -> Result<Option<i32>, Problem> {
    let name = fields.name("rating");
    fields
        .optional("rating")
        .map(|value| rating(&value, &name))
        .transpose()
}

/// A match is named by one string, `run/number`.
fn reference(fields: &mut Fields) -> Result<MatchRef, Problem> {
    let text = fields.text("match")?;
    let parts = text
        .rsplit_once('/')
        .and_then(|(run, number)| Some((run.to_string(), number.parse().ok()?)));
    match parts {
        Some((instance, number)) => Ok(MatchRef { instance, number }),
        None => Err(Problem::new(
            "match",
            "must be the name of a match, such as r1-0123456789abcdef/1",
        )),
    }
}

fn answer(fields: &mut Fields) -> Result<ReadyAnswer, Problem> {
    match fields.text("answer")?.as_str() {
        "accept" => Ok(ReadyAnswer::Accepted),
        "decline" => Ok(ReadyAnswer::Declined),
        "no_answer" => Ok(ReadyAnswer::NoAnswer),
        "disconnected" => Ok(ReadyAnswer::Disconnected),
        _ => Err(Problem::new(
            "answer",
            "must be accept, decline, no_answer or disconnected",
        )),
    }
}

fn ranks(fields: &mut Fields) -> Result<Vec<u32>, Problem> {
    short_list(fields.required("ranks")?, "ranks", MAX_SIDES)?
        .iter()
        .enumerate()
        .map(|(at, value)| {
            number(value, &format!("ranks[{at}]"), 0, u64::from(u32::MAX)).map(|n| n as u32)
        })
        .collect()
}

fn names(value: Value, name: &str, max: usize) -> Result<Vec<String>, Problem> {
    short_list(value, name, max)?
        .into_iter()
        .enumerate()
        .map(|(at, item)| text(item, &format!("{name}[{at}]")))
        .collect()
}

fn details(fields: &mut Fields) -> Result<Details, Problem> {
    let mut part = |field: &str| {
        let value = fields.optional(field);
        value.map(|v| decimal(&v, field, 0.0, 1.0)).transpose()
    };
    let (margin, stake) = (part("margin")?, part("stake")?);
    let mut pilots = Vec::new();
    let given = fields
        .optional("pilots")
        .unwrap_or(Value::Array(Vec::new()));
    let most = 2 * MAX_SIDES * MAX_SIDE_PLAYERS;
    for (at, item) in short_list(given, "pilots", most)?.into_iter().enumerate() {
        let mut pilot = Fields::new(item, &format!("pilots[{at}]"))?;
        let side = match pilot.optional("side") {
            None => None,
            Some(v) => Some(number(&v, &pilot.name("side"), 1, MAX_SIDES as u64)? as usize),
        };
        let share = match pilot.optional("share") {
            None => 1.0,
            Some(value) => decimal(&value, &pilot.name("share"), f64::MIN_POSITIVE, 1.0)
                .map_err(|_| Problem::new(pilot.name("share"), "must be above 0 and up to 1"))?,
        };
        let performance = match pilot.optional("performance") {
            None => None,
            Some(value) => Some(decimal(&value, &pilot.name("performance"), 0.0, 1e9)?),
        };
        pilots.push(PilotDetails {
            player: pilot.text("player")?,
            side,
            share,
            performance,
        });
        pilot.end()?;
    }
    Ok(Details {
        margin,
        stake,
        pilots,
    })
}

fn subscribe(fields: &mut Fields) -> Result<Request, Problem> {
    let from = match (fields.optional("run"), fields.optional("from")) {
        (None, None) => None,
        (Some(run), Some(from)) => Some((text(run, "run")?, number(&from, "from", 1, u64::MAX)?)),
        _ => return Err(Problem::new("run", "and from must be given together")),
    };
    Ok(Request::Subscribe { from })
}

/// The answer to one request, as a line.
pub fn answer_line(id: Option<Value>, answer: Result<Map<String, Value>, Refusal>) -> String {
    let mut message = match answer {
        Ok(mut fields) => {
            fields.insert("ok".to_string(), json!(true));
            fields
        }
        Err(refusal) => {
            let mut error = refusal.details;
            error.insert("code".to_string(), json!(refusal.code.name()));
            error.insert("text".to_string(), json!(refusal.text));
            let mut fields = Map::new();
            fields.insert("ok".to_string(), json!(false));
            fields.insert("error".to_string(), Value::Object(error));
            fields
        }
    };
    if let Some(id) = id {
        message.insert("id".to_string(), id);
    }
    to_line(message)
}

pub fn to_line(message: Map<String, Value>) -> String {
    let mut line = Value::Object(message).to_string();
    line.push('\n');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(line: &str) -> Refusal {
        match read_request(line.as_bytes()).1 {
            Request::Refused(refusal) => refusal,
            request => panic!("{line} was read as {request:?}"),
        }
    }

    #[test]
    fn c5_ids_come_back_as_they_were() {
        for id in [
            json!("a \"quoted\" id"),
            json!(7),
            json!(-7),
            json!(u64::MAX),
        ] {
            let line = json!({ "do": "ping", "id": id }).to_string();
            assert_eq!(read_request(line.as_bytes()), (Some(id), Request::Ping));
        }
        // Also when the rest of the message is wrong.
        let (id, request) = read_request(br#"{"do":"dance","id":3}"#);
        assert_eq!(id, Some(json!(3)));
        assert!(matches!(request, Request::Refused(r) if r.code == Code::UnknownRequest));
        for id in ["null", "1.5", "[]", "true"] {
            let refusal = refused(&format!("{{\"do\":\"ping\",\"id\":{id}}}"));
            assert_eq!(refusal.code, Code::BadMessage);
        }
        let long = json!({ "do": "ping", "id": "x".repeat(65) }).to_string();
        assert_eq!(refused(&long).code, Code::BadMessage);
    }

    #[test]
    fn c5_wrong_fields_are_named() {
        for (line, name) in [
            (r#"{}"#, "do"),
            (r#"{"do":5}"#, "do"),
            (r#"{"do":"ping","extra":1}"#, "extra"),
            (r#"{"do":"leave"}"#, "player"),
            (r#"{"do":"join","player":"a"}"#, "formats"),
            (r#"{"do":"join","player":"a","formats":[1]}"#, "formats[0]"),
            (
                r#"{"do":"join","player":"a","rating":1.5,"formats":[]}"#,
                "rating",
            ),
            (
                r#"{"do":"join","player":"a","rating":2147483648,"formats":[]}"#,
                "rating",
            ),
            (
                r#"{"do":"join","group":"g","players":["a"],"formats":[]}"#,
                "players[0]",
            ),
            (
                r#"{"do":"join","group":"g","players":[{"player":"a","x":1}],"formats":[]}"#,
                "players[0].x",
            ),
            (r#"{"do":"start","match":"1"}"#, "match"),
            (r#"{"do":"start","match":"r1/-1"}"#, "match"),
            (r#"{"do":"result","match":"r1/1","ranks":[-1]}"#, "ranks[0]"),
            (r#"{"do":"top","format":"duel","count":101}"#, "count"),
            (r#"{"do":"subscribe","from":1}"#, "run"),
        ] {
            let refusal = refused(line);
            assert_eq!(refusal.code, Code::BadMessage, "{line}");
            assert!(refusal.text.starts_with(name), "{refusal:?}");
        }
        assert_eq!(refused("[1]").code, Code::BadMessage);
        assert_eq!(refused("{").code, Code::BadJson);
        assert_eq!(refused("{} {}").code, Code::BadJson);
    }

    #[test]
    fn c5_a_field_given_twice_is_refused() {
        let twice = r#"{"do":"result","match":"r1/1","ranks":[1,2],"ranks":[2,1]}"#;
        let refusal = refused(twice);
        assert_eq!(refusal.code, Code::BadMessage);
        assert_eq!(refusal.text, "ranks: appears twice in one object");
        let hello = br#"{"do":"hello","protocol":1,"token":"a","token":"b"}"#;
        assert_eq!(read_hello(hello).1.unwrap_err().code, Code::BadMessage);
    }

    #[test]
    fn c6_long_lists_are_refused_before_anything_is_made_of_them() {
        for (field, max) in [("formats", 16), ("players", 64), ("ranks", 16)] {
            for count in [max, max + 1] {
                let mut line = match field {
                    "ranks" => json!({ "do": "result", "match": "r1/1" }),
                    _ => json!({ "do": "join", "group": "g", "players": [], "formats": [] }),
                };
                line[field] = match field {
                    "formats" => json!(vec!["duel"; count]),
                    "players" => json!(vec![json!({ "player": "a" }); count]),
                    _ => json!(vec![1; count]),
                };
                let request = read_request(line.to_string().as_bytes()).1;
                match request {
                    Request::Refused(refusal) => {
                        assert_eq!(count, max + 1, "{refusal:?}");
                        assert!(
                            refusal
                                .text
                                .starts_with(&format!("{field}: must have at most"))
                        );
                    }
                    _ => assert_eq!(count, max, "{field}"),
                }
            }
        }
    }

    #[test]
    fn c3_errors_about_hello_do_not_repeat_the_token() {
        let secret = "do-not-repeat-this-secret";
        for line in [
            format!(r#"{{"do":"hello","protocol":"{secret}","token":"{secret}"}}"#),
            format!(r#"{{"do":"hello","protocol":2,"token":"{secret}"}}"#),
            format!(r#"{{"do":"hello","protocol":1,"token":["{secret}"]}}"#),
            format!(r#"{{"do":"hello","protocol":1,"token":"{secret}","x":1}}"#),
            format!(r#"{{"do":"hello","protocol":1,"token":"{secret}"#),
            format!(r#"{{"do":"{secret}"}}"#),
        ] {
            let refusal = read_hello(line.as_bytes()).1.unwrap_err();
            let shown = answer_line(None, Err(refusal));
            assert!(!shown.contains(secret), "{shown}");
        }
    }
}
