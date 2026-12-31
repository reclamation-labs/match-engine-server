//! What survives a restart: ratings, and which results have been counted.
//!
//! # Files
//!
//! Every record has a number, counted from 1 over the life of the folder.
//!
//! - `journal-N.jsonl` has the records after number N, one in each line.
//! - `snapshot-N.json` has the sum of all records up to number N.
//!
//! A line is a CRC-32 of the text in eight hexadecimal digits, a space, the
//! text in JSON and a line feed. A record is saved once its line is flushed.
//!
//! The first line of every file carries the random id of the folder, so that a
//! file from another folder is noticed.
//!
//! # Compacting
//!
//! First a new journal is begun, then the snapshot is written under another
//! name, flushed and renamed. Only then are old files removed, and never the
//! generation just before. At every moment the files on the disk lead to the
//! same state. An old file that cannot be removed does no harm and is tried
//! again later.
//!
//! # Reading
//!
//! The newest snapshot and all journals from it on must fit together without a
//! gap. The only fault that is accepted is an unfinished line at the very end,
//! which is what a crash while saving leaves. Its bytes are moved to a file of
//! their own, because an interrupted copy looks the same.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::Arc;

use match_engine::engine::MatchRef;
use match_engine::ratings::Ranking;
use match_engine::skill::Skill;
use serde_json::{Value, json};

use crate::disk::Disk;

const JOURNAL_VERSION: u64 = 1;
const SNAPSHOT_VERSION: u64 = 1;
/// A snapshot with skills. Version 0.1 of the server would read it and lose
/// them, so it must not know this number.
const SNAPSHOT_WITH_SKILLS: u64 = 2;

/// Why the store cannot be opened or go on.
#[derive(Debug)]
pub enum StoreError {
    /// The computer refused a file operation.
    Io { doing: String, error: io::Error },
    /// The files do not fit together. Nothing has been changed.
    Damaged { file: String, reason: String },
    /// An earlier call failed, so memory and disk may differ.
    Stopped,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { doing, error } => write!(f, "cannot {doing}: {error}"),
            Self::Damaged { file, reason } => write!(
                f,
                "{file} in the data folder is damaged: {reason}. Nothing was changed. \
                 See \"When the data folder is damaged\" in the README"
            ),
            Self::Stopped => write!(f, "the data folder is not used after an error"),
        }
    }
}

impl std::error::Error for StoreError {}

/// The rating of one player before and after a match.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub player: String,
    pub before: i32,
    pub after: i32,
    /// With an MMR, the whole skill before and after.
    pub skill: Option<(Skill, Skill)>,
}

/// What is stored of a player in a list with an MMR.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Held {
    pub skill: Skill,
    /// The last match, in seconds of Unix time.
    pub at_s: u64,
}

/// One settled match.
#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    pub reference: MatchRef,
    pub format: String,
    pub ranking: Ranking,
    /// The rating list that changes. `None` for unrated formats.
    pub list: Option<String>,
    /// For each side, its players.
    pub ratings: Vec<Vec<Change>>,
    /// When it was counted, in seconds of Unix time.
    pub at_s: u64,
}

/// What is known about a match of which the engine knows nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Remembered {
    Counted(Arc<Settled>),
    /// The folder has no result of it.
    NotCounted,
    /// It is so old that it may have been counted and forgotten.
    TooOld,
}

/// What was found when the store was opened.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// The folder had no records.
    pub is_new: bool,
    pub ignored: Option<Ignored>,
    pub players: usize,
    pub results: usize,
}

/// An unfinished last line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignored {
    pub file: String,
    pub bytes: usize,
    /// The file that has these bytes now.
    pub kept_in: String,
}

/// The sum of all records.
#[derive(Debug, Clone, PartialEq, Default)]
struct State {
    /// Number of the last record.
    last: u64,
    /// Number of runs so far.
    runs: u64,
    ratings: BTreeMap<String, BTreeMap<String, i32>>,
    /// The same for lists with an MMR.
    skills: BTreeMap<String, BTreeMap<String, Held>>,
    results: BTreeMap<MatchRef, Arc<Settled>>,
    /// The same matches, oldest first.
    order: VecDeque<MatchRef>,
    /// The newest run of which a result has been forgotten.
    forgotten_run: u64,
}

