//! The settings file: one JSON object, read strictly.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use match_engine::conduct::{ConductPolicy, PenaltyStep, Recovery, Weights};
use match_engine::engine::{AfterMatch, FormatSettings, Place, RatingPolicy};
use match_engine::format::{Format, RelaxingLimit, SideSize};
use match_engine::formation::{KeepPolicy, LookAhead, MAX_FORMATS, SearchLimit};
use match_engine::skill::{Elo, Glicko, Mmr, OpenSkill, System, Teammates};
use match_engine::subspace;
use serde_json::Value;

use crate::fields::{Fields, Problem, decimal, flag, id, list, number, rating, read_json};
use crate::token::TokenSource;

/// Most places in the settings.
pub const MAX_PLACES: usize = 1024;

/// One format, with what the server adds to it.
#[derive(Debug, Clone)]
pub struct FormatEntry {
    pub settings: FormatSettings,
    /// The list in which ratings of this format are kept.
    pub rating_list: String,
    pub starting_rating: i32,
    /// Rules of an MMR. The engine then takes the format as unrated.
    pub mmr: Option<MmrEntry>,
}

/// An MMR, and what the board needs.
#[derive(Debug, Clone, Copy)]
pub struct MmrEntry {
    pub rules: Mmr,
    /// Matches before a player is on the board.
    pub placement_matches: u32,
}

impl FormatEntry {
    pub fn name(&self) -> &str {
        self.settings.format().name()
    }

    pub fn is_rated(&self) -> bool {
        self.mmr.is_some() || self.settings.rating() != RatingPolicy::Unrated
    }
}

/// The limits of the server itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_line_bytes: usize,
    pub max_connections: usize,
    pub hello_ms: u64,
    pub idle_ms: u64,
    pub max_outbox_bytes: usize,
    pub write_ms: u64,
    pub max_waiting_requests: usize,
    pub keep_events: usize,
    pub remember_results: usize,
    pub compact_after: u64,
    pub recheck_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_line_bytes: 16_384,
            max_connections: 64,
            hello_ms: 5_000,
            idle_ms: 300_000,
            max_outbox_bytes: 1_048_576,
            write_ms: 10_000,
            max_waiting_requests: 256,
            keep_events: 10_000,
            remember_results: 10_000,
            compact_after: 1_000,
            recheck_ms: 1_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub address: SocketAddr,
    pub token: TokenSource,
    pub data_folder: PathBuf,
    pub formats: Vec<FormatEntry>,
    pub places: Vec<Place>,
    pub penalties: ConductPolicy,
    pub look_ahead: LookAhead,
    pub search_limit: SearchLimit,
    pub limits: Limits,
}

impl Settings {
    /// Read a settings file. Relative paths in it start at its own folder.
    pub fn load(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("cannot read {shown}: {e}"))?;
        let folder = path.parent().unwrap_or(Path::new(""));
        Self::parse(&text, folder).map_err(|e| format!("{shown}: {e}"))
    }

    pub fn parse(text: &str, folder: &Path) -> Result<Self, Problem> {
        // Some editors put a byte order mark at the start.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let value = read_json(text).map_err(|error| {
            error.unwrap_or_else(|e| Problem::new("", format!("not valid JSON: {e}")))
        })?;
        let mut all = Fields::new(value, "")?;

        let address = address(&mut all)?;
        let token = token_source(all.required("token")?, folder)?;
        let data_folder = folder.join(all.text("data_folder")?);
        let formats = formats(all.required("formats")?)?;
        let places = places(all.required("places")?)?;
        let penalties = match all.optional("penalties") {
            None => ConductPolicy::default(),
            Some(value) => penalties(value)?,
        };
        let look_ahead = match all.optional("look_ahead") {
            None => LookAhead::OFF,
            Some(value) => look_ahead(value)?,
        };
        let search_limit = match all.optional("search_limit") {
            None => SearchLimit::default(),
            Some(value) => {
                let steps = number(&value, "search_limit", 1, SearchLimit::MAX)?;
                SearchLimit::new(steps).map_err(|e| Problem::new("search_limit", e))?
            }
        };
        let limits = match all.optional("limits") {
            None => Limits::default(),
            Some(value) => limits(value)?,
        };
        all.end()?;
        Ok(Self {
            address,
            token,
            data_folder,
            formats,
            places,
            penalties,
            look_ahead,
            search_limit,
            limits,
        })
    }

    pub fn format(&self, name: &str) -> Option<&FormatEntry> {
        self.formats.iter().find(|f| f.name() == name)
    }
}

