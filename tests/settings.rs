//! S2, C3 and C4: the settings file.

use std::path::Path;

use match_engine::engine::{AfterMatch, RatingPolicy};
use match_engine_server::settings::{Limits, Settings};
use match_engine_server::token::{Token, TokenSource};
use serde_json::{Value, json};

const EXAMPLE: &str = include_str!("../examples/settings.json");
const DOCUMENT: &str = include_str!("../docs/settings.md");

fn parse(value: &Value) -> Result<Settings, String> {
    Settings::parse(&value.to_string(), Path::new("folder")).map_err(|e| e.to_string())
}

fn small() -> Value {
    json!({
        "token": { "env": "TOKEN" },
        "data_folder": "data",
        "formats": [{ "name": "duel", "sides": 2, "players": 1 }],
        "places": [{ "server": "s", "arena": "a", "slot": "1" }],
    })
}

/// The settings with the value at a path such as `/formats/0/name` replaced.
fn with(path: &str, value: Value) -> Value {
    let mut settings = small();
    let (parent, field) = path.rsplit_once('/').unwrap();
    settings.pointer_mut(parent).unwrap()[field] = value;
    settings
}

#[test]
fn s2_the_example_file_is_valid_and_means_what_it_says() {
    let settings = Settings::parse(EXAMPLE, Path::new("folder")).unwrap();
    assert_eq!(settings.address.to_string(), "127.0.0.1:7411");
    assert_eq!(
        settings.token,
        TokenSource::Environment("MATCH_ENGINE_TOKEN".to_string())
    );
    assert_eq!(settings.data_folder, Path::new("folder/match-engine-data"));
    let names: Vec<&str> = settings.formats.iter().map(|f| f.name()).collect();
    assert_eq!(names, ["duel", "4v4", "hockey"]);
    let hockey = &settings.formats[2].settings;
    assert_eq!(hockey.rating(), RatingPolicy::FixedStep { step: 16 });
    assert_eq!(hockey.after_match(), AfterMatch::Requeue);
    assert_eq!(hockey.format().smallest_match(), 8);
    assert_eq!(settings.places.len(), 2);
    assert_eq!(settings.limits, Limits::default());
}

#[test]
fn s2_a_small_file_is_enough_and_has_safe_defaults() {
    let settings = parse(&small()).unwrap();
    assert!(settings.address.ip().is_loopback());
    assert_eq!(settings.formats[0].rating_list, "duel");
    assert_eq!(settings.formats[0].starting_rating, 1500);
    assert!(!settings.formats[0].is_rated());
    // A byte order mark, as some editors write it, does no harm.
    let text = format!("\u{feff}{}", small());
    assert!(Settings::parse(&text, Path::new("")).is_ok());
}