pub struct Store {
    disk: Box<dyn Disk>,
    /// The id of this folder.
    folder: String,
    state: State,
    remember: usize,
    compact_after: u64,
    /// The N in the name of the journal in use.
    journal: u64,
    /// The N in the name of the newest snapshot, or 0.
    snapshot: u64,
    failed: bool,
}

fn journal_name(number: u64) -> String {
    format!("journal-{number:012}.jsonl")
}

fn snapshot_name(number: u64) -> String {
    format!("snapshot-{number:012}.json")
}

fn number_in(name: &str, start: &str, end: &str) -> Option<u64> {
    let digits = name.strip_prefix(start)?.strip_suffix(end)?;
    let number = digits.parse().ok()?;
    // Only names that this program would write.
    (format!("{number:012}") == digits).then_some(number)
}

fn journal_number(name: &str) -> Option<u64> {
    number_in(name, "journal-", ".jsonl")
}

fn snapshot_number(name: &str) -> Option<u64> {
    number_in(name, "snapshot-", ".json")
}

impl Store {
    /// Read the folder, and move an unfinished last line out of the way.
    pub fn open(
        mut disk: Box<dyn Disk>,
        remember: usize,
        compact_after: u64,
    ) -> Result<(Self, Report), StoreError> {
        let names = disk
            .names()
            .map_err(|error| failed("list the data folder", error))?;
        let mut snapshots: Vec<u64> = names.iter().filter_map(|n| snapshot_number(n)).collect();
        snapshots.sort_unstable();
        let snapshot = snapshots.pop();
        // The generation before the newest is kept.
        let keep = snapshots.pop().unwrap_or(0);
        let mut journals: Vec<u64> = names.iter().filter_map(|n| journal_number(n)).collect();
        journals.sort_unstable();

        let mut folder = None;
        let mut state = match snapshot {
            None => State::default(),
            Some(number) => {
                let name = snapshot_name(number);
                let bytes = read(&mut *disk, &name)?;
                State::from_snapshot(&bytes, number, &mut folder)
                    .map_err(|reason| damaged(&name, reason))?
            }
        };
        let snapshot = snapshot.unwrap_or(0);
        journals.retain(|&number| number >= snapshot);

        let mut report = Report {
            is_new: names
                .iter()
                .all(|n| snapshot_number(n).is_none() && journal_number(n).is_none()),
            ..Report::default()
        };
        if !report.is_new && journals.first() != Some(&snapshot) {
            return Err(damaged(&journal_name(snapshot), "the file is missing"));
        }
        let newest = journals.last().copied();
        for number in journals {
            let name = journal_name(number);
            if number != state.last {
                return Err(damaged(
                    &name,
                    format!(
                        "records {} to {number} are missing before it",
                        state.last + 1
                    ),
                ));
            }
            let bytes = read(&mut *disk, &name)?;
            let whole = state
                .add_journal(&bytes, number, &mut folder)
                .map_err(|reason| damaged(&name, reason))?;
            if whole == bytes.len() {
                continue;
            }
            if Some(number) != newest {
                return Err(damaged(&name, "it ends in an unfinished record"));
            }
            let kept_in = move_away(&mut *disk, &names, &name, &bytes[whole..])
                .and_then(|kept_in| disk.truncate(&name, whole as u64).map(|()| kept_in))
                .map_err(|error| failed(&format!("shorten {name}"), error))?;
            report.ignored = Some(Ignored {
                file: name,
                bytes: bytes.len() - whole,
                kept_in,
            });
        }

        let mut store = Self {
            disk,
            folder: folder.unwrap_or_else(|| format!("{:016x}", random())),
            state,
            remember,
            compact_after,
            journal: newest.unwrap_or(0),
            snapshot,
            failed: false,
        };
        store.state.forget(remember);
        store.finish_opening(&names, &report, keep)?;
        report.players = store
            .state
            .ratings
            .values()
            .map(BTreeMap::len)
            .sum::<usize>()
            + store
                .state
                .skills
                .values()
                .map(BTreeMap::len)
                .sum::<usize>();
        report.results = store.state.order.len();
        Ok((store, report))
    }