fn address(all: &mut Fields) -> Result<SocketAddr, Problem> {
    let address: SocketAddr = match all.optional("address") {
        None => SocketAddr::from(([127, 0, 0, 1], 7411)),
        Some(value) => crate::fields::text(value, "address")?
            .parse()
            .map_err(|_| {
                Problem::new(
                    "address",
                    "must be an IP address and a port, such as 127.0.0.1:7411",
                )
            })?,
    };
    let allow_remote = match all.optional("allow_remote") {
        None => false,
        Some(value) => flag(&value, "allow_remote")?,
    };
    if !address.ip().is_loopback() && !allow_remote {
        return Err(Problem::new(
            "address",
            "can be reached from other computers, and the connection is not encrypted; \
             set allow_remote to true if you want that",
        ));
    }
    Ok(address)
}

fn token_source(value: Value, folder: &Path) -> Result<TokenSource, Problem> {
    if value.is_string() {
        return Err(Problem::new(
            "token",
            "must not be in this file; write {\"env\": NAME} or {\"file\": PATH}",
        ));
    }
    let mut fields = Fields::new(value, "token")?;
    let source = match (fields.optional("env"), fields.optional("file")) {
        (Some(name), None) => {
            let name = crate::fields::text(name, "token.env")?;
            // Reading a variable with such a name would panic.
            if name.is_empty() || name.contains(['=', '\0']) {
                return Err(Problem::new(
                    "token.env",
                    "is not a name for an environment variable",
                ));
            }
            TokenSource::Environment(name)
        }
        (None, Some(path)) => {
            TokenSource::File(folder.join(crate::fields::text(path, "token.file")?))
        }
        _ => return Err(Problem::new("token", "needs either env or file")),
    };
    fields.end()?;
    Ok(source)
}

fn formats(value: Value) -> Result<Vec<FormatEntry>, Problem> {
    let items = list(value, "formats")?;
    if items.is_empty() || items.len() > MAX_FORMATS {
        return Err(Problem::new(
            "formats",
            format!("must have 1 to {MAX_FORMATS} entries"),
        ));
    }
    let mut formats: Vec<FormatEntry> = Vec::new();
    for (at, item) in items.into_iter().enumerate() {
        let path = format!("formats[{at}]");
        let entry = format_entry(item, &path)?;
        if formats.iter().any(|f| f.name() == entry.name()) {
            return Err(Problem::new(
                format!("{path}.name"),
                "is used by two formats",
            ));
        }
        // One player has one rating in a list, so the start must be one too.
        if formats.iter().any(|f| {
            f.rating_list == entry.rating_list && f.starting_rating != entry.starting_rating
        }) {
            return Err(Problem::new(
                format!("{path}.starting_rating"),
                "differs from another format with the same rating_list",
            ));
        }
        // A list holds either plain ratings or skills with their uncertainty.
        if formats
            .iter()
            .any(|f| f.rating_list == entry.rating_list && f.mmr.is_some() != entry.mmr.is_some())
        {
            return Err(Problem::new(
                format!("{path}.rating"),
                "is an MMR in one format and not in another with the same rating_list",
            ));
        }
        formats.push(entry);
    }
    Ok(formats)
}