#[test]
fn s2_wrong_settings_are_refused_with_their_name() {
    let duel = json!({ "name": "duel", "sides": 2, "players": 1 });
    let place = json!({ "server": "s", "arena": "a", "slot": "1" });
    let cases = [
        ("/adress", json!("127.0.0.1:1"), "adress: is not a known"),
        (
            "/address",
            json!("localhost:7411"),
            "address: must be an IP",
        ),
        ("/address", json!(7411), "address: must be a string"),
        ("/token", json!({}), "token: needs either"),
        (
            "/token",
            json!({ "env": "A", "file": "b" }),
            "token: needs either",
        ),
        ("/token/env", json!("A=B"), "token.env: is not a name"),
        ("/data_folder", json!(null), "data_folder: must be a string"),
        ("/formats", json!([]), "formats: must have 1 to 16"),
        (
            "/formats",
            json!(vec![duel.clone(); 17]),
            "formats: must have 1 to 16",
        ),
        (
            "/formats",
            json!([duel, duel]),
            "formats[1].name: is used by two",
        ),
        (
            "/formats/0/name",
            json!(""),
            "formats[0].name: must be 1 to 64",
        ),
        ("/formats/0/sides", json!(1), "formats[0].sides: must be"),
        (
            "/formats/0/sides",
            json!([{ "min": 1 }]),
            "formats[0].sides[0].max: is missing",
        ),
        (
            "/formats/0/players",
            json!(33),
            "formats[0].players: must be",
        ),
        (
            "/formats/0/players",
            json!({ "min": 3, "max": 2 }),
            "formats[0]: side 0",
        ),
        (
            "/formats/0/ready_ms",
            json!(0),
            "formats[0].ready_ms: must be",
        ),
        (
            "/formats/0/rating",
            json!("glicko"),
            "formats[0].rating: must be",
        ),
        (
            "/formats/0/rating",
            json!({ "step": 1 }),
            "formats[0].rating.fixed_step: is missing",
        ),
        (
            "/formats/0/after_match",
            json!("stay"),
            "formats[0].after_match: must be",
        ),
        (
            "/formats/0/starting_rating",
            json!(1.5),
            "formats[0].starting_rating: must be",
        ),
        (
            "/formats/0/balance_limit",
            json!({ "start": 5, "ceiling": 4 }),
            "formats[0].balance_limit: limit ceiling",
        ),
        (
            "/formats/0/color",
            json!("red"),
            "formats[0].color: is not a known",
        ),
        ("/places", json!([]), "places: must have"),
        (
            "/places",
            json!([place, place]),
            "places[1]: is the same place",
        ),
        (
            "/places/0/slot",
            json!(1),
            "places[0].slot: must be a string",
        ),
        (
            "/penalties",
            json!({ "ladder": [{ "from_points": 0, "wait_ms": 1 }] }),
            "penalties.ladder: penalty step 0",
        ),
        (
            "/penalties",
            json!({ "recovery": { "points": 1, "every_ms": 0 } }),
            "penalties.recovery.every_ms: must be",
        ),
        (
            "/look_ahead",
            json!({ "hold": {} }),
            "look_ahead.hold: is not offered",
        ),
        (
            "/look_ahead",
            json!({ "keep": { "max_missing": 1 } }),
            "look_ahead.keep.max_keep_ms: is missing",
        ),
        ("/search_limit", json!(0), "search_limit: must be"),
        (
            "/limits",
            json!({ "max_line_bytes": 10 }),
            "limits.max_line_bytes: must be",
        ),
        (
            "/limits",
            json!({ "max_players": 10 }),
            "limits.max_players: is not a known",
        ),
    ];
    for (path, value, expected) in cases {
        let error = parse(&with(path, value.clone())).expect_err(path);
        assert!(error.starts_with(expected), "{path} = {value}: {error}");
    }
    for field in ["token", "data_folder", "formats", "places"] {
        let mut settings = small();
        settings.as_object_mut().unwrap().remove(field);
        assert_eq!(
            parse(&settings).unwrap_err(),
            format!("{field}: is missing")
        );
    }
    // The last of two would win, and nobody would notice.
    let text = small().to_string().replacen('{', "{\"places\":[],", 1);
    let error = Settings::parse(&text, Path::new("")).unwrap_err();
    assert_eq!(error.to_string(), "places: appears twice in one object");
    let error = Settings::parse("{\n  oops", Path::new("")).unwrap_err();
    assert!(error.to_string().contains("line 2"), "{error}");
}

#[test]
fn p5_formats_with_one_rating_list_must_start_alike() {
    let settings = with(
        "/formats",
        json!([
            { "name": "a", "sides": 2, "players": 1, "rating_list": "all" },
            { "name": "b", "sides": 2, "players": 2, "rating_list": "all", "starting_rating": 1000 },
        ]),
    );
    let error = parse(&settings).unwrap_err();
    assert!(
        error.starts_with("formats[1].starting_rating: differs"),
        "{error}"
    );
}

#[test]
fn c4_other_computers_need_an_explicit_setting() {
    for address in ["0.0.0.0:7411", "192.168.1.5:7411", "[::]:7411"] {
        let mut settings = with("/address", json!(address));
        let error = parse(&settings).unwrap_err();
        assert!(error.contains("not encrypted"), "{error}");
        settings["allow_remote"] = json!(false);
        assert!(parse(&settings).is_err());
        settings["allow_remote"] = json!(true);
        assert_eq!(parse(&settings).unwrap().address.to_string(), address);
    }
    assert!(parse(&with("/address", json!("[::1]:7411"))).is_ok());
    for document in [DOCUMENT, include_str!("../README.md")] {
        assert!(document.contains("not encrypted"));
        assert!(document.contains("tunnel"));
    }
}

#[test]
fn c3_a_token_in_the_settings_is_refused_and_not_repeated() {
    let error = parse(&with("/token", json!("my-very-secret-token"))).unwrap_err();
    assert!(
        error.starts_with("token: must not be in this file"),
        "{error}"
    );
    assert!(!error.contains("my-very-secret-token"));
}