    /// Give the journal its first line if a crash left it without one, flush
    /// what was read, and remove what is not needed any more.
    ///
    /// A program that was killed may have left contents and names that can be
    /// read but are not on the disk yet. Everything that follows builds on
    /// them, so they must be there first.
    fn finish_opening(
        &mut self,
        names: &[String],
        report: &Report,
        keep: u64,
    ) -> Result<(), StoreError> {
        let name = journal_name(self.journal);
        let empty = !report.is_new && read(&mut *self.disk, &name)?.is_empty();
        if report.is_new || empty {
            self.begin_journal(self.journal)?;
        }
        self.act("flush the data folder", |disk| {
            disk.sync(&name)?;
            disk.sync_folder()
        })?;
        self.tidy(keep, names);
        Ok(())
    }

    /// Remove snapshots that were never finished, and what is older than the
    /// generation to keep. A backup program or a virus scanner may hold such a
    /// file, and that is no reason to stop: it is ignored when the folder is
    /// read, and the next time tries again.
    fn tidy(&mut self, keep: u64, names: &[String]) {
        for name in names {
            let unfinished = name.starts_with("snapshot-") && name.ends_with(".tmp");
            let number = journal_number(name).or(snapshot_number(name));
            if unfinished || number.is_some_and(|number| number < keep) {
                self.try_to_remove(name);
            }
        }
    }

    fn try_to_remove(&mut self, name: &str) {
        if let Err(error) = self.disk.remove(name) {
            crate::log(&format!(
                "{name} is not needed any more and could not be removed: {error}; trying again \
                 later"
            ));
        }
    }

    /// Record that a run begins, and return its new name.
    ///
    /// The number in the name counts the runs of this folder. The rest is
    /// random, for the case that the folder was deleted or an old copy of it
    /// was put back.
    pub fn begin_run(&mut self) -> Result<String, StoreError> {
        let number = self.state.runs + 1;
        let run = format!("r{number}-{:016x}", random());
        self.append(json!({ "run": run, "time": unix_seconds() }))?;
        self.state.runs = number;
        Ok(run)
    }

    /// Save one settled match. When this returns, it is on the disk.
    pub fn settle(&mut self, settled: Settled) -> Result<(), StoreError> {
        self.append(json!({ "result": settled.to_json(), "time": unix_seconds() }))?;
        self.state.add(Arc::new(settled));
        self.state.forget(self.remember);
        Ok(())
    }

    /// Begin a new journal and write a snapshot, if the journal is long enough.
    pub fn compact_if_due(&mut self) -> Result<bool, StoreError> {
        let due = self.state.last - self.journal >= self.compact_after;
        if due {
            self.compact()?;
        }
        Ok(due)
    }

    fn compact(&mut self) -> Result<(), StoreError> {
        let number = self.state.last;
        self.begin_journal(number)?;

        let name = snapshot_name(number);
        let unfinished = format!("snapshot-{number:012}.tmp");
        let line = line(&self.state.to_snapshot(&self.folder));
        self.act(&format!("write {name}"), |disk| {
            disk.append(&unfinished, line.as_bytes())?;
            disk.sync(&unfinished)?;
            disk.rename(&unfinished, &name)?;
            disk.sync_folder()
        })?;

        // The generation before stays until the next time.
        let keep = std::mem::replace(&mut self.snapshot, number);
        match self.disk.names() {
            Ok(names) => self.tidy(keep, &names),
            Err(error) => crate::log(&format!("old files were not removed: {error}")),
        }
        Ok(())
    }

    fn begin_journal(&mut self, number: u64) -> Result<(), StoreError> {
        let name = journal_name(number);
        let first = line(&json!({
            "journal": JOURNAL_VERSION, "after": number, "folder": self.folder
        }));
        self.act(&format!("begin {name}"), |disk| {
            disk.append(&name, first.as_bytes())?;
            disk.sync(&name)?;
            disk.sync_folder()
        })?;
        self.journal = number;
        Ok(())
    }