fn format_entry(value: Value, path: &str) -> Result<FormatEntry, Problem> {
    let mut fields = Fields::new(value, path)?;
    let mode = match fields.optional("mode") {
        None => None,
        Some(value) => {
            let key = crate::fields::text(value, &fields.name("mode"))?;
            let known = || Problem::new(fields.name("mode"), "is not a mode of Match Engine");
            Some(subspace::mode(&key).ok_or_else(known)?)
        }
    };
    let name = match (fields.optional("name"), &mode) {
        (None, Some(mode)) => mode.key.clone(),
        (Some(name), _) => id(name, &fields.name("name"))?,
        (None, None) => return Err(Problem::new(fields.name("name"), "is missing")),
    };
    let sides = match &mode {
        Some(mode) => vec![SideSize::between(mode.least, mode.most); mode.sides],
        None => sides(&mut fields)?,
    };
    let difference = fields.number_or("max_size_difference", 0, 0, 32)? as usize;
    let mut format = Format::new(&name, &sides, difference).map_err(|e| Problem::new(path, e))?;
    if let Some(value) = fields.optional("balance_limit") {
        format = format.with_balance_limit(relaxing(value, &fields.name("balance_limit"))?);
    }
    if let Some(value) = fields.optional("spread_limit") {
        format = format.with_spread_limit(relaxing(value, &fields.name("spread_limit"))?);
    }
    match fields.optional("patience_ms") {
        None => {}
        Some(Value::Null) => format = format.without_patience(),
        Some(value) => {
            let ms = number(&value, &fields.name("patience_ms"), 0, u64::MAX)?;
            format = format.with_patience_ms(ms);
        }
    }
    let rating_field = fields.name("rating");
    let (policy, mut mmr) = match fields.optional("rating") {
        None => (
            RatingPolicy::Unrated,
            mode.map(|mode| {
                let rules = mode.ladder_rules();
                MmrEntry {
                    rules: rules.mmr,
                    placement_matches: rules.placement_matches,
                }
            }),
        ),
        Some(value) if value.get("mmr").is_some() => (
            RatingPolicy::Unrated,
            Some(mmr_entry(value, &rating_field)?),
        ),
        Some(value) => (rating_policy(value, &rating_field)?, None),
    };
    let after_match = match fields.optional("after_match") {
        None => AfterMatch::Leave,
        Some(value) => match value.as_str() {
            Some("leave") => AfterMatch::Leave,
            Some("requeue") => AfterMatch::Requeue,
            _ => {
                return Err(Problem::new(
                    fields.name("after_match"),
                    "must be \"leave\" or \"requeue\"",
                ));
            }
        },
    };
    let settings = FormatSettings::new(format)
        .with_ready_ms(fields.number_or("ready_ms", 15_000, 1, u64::MAX)?)
        .with_start_ms(fields.number_or("start_ms", 60_000, 1, u64::MAX)?)
        .with_rating(policy)
        .with_after_match(after_match);
    let rating_list = match fields.optional("rating_list") {
        None => name,
        Some(value) => id(value, &fields.name("rating_list"))?,
    };
    let starting_rating = match fields.optional("starting_rating") {
        None => 1500,
        Some(value) => rating(&value, &fields.name("starting_rating"))?,
    };
    fields.end()?;
    if let Some(mmr) = &mut mmr {
        let start = f64::from(starting_rating);
        match &mut mmr.rules.system {
            System::Elo(s) => s.start_rating = start,
            System::Glicko(s) => s.start_rating = start,
            System::OpenSkill(s) => s.start_rating = start,
            System::Custom { newcomer, .. } => newcomer.rating = start,
        }
        let newcomer = [mmr.rules.newcomer()];
        if mmr.rules.win_chance(&newcomer, &newcomer).is_err() {
            return Err(Problem::new(
                rating_field,
                "has numbers that are out of range",
            ));
        }
    }
    Ok(FormatEntry {
        settings,
        rating_list,
        starting_rating,
        mmr,
    })
}

/// Either a number of alike sides with `players`, or a list of sizes.
fn sides(fields: &mut Fields) -> Result<Vec<SideSize>, Problem> {
    let name = fields.name("sides");
    let value = fields.required("sides")?;
    if let Value::Array(items) = value {
        return items
            .into_iter()
            .enumerate()
            .map(|(at, item)| side_size(item, &format!("{name}[{at}]")))
            .collect();
    }
    let count = number(&value, &name, 2, 16)? as usize;
    let size = side_size(fields.required("players")?, &fields.name("players"))?;
    Ok(vec![size; count])
}