#[test]
fn c3_a_token_file_is_read_without_its_line_end() {
    let path = std::env::temp_dir().join(format!("mes-token-{}", std::process::id()));
    std::fs::write(&path, "\u{feff}0123456789abcdef\r\n").unwrap();
    let source = TokenSource::File(path.clone());
    assert!(Token::load(&source).unwrap().matches("0123456789abcdef"));
    std::fs::write(&path, "short-secret").unwrap();
    let error = Token::load(&source).unwrap_err();
    assert!(!error.contains("short-secret"), "{error}");
    std::fs::remove_file(&path).unwrap();
    assert!(
        Token::load(&source)
            .unwrap_err()
            .contains("there is no token")
    );
}

/// Every setting is in the document, with the default that is really used.
#[test]
fn s2_the_document_has_every_limit_with_its_default() {
    let usual = Limits::default();
    let limits: [(&str, u64); 11] = [
        ("max_line_bytes", usual.max_line_bytes as u64),
        ("max_connections", usual.max_connections as u64),
        ("hello_ms", usual.hello_ms),
        ("idle_ms", usual.idle_ms),
        ("max_outbox_bytes", usual.max_outbox_bytes as u64),
        ("write_ms", usual.write_ms),
        ("max_waiting_requests", usual.max_waiting_requests as u64),
        ("keep_events", usual.keep_events as u64),
        ("remember_results", usual.remember_results as u64),
        ("compact_after", usual.compact_after),
        ("recheck_ms", usual.recheck_ms),
    ];
    for (name, default) in limits {
        assert!(
            DOCUMENT.contains(&format!("| `{name}` | {default} |")),
            "{name} {default}"
        );
    }
}

#[test]
fn p7_the_example_with_an_mmr_and_every_mode_are_read() {
    let example = include_str!("../examples/settings-mmr.json");
    let settings = Settings::parse(example, Path::new("folder")).unwrap();
    let placed = |name: &str| {
        settings
            .format(name)
            .unwrap()
            .mmr
            .map(|m| m.placement_matches)
    };
    assert_eq!(placed("eg-baseduel-4v4"), Some(10));
    assert_eq!(placed("my-3v3"), Some(10));
    assert_eq!(placed("plain"), None);
    assert!(settings.formats.iter().all(|f| f.is_rated()));
    for mode in match_engine::subspace::modes() {
        let mut one: serde_json::Value = serde_json::from_str(example).unwrap();
        one["formats"] = serde_json::json!([{ "mode": mode.key }]);
        let settings = Settings::parse(&one.to_string(), Path::new("folder")).unwrap();
        assert_eq!(settings.formats[0].name(), mode.key);
        assert_eq!(
            settings.formats[0].settings.format(),
            &mode.format().unwrap()
        );
    }
}

#[test]
fn p7_a_wrong_mmr_is_refused_with_its_name() {
    let example = include_str!("../examples/settings-mmr.json");
    for (format, name) in [
        (r#"{"mode":"eg-baseduel-3v7"}"#, "formats[0].mode"),
        (r#"{"mode":"svs-1v1","players":2}"#, "formats[0].players"),
        (
            r#"{"mode":"svs-1v1","rating":{"mmr":"trueskill"}}"#,
            "formats[0].rating.mmr",
        ),
        (
            r#"{"mode":"svs-1v1","rating":{"mmr":"elo","margin":-1}}"#,
            "formats[0].rating.margin",
        ),
        (
            r#"{"mode":"svs-1v1","rating":{"mmr":"elo","teammates":3}}"#,
            "formats[0].rating.teammates",
        ),
        (
            r#"{"mode":"svs-1v1","rating":{"mmr":"elo","teammates":{"weight":99}}}"#,
            "formats[0].rating.teammates.weight",
        ),
        (
            r#"{"mode":"svs-1v1","rating":{"mmr":"elo","sigma":3}}"#,
            "formats[0].rating.sigma",
        ),
        (
            r#"{"mode":"svs-1v1","starting_rating":2000000}"#,
            "formats[0].rating",
        ),
        (
            r#"{"mode":"svs-1v1","rating_list":"x"},{"name":"y","sides":2,"players":1,"rating":"elo","rating_list":"x"}"#,
            "formats[1].rating",
        ),
    ] {
        let mut one: serde_json::Value = serde_json::from_str(example).unwrap();
        one["formats"] = serde_json::from_str(&format!("[{format}]")).unwrap();
        let problem = Settings::parse(&one.to_string(), Path::new("folder")).unwrap_err();
        assert_eq!(problem.name, name, "{problem}");
    }
}