    fn append(&mut self, mut record: Value) -> Result<(), StoreError> {
        let number = self.state.last + 1;
        record["number"] = json!(number);
        let line = line(&record);
        let name = journal_name(self.journal);
        self.act(&format!("save to {name}"), |disk| {
            disk.append(&name, line.as_bytes())?;
            disk.sync(&name)
        })?;
        self.state.last = number;
        Ok(())
    }

    /// Do something with the disk. After a failure nobody knows what is on it,
    /// so nothing more is done.
    fn act<T>(
        &mut self,
        doing: &str,
        action: impl FnOnce(&mut dyn Disk) -> io::Result<T>,
    ) -> Result<T, StoreError> {
        if self.failed {
            return Err(StoreError::Stopped);
        }
        action(&mut *self.disk).map_err(|error| {
            self.failed = true;
            failed(doing, error)
        })
    }

    /// The stored rating of a player.
    pub fn rating(&self, list: &str, player: &str) -> Option<i32> {
        self.state.ratings.get(list)?.get(player).copied()
    }

    /// The highest ratings of a list, equal ones by player id.
    pub fn top(&self, list: &str, count: usize) -> Vec<(&str, i32)> {
        let Some(ratings) = self.state.ratings.get(list) else {
            return Vec::new();
        };
        let order = |a: &(&str, i32), b: &(&str, i32)| b.1.cmp(&a.1).then(a.0.cmp(b.0));
        let mut all: Vec<(&str, i32)> = ratings.iter().map(|(p, &r)| (p.as_str(), r)).collect();
        if count > 0 && count < all.len() {
            all.select_nth_unstable_by(count - 1, order);
        }
        all.truncate(count);
        all.sort_unstable_by(order);
        all
    }

    /// The stored skill of a player in a list with an MMR.
    pub fn held(&self, list: &str, player: &str) -> Option<Held> {
        self.state.skills.get(list)?.get(player).copied()
    }

    /// The board of a list with an MMR: everybody with enough matches, by what
    /// they have proven, equal ones by player id.
    pub fn board(&self, list: &str, matches: u32, count: usize) -> Vec<(&str, Held)> {
        let mut all: Vec<(&str, Held)> = self
            .state
            .skills
            .get(list)
            .into_iter()
            .flatten()
            .filter(|(_, held)| held.skill.matches >= matches)
            .map(|(player, held)| (player.as_str(), *held))
            .collect();
        all.sort_by_key(|(player, held)| (std::cmp::Reverse(held.skill.proven()), *player));
        all.truncate(count);
        all
    }

    /// Whether a match has been counted.
    pub fn remembered(&self, reference: &MatchRef) -> Remembered {
        if let Some(settled) = self.state.results.get(reference) {
            return Remembered::Counted(Arc::clone(settled));
        }
        match run_number(&reference.instance) {
            Some(run) if run <= self.state.forgotten_run => Remembered::TooOld,
            _ => Remembered::NotCounted,
        }
    }
}

impl State {
    fn add(&mut self, settled: Arc<Settled>) {
        if let Some(list) = &settled.list {
            for change in settled.ratings.iter().flatten() {
                let player = change.player.clone();
                if let Some((_, skill)) = change.skill {
                    let at_s = settled.at_s;
                    let skills = self.skills.entry(list.clone()).or_default();
                    skills.insert(player, Held { skill, at_s });
                } else {
                    let ratings = self.ratings.entry(list.clone()).or_default();
                    ratings.insert(player, change.after);
                }
            }
        }
        self.remember(settled);
    }

    fn remember(&mut self, settled: Arc<Settled>) {
        self.order.push_back(settled.reference.clone());
        self.results.insert(settled.reference.clone(), settled);
    }