/// A number of players, or `{"min": 4, "max": 6}`.
fn side_size(value: Value, name: &str) -> Result<SideSize, Problem> {
    if !value.is_object() {
        return Ok(SideSize::exactly(number(&value, name, 1, 32)? as usize));
    }
    let mut fields = Fields::new(value, name)?;
    let min = fields.number("min", 1, 32)? as usize;
    let max = fields.number("max", 1, 32)? as usize;
    fields.end()?;
    Ok(SideSize::between(min, max))
}

fn relaxing(value: Value, name: &str) -> Result<RelaxingLimit, Problem> {
    let mut fields = Fields::new(value, name)?;
    let start = small(&mut fields, "start", None)?;
    let points_per_sec = small(&mut fields, "points_per_sec", Some(0))?;
    let ceiling = small(&mut fields, "ceiling", Some(start))?;
    fields.end()?;
    RelaxingLimit::new(start, points_per_sec, ceiling).map_err(|e| Problem::new(name, e))
}

/// A number of points.
fn small(fields: &mut Fields, field: &str, default: Option<u32>) -> Result<u32, Problem> {
    let max = u64::from(u32::MAX);
    let value = match default {
        None => fields.number(field, 0, max)?,
        Some(default) => fields.number_or(field, u64::from(default), 0, max)?,
    };
    Ok(value as u32)
}

fn rating_policy(value: Value, name: &str) -> Result<RatingPolicy, Problem> {
    match value.as_str() {
        Some("unrated") => return Ok(RatingPolicy::Unrated),
        Some("elo") => return Ok(RatingPolicy::Elo),
        _ if value.is_object() => {}
        _ => {
            return Err(Problem::new(
                name,
                "must be \"unrated\", \"elo\", {\"fixed_step\": POINTS} or {\"mmr\": SYSTEM}",
            ));
        }
    }
    let mut fields = Fields::new(value, name)?;
    let step = small(&mut fields, "fixed_step", None)?;
    fields.end()?;
    Ok(RatingPolicy::FixedStep { step })
}

/// `{"mmr": "openskill"}`, with more fields if somebody wants them.
fn mmr_entry(value: Value, name: &str) -> Result<MmrEntry, Problem> {
    let mut fields = Fields::new(value, name)?;
    let system = match fields.text("mmr")?.as_str() {
        "elo" => System::Elo(Elo::default()),
        "glicko" => System::Glicko(Glicko::default()),
        "openskill" => System::OpenSkill(OpenSkill::default()),
        _ => {
            return Err(Problem::new(
                fields.name("mmr"),
                "must be \"elo\", \"glicko\" or \"openskill\"",
            ));
        }
    };
    let mut rules = Mmr::new(system);
    if let Some(value) = fields.optional("margin") {
        rules = rules.with_margin(decimal(&value, &fields.name("margin"), 0.0, 10.0)?);
    }
    if let Some(value) = fields.optional("teammates") {
        let mut teammates = Teammates::default();
        if value.is_object() {
            let mut own = Fields::new(value, &fields.name("teammates"))?;
            if let Some(value) = own.optional("weight") {
                teammates.weight = decimal(&value, &own.name("weight"), 0.0, 10.0)?;
            }
            if let Some(value) = own.optional("points_for_double") {
                let name = own.name("points_for_double");
                teammates.points_for_double = decimal(&value, &name, 1.0, 10_000.0)?;
            }
            own.end()?;
            rules = rules.with_teammates(teammates);
        } else if flag(&value, &fields.name("teammates"))? {
            rules = rules.with_teammates(teammates);
        }
    }
    let placement_matches = fields.number_or("placement_matches", 10, 0, 10_000)? as u32;
    fields.end()?;
    Ok(MmrEntry {
        rules,
        placement_matches,
    })
}