    fn forget(&mut self, remember: usize) {
        while self.order.len() > remember {
            if let Some(oldest) = self.order.pop_front() {
                self.results.remove(&oldest);
                let run = run_number(&oldest.instance).unwrap_or(0);
                self.forgotten_run = self.forgotten_run.max(run);
            }
        }
    }

    /// Add the records of a journal. Returns the length of its finished part.
    /// `folder` is the id of the folder, once a file has told it.
    fn add_journal(
        &mut self,
        bytes: &[u8],
        after: u64,
        folder: &mut Option<String>,
    ) -> Result<usize, String> {
        let mut at = 0;
        let mut lines = 0;
        while let Some(length) = bytes[at..].iter().position(|&b| b == b'\n') {
            lines += 1;
            let here = |reason: String| format!("line {lines}: {reason}");
            let value = check_line(&bytes[at..at + length]).map_err(here)?;
            if lines == 1 {
                check_header(&value, "journal", &[JOURNAL_VERSION], after, folder).map_err(here)?;
            } else {
                self.add_record(value).map_err(here)?;
            }
            at += length + 1;
        }
        // A finished record whose line feed was changed is not a crash.
        if let Some((_, record)) = bytes[at..].split_last()
            && check_line(record).is_ok()
        {
            return Err(format!(
                "line {}: it does not end in a line feed",
                lines + 1
            ));
        }
        Ok(at)
    }

    fn add_record(&mut self, mut value: Value) -> Result<(), String> {
        let number = value["number"].as_u64();
        if number != Some(self.last + 1) {
            return Err(format!("it should be record {}", self.last + 1));
        }
        if let Some(run) = value["run"].as_str() {
            if run_number(run) != Some(self.runs + 1) {
                return Err(format!("it should begin run {}", self.runs + 1));
            }
            self.runs += 1;
        } else {
            let settled = Settled::from_json(value["result"].take())
                .ok_or("it is neither a run nor a result")?;
            if self.results.contains_key(&settled.reference) {
                return Err("it counts a match for the second time".to_string());
            }
            self.add(Arc::new(settled));
        }
        self.last += 1;
        Ok(())
    }

    fn to_snapshot(&self, folder: &str) -> Value {
        let results: Vec<Value> = self
            .order
            .iter()
            .filter_map(|reference| Some(self.results.get(reference)?.to_json()))
            .collect();
        let skills: BTreeMap<&String, BTreeMap<&String, Value>> = self
            .skills
            .iter()
            .map(|(list, players)| {
                let one = |(player, held): (_, &Held)| {
                    let [rating, uncertainty, matches] = numbers(&held.skill);
                    (player, json!([rating, uncertainty, matches, held.at_s]))
                };
                (list, players.iter().map(one).collect())
            })
            .collect();
        let version = if skills.is_empty() {
            SNAPSHOT_VERSION
        } else {
            SNAPSHOT_WITH_SKILLS
        };
        json!({
            "snapshot": version,
            "after": self.last,
            "folder": folder,
            "runs": self.runs,
            "forgotten_run": self.forgotten_run,
            "ratings": self.ratings,
            "skills": skills,
            "results": results,
        })
    }

    fn from_snapshot(
        bytes: &[u8],
        after: u64,
        folder: &mut Option<String>,
    ) -> Result<Self, String> {
        let line = bytes
            .strip_suffix(b"\n")
            .ok_or("it does not end in a line feed")?;
        let value = check_line(line)?;
        let versions = &[SNAPSHOT_VERSION, SNAPSHOT_WITH_SKILLS];
        check_header(&value, "snapshot", versions, after, folder)?;
        Self::from_value(value, after).ok_or_else(|| "it has fields of the wrong kind".to_string())
    }

    fn from_value(mut value: Value, last: u64) -> Option<Self> {
        let mut state = Self {
            last,
            runs: value["runs"].as_u64()?,
            forgotten_run: value["forgotten_run"].as_u64()?,
            ..Self::default()
        };
        for (list, players) in value["ratings"].as_object()? {
            let ratings: Option<BTreeMap<String, i32>> = players
                .as_object()?
                .iter()
                .map(|(player, rating)| Some((player.clone(), small(rating)?)))
                .collect();
            state.ratings.insert(list.clone(), ratings?);
        }
        // Version 0.1 did not have them.
        for (list, players) in value["skills"].as_object().into_iter().flatten() {
            let skills: Option<BTreeMap<String, Held>> = players
                .as_object()?
                .iter()
                .map(|(player, held)| {
                    let skill = skill(held.as_array()?.get(..3)?)?;
                    let at_s = held.get(3)?.as_u64()?;
                    Some((player.clone(), Held { skill, at_s }))
                })
                .collect();
            state.skills.insert(list.clone(), skills?);
        }
        for result in value["results"].as_array_mut()? {
            let settled = Settled::from_json(result.take())?;
            if state.results.contains_key(&settled.reference) {
                return None;
            }
            state.remember(Arc::new(settled));
        }
        Some(state)
    }
}

impl Settled {
    fn to_json(&self) -> Value {
        let one = |c: &Change| {
            // Lists in the place of numbers, so that version 0.1 refuses a
            // skill instead of reading half of it.
            match &c.skill {
                Some((before, after)) => json!([c.player, numbers(before), numbers(after)]),
                None => json!([c.player, c.before, c.after]),
            }
        };
        let ratings: Vec<Vec<Value>> = self
            .ratings
            .iter()
            .map(|side| side.iter().map(one).collect())
            .collect();
        let mut value = json!({
            "run": self.reference.instance,
            "match": self.reference.number,
            "format": self.format,
            "ranks": self.ranking.places(),
            "ratings": ratings,
            "at": self.at_s,
        });
        if let Some(list) = &self.list {
            value["list"] = json!(list);
        }
        value
    }

    fn from_json(value: Value) -> Option<Self> {
        let change = |change: &Value| {
            let [player, before, after] = change.as_array()?.as_slice() else {
                return None;
            };
            let player = player.as_str()?.to_string();
            if let (Some(before), Some(after)) = (before.as_array(), after.as_array()) {
                let (before, after) = (skill(before)?, skill(after)?);
                return Some(Change {
                    player,
                    before: before.matchmaking(),
                    after: after.matchmaking(),
                    skill: Some((before, after)),
                });
            }
            Some(Change {
                player,
                before: small(before)?,
                after: small(after)?,
                skill: None,
            })
        };
        let ratings: Option<Vec<Vec<Change>>> = value["ratings"]
            .as_array()?
            .iter()
            .map(|side| side.as_array()?.iter().map(change).collect())
            .collect();
        Some(Self {
            reference: MatchRef {
                instance: value["run"].as_str()?.to_string(),
                number: value["match"].as_u64()?,
            },
            format: value["format"].as_str()?.to_string(),
            ranking: ranking(&value["ranks"])?,
            list: match value.get("list") {
                None => None,
                Some(list) => Some(list.as_str()?.to_string()),
            },
            ratings: ratings?,
            // Version 0.1 did not save it here, and did not need it.
            at_s: value.get("at").and_then(Value::as_u64).unwrap_or(0),
        })
    }
}

fn numbers(skill: &Skill) -> [Value; 3] {
    [
        json!(skill.rating),
        json!(skill.uncertainty),
        json!(skill.matches),
    ]
}

fn skill(numbers: &[Value]) -> Option<Skill> {
    Some(Skill {
        rating: numbers.first()?.as_f64()?,
        uncertainty: numbers.get(1)?.as_f64()?,
        matches: u32::try_from(numbers.get(2)?.as_u64()?).ok()?,
    })
}

fn small(value: &Value) -> Option<i32> {
    i32::try_from(value.as_i64()?).ok()
}

fn ranking(value: &Value) -> Option<Ranking> {
    let places: Option<Vec<u32>> = value
        .as_array()?
        .iter()
        .map(|place| u32::try_from(place.as_u64()?).ok())
        .collect();
    Ranking::from_places(&places?).ok()
}

/// The number in a run name such as `r12-0123456789abcdef`.
fn run_number(run: &str) -> Option<u64> {
    run.strip_prefix('r')?.split_once('-')?.0.parse().ok()
}