fn places(value: Value) -> Result<Vec<Place>, Problem> {
    let items = list(value, "places")?;
    if items.is_empty() || items.len() > MAX_PLACES {
        return Err(Problem::new(
            "places",
            format!("must have 1 to {MAX_PLACES} entries"),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut places = Vec::new();
    for (at, item) in items.into_iter().enumerate() {
        let path = format!("places[{at}]");
        let mut fields = Fields::new(item, &path)?;
        let mut part = |field: &str| id(fields.required(field)?, &fields.name(field));
        let place = Place::new(&part("server")?, &part("arena")?, &part("slot")?);
        fields.end()?;
        if !seen.insert(place.clone()) {
            return Err(Problem::new(path, "is the same place as another entry"));
        }
        places.push(place);
    }
    Ok(places)
}

fn penalties(value: Value) -> Result<ConductPolicy, Problem> {
    let mut fields = Fields::new(value, "penalties")?;
    let weights = Weights {
        declined: small(&mut fields, "declined", Some(0))?,
        no_answer: small(&mut fields, "no_answer", Some(0))?,
        left_early: small(&mut fields, "left_early", Some(0))?,
    };
    let mut ladder = Vec::new();
    if let Some(value) = fields.optional("ladder") {
        for (at, item) in list(value, "penalties.ladder")?.into_iter().enumerate() {
            let mut step = Fields::new(item, &format!("penalties.ladder[{at}]"))?;
            ladder.push(PenaltyStep {
                from_points: small(&mut step, "from_points", None)?,
                wait_ms: step.number("wait_ms", 0, u64::MAX)?,
            });
            step.end()?;
        }
    }
    let mut policy = ConductPolicy::new(weights, &ladder)
        .map_err(|e| Problem::new("penalties.ladder", e))?
        .with_clean_match_credit(small(&mut fields, "clean_match_credit", Some(0))?);
    if let Some(value) = fields.optional("recovery") {
        let mut recovery = Fields::new(value, "penalties.recovery")?;
        let points = small(&mut recovery, "points", None)?;
        let every_ms = recovery.number("every_ms", 1, u64::MAX)?;
        recovery.end()?;
        policy = policy.with_recovery(
            Recovery::new(points, every_ms).map_err(|e| Problem::new("penalties.recovery", e))?,
        );
    }
    fields.end()?;
    Ok(policy)
}

fn look_ahead(value: Value) -> Result<LookAhead, Problem> {
    let mut fields = Fields::new(value, "look_ahead")?;
    if fields.optional("hold").is_some() {
        return Err(Problem::new(
            "look_ahead.hold",
            "is not offered: it needs to know who is expected, and clients cannot tell the \
             server that in this version",
        ));
    }
    let keep = match fields.optional("keep") {
        None => None,
        Some(value) => {
            let mut keep = Fields::new(value, "look_ahead.keep")?;
            let policy = KeepPolicy {
                max_missing: keep.number("max_missing", 1, 64)? as usize,
                max_keep_ms: keep.number("max_keep_ms", 1, u64::MAX)?,
            };
            keep.end()?;
            Some(policy)
        }
    };
    fields.end()?;
    Ok(LookAhead { hold: None, keep })
}

fn limits(value: Value) -> Result<Limits, Problem> {
    let mut fields = Fields::new(value, "limits")?;
    let usual = Limits::default();
    let mut size = |field: &str, default: usize, min: u64, max: u64| {
        fields
            .number_or(field, default as u64, min, max)
            .map(|n| n as usize)
    };
    let mut limits = Limits {
        max_line_bytes: size("max_line_bytes", usual.max_line_bytes, 1_024, 1_048_576)?,
        max_connections: size("max_connections", usual.max_connections, 1, 1_000)?,
        max_outbox_bytes: size(
            "max_outbox_bytes",
            usual.max_outbox_bytes,
            65_536,
            268_435_456,
        )?,
        max_waiting_requests: size(
            "max_waiting_requests",
            usual.max_waiting_requests,
            1,
            10_000,
        )?,
        keep_events: size("keep_events", usual.keep_events, 1, 1_000_000)?,
        remember_results: size("remember_results", usual.remember_results, 1, 1_000_000)?,
        ..usual
    };
    limits.hello_ms = fields.number_or("hello_ms", usual.hello_ms, 100, 60_000)?;
    limits.idle_ms = fields.number_or("idle_ms", usual.idle_ms, 100, 86_400_000)?;
    limits.write_ms = fields.number_or("write_ms", usual.write_ms, 100, 600_000)?;
    limits.compact_after = fields.number_or("compact_after", usual.compact_after, 1, 1_000_000)?;
    limits.recheck_ms = fields.number_or("recheck_ms", usual.recheck_ms, 100, 60_000)?;
    fields.end()?;
    Ok(limits)
}