fn line(value: &Value) -> String {
    let text = value.to_string();
    format!("{:08x} {text}\n", crc32(text.as_bytes()))
}

/// Check one line without its line feed.
fn check_line(line: &[u8]) -> Result<Value, String> {
    let wrong = || "its checksum is wrong".to_string();
    let (sum, text) = line.split_at_checked(9).ok_or_else(wrong)?;
    if sum != format!("{:08x} ", crc32(text)).as_bytes() {
        return Err(wrong());
    }
    serde_json::from_slice(text).map_err(|e| format!("not valid JSON: {e}"))
}

/// Check the first line of a file. The first file that is read tells the id of
/// the folder, and the others must have the same.
fn check_header(
    value: &Value,
    kind: &str,
    versions: &[u64],
    after: u64,
    folder: &mut Option<String>,
) -> Result<(), String> {
    match value[kind].as_u64() {
        Some(found) if versions.contains(&found) => {}
        Some(found) => {
            return Err(format!(
                "it has version {found}, and this program reads version {versions:?}"
            ));
        }
        None => return Err(format!("it does not begin like a {kind}")),
    }
    if value["after"].as_u64() != Some(after) {
        return Err("its name and its contents do not agree".to_string());
    }
    let id = value["folder"].as_str().ok_or("it has no folder id")?;
    if folder.get_or_insert_with(|| id.to_string()) != id {
        return Err(
            "its folder id is not that of the file read before it, so one of the two comes from \
             another data folder"
                .to_string(),
        );
    }
    Ok(())
}

/// The CRC-32 used by zip and Ethernet. It finds every change of up to 32
/// neighboring bits. It is not a protection against somebody who wants to
/// change the file.
fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut at = 0;
        while at < 256 {
            let mut value = at as u32;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 1 == 1 {
                    0xEDB8_8320 ^ (value >> 1)
                } else {
                    value >> 1
                };
                bit += 1;
            }
            table[at] = value;
            at += 1;
        }
        table
    };
    !bytes.iter().fold(!0, |sum, &byte| {
        (sum >> 8) ^ TABLE[((sum ^ u32::from(byte)) & 0xFF) as usize]
    })
}

/// Put the unfinished end of a file into a file of its own, on the disk, before
/// it is cut off. Returns the name of that file.
fn move_away(
    disk: &mut dyn Disk,
    names: &[String],
    from: &str,
    bytes: &[u8],
) -> io::Result<String> {
    let mut number = 1;
    let mut name = format!("removed-from-{from}.{number}");
    // An earlier start may have kept the same bytes and then failed to shorten
    // the file. One copy of them is enough.
    let is_kept = loop {
        if !names.contains(&name) {
            break false;
        }
        if disk.read(&name).is_ok_and(|kept| kept == bytes) {
            break true;
        }
        number += 1;
        name = format!("removed-from-{from}.{number}");
    };
    if !is_kept {
        disk.append(&name, bytes)?;
    }
    disk.sync(&name)?;
    disk.sync_folder()?;
    Ok(name)
}

fn read(disk: &mut dyn Disk, name: &str) -> Result<Vec<u8>, StoreError> {
    disk.read(name)
        .map_err(|error| failed(&format!("read {name}"), error))
}

fn failed(doing: &str, error: io::Error) -> StoreError {
    StoreError::Io {
        doing: doing.to_string(),
        error,
    }
}

fn damaged(file: &str, reason: impl Into<String>) -> StoreError {
    StoreError::Damaged {
        file: file.to_string(),
        reason: reason.into(),
    }
}

/// The time of day, for people who read the journal and for the doubt that
/// comes back while a player is away.
pub fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// A number that differs from call to call and from computer to computer. The
/// standard library seeds its hash maps from the random source of the system,
/// and that is the only way to it without another crate. It is good enough to
/// tell folders and runs apart, and is not used for anything secret.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::hash::RandomState::new().build_hasher();
    hasher.write_u64(unix_seconds());
    hasher.write_u32(std::process::id());
    hasher.finish()
}

#[cfg(test)]
mod tests;
