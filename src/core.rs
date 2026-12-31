//! The single owner of the engine and the store.
//!
//! Everything here runs on one thread. A request is handled in this order: the
//! clock moves to the time it arrived, the engine changes, a result is saved,
//! the events go out, and the answer goes out last. So nobody ever hears of a
//! result that is not on the disk.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use match_engine::engine::{
    Engine, EngineError, EngineOptions, EventKind, HostCapability, JoinRequest, MatchRecord,
    MatchRef, MatchState, Place, PlayerPlace, Room, Round,
};
use match_engine::format::RelaxingLimit;
use match_engine::formation::{Decision, NoMatchReason, Player};
use match_engine::ratings::Ranking;
use match_engine::skill::{InvalidSkills, Mmr, Outcome, Seat, Skill};
use match_engine::teams::even_teams;
use serde_json::{Map, Value, json};

use crate::conn::Conn;
use crate::fields::is_id;
use crate::inbox::{Arrived, CLOCK_START_MS, Inbox, Next};
use crate::protocol::{Code, Details, Refusal, Request, answer_line, to_line};
use crate::settings::{FormatEntry, MmrEntry, Settings};
use crate::store::{Change, Remembered, Settled, Store, StoreError, unix_seconds};
use crate::view::{self, fields};

/// Ended matches the engine keeps with all details. More matches than this
/// cannot end in one call, so an event always finds its match.
const ENDED_MATCHES: usize = 1_024;

/// Requests handled before a due search for matches gets its turn, so that a
/// steady stream of requests cannot put it off forever.
const REQUESTS_BEFORE_SEARCH: u32 = 256;

/// Bytes of events kept, whatever their number.
const MAX_EVENT_BYTES: usize = 32 * 1024 * 1024;

/// Events after which penalty records without meaning are thrown away.
const EVENTS_BEFORE_TIDYING: u32 = 1_000;

type Fields = Map<String, Value>;

/// Work until told to stop, or until the disk fails.
pub fn run(core: &mut Core, inbox: &Inbox) -> Result<(), StoreError> {
    let mut handled = 0;
    loop {
        if handled < REQUESTS_BEFORE_SEARCH || !core.search_is_due() {
            match inbox.next(core.next_wake_ms(), core.engine.next_deadline_ms()) {
                Next::Stop => return Ok(()),
                Next::Handle(arrived) => {
                    core.handle(arrived)?;
                    handled += 1;
                    continue;
                }
                Next::Quiet(now_ms) => core.pass_time(now_ms),
            }
        }
        // A match that forms now would have no time to be played.
        if !inbox.is_stopping() {
            core.search();
        }
        handled = 0;
    }
}

/// Events as they were sent, for clients that come back.
#[derive(Default)]
struct EventLog {
    lines: VecDeque<Arc<str>>,
    bytes: usize,
    /// Number of the newest event.
    newest: u64,
}

impl EventLog {
    fn oldest(&self) -> u64 {
        self.newest + 1 - self.lines.len() as u64
    }

    fn add(&mut self, line: Arc<str>, keep: usize) {
        self.newest += 1;
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.lines.len() > keep || self.bytes > MAX_EVENT_BYTES {
            match self.lines.pop_front() {
                Some(line) => self.bytes -= line.len(),
                None => break,
            }
        }
    }

    fn since(&self, number: u64) -> impl Iterator<Item = Arc<str>> {
        let skip = number.saturating_sub(self.oldest()) as usize;
        self.lines.iter().skip(skip).cloned()
    }
}

pub struct Core {
    settings: Arc<Settings>,
    engine: Engine,
    store: Store,
    /// The right to report on each match being played.
    capabilities: BTreeMap<u64, HostCapability>,
    events: EventLog,
    subscribers: Vec<Arc<Conn>>,
    /// Something changed that may allow a match.
    changed: bool,
    /// When time alone may allow a match.
    look_again_ms: Option<u64>,
    events_since_tidying: u32,
    failure: Option<StoreError>,
    /// The match with an MMR that was counted last, until its event is sent.
    last_mmr: Option<(u64, Vec<Vec<Change>>)>,
}

impl Core {
    /// `now_ms` is what the clock shows at the start.
    pub fn new(
        settings: Arc<Settings>,
        store: Store,
        run: &str,
        now_ms: u64,
    ) -> Result<Self, EngineError> {
        let options = EngineOptions {
            look_ahead: settings.look_ahead,
            search_limit: settings.search_limit,
            conduct: settings.penalties.clone(),
            max_ended_matches: ENDED_MATCHES,
            // Events are taken out after each call, so none are ever lost.
            max_events: usize::MAX,
        };
        let mut engine = Engine::new(run, options)?;
        engine.advance_to(now_ms)?;
        for format in &settings.formats {
            engine.register(format.settings.clone())?;
        }
        let mut core = Self {
            settings,
            engine,
            store,
            capabilities: BTreeMap::new(),
            events: EventLog::default(),
            subscribers: Vec::new(),
            changed: false,
            look_again_ms: None,
            events_since_tidying: 0,
            failure: None,
            last_mmr: None,
        };
        core.publish();
        Ok(core)
    }

    // --- Time and forming matches ---

    /// Move the clock when nobody is in line.
    pub fn pass_time(&mut self, now_ms: u64) {
        self.advance(now_ms);
        self.publish();
    }

    fn advance(&mut self, now_ms: u64) {
        // The inbox gives times that never go down.
        if let Err(error) = self.engine.advance_to(now_ms) {
            crate::log(&format!("the clock was not moved: {error}"));
        }
    }

    /// When to look at the clock again. `None` means never: an idle server
    /// sleeps until somebody sends something.
    pub fn next_wake_ms(&self) -> Option<u64> {
        if self.search_is_due() {
            return Some(0);
        }
        let look_again = self.look_again_ms.filter(|_| self.can_form());
        [self.engine.next_deadline_ms(), look_again]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn search_is_due(&self) -> bool {
        let time = self
            .look_again_ms
            .is_some_and(|at| at <= self.engine.now_ms());
        (self.changed || time) && self.can_form()
    }

    fn can_form(&self) -> bool {
        self.engine.queue().next().is_some() && self.free_place().is_some()
    }

    fn free_place(&self) -> Option<&Place> {
        self.settings
            .places
            .iter()
            .find(|place| self.engine.place_holder(place).is_none())
    }

    /// One bounded step: form at most one match. If one was formed there may be
    /// more, and the next step looks for it after requests had their turn.
    pub fn search(&mut self) {
        if !self.search_is_due() {
            return;
        }
        let Some(place) = self.free_place().cloned() else {
            return;
        };
        let round = self.engine.form_matches(Room::Places(&[place]), &[]);
        self.changed = false;
        self.look_again_ms = None;
        match round {
            Ok(round) => {
                self.changed = !round.formed.is_empty();
                self.look_again_ms = self.look_again(&round);
            }
            Err(error) => crate::log(&format!("the search for matches failed: {error}")),
        }
        self.publish();
    }

    /// When the same search could find something new without any change.
    fn look_again(&self, round: &Round) -> Option<u64> {
        let now = self.engine.now_ms();
        let soon = now.saturating_add(self.settings.limits.recheck_ms);
        round
            .remaining
            .iter()
            .filter_map(|format| match &format.decision {
                Decision::Hold { until_ms, .. } => Some((*until_ms).max(now + 1)),
                Decision::NoMatch(
                    NoMatchReason::OutsideLimits | NoMatchReason::SearchLimitReached,
                ) => self.time_helps(&format.format).then_some(soon),
                _ => None,
            })
            .min()
    }

    /// Whether a rating limit can still relax, or patience can still run out,
    /// for somebody who waits for this format.
    fn time_helps(&self, format: &str) -> bool {
        let Some(entry) = self.settings.format(format) else {
            return false;
        };
        let format = entry.settings.format();
        // The one who joined last is the last for whom time makes a difference.
        let newest = self
            .engine
            .queue()
            .filter(|e| e.formats.iter().any(|f| f == format.name()))
            .map(|e| e.group.joined_ms())
            .max();
        let Some(newest) = newest else {
            return false;
        };
        let waited = self.engine.now_ms().saturating_sub(newest);
        let relaxes = |limit: RelaxingLimit| limit.after(waited) < limit.after(u64::MAX);
        format.balance_limit().is_some_and(relaxes)
            || format.spread_limit().is_some_and(relaxes)
            || format.patience_ms().is_some_and(|ms| waited < ms)
    }

    // --- Events ---

    /// Send what the last call to the engine changed, and free the places of
    /// matches that ended before they were started. Nobody has been sent there,
    /// so there is nothing to clear.
    fn publish(&mut self) {
        loop {
            let unused = self.publish_once();
            if unused.is_empty() {
                break;
            }
            for number in unused {
                let reference = self.engine.reference(number);
                if let Err(error) = self.engine.confirm_clear(&reference) {
                    crate::log(&format!(
                        "the place of match {number} was not freed: {error}"
                    ));
                }
            }
        }
        if self.events_since_tidying >= EVENTS_BEFORE_TIDYING {
            self.events_since_tidying = 0;
            self.engine.remove_settled_standings();
        }
    }

    /// Returns the matches among the events that ended before their start.
    fn publish_once(&mut self) -> Vec<u64> {
        let mut unused = Vec::new();
        let mut newest = 0;
        for event in self.engine.events() {
            newest = event.number;
            let mut was_played = false;
            match &event.kind {
                EventKind::Joined { .. }
                | EventKind::LeftQueue { .. }
                | EventKind::Requeued { .. }
                | EventKind::PlaceCleared { .. } => self.changed = true,
                EventKind::MatchEnded { number, .. } => {
                    was_played = self.capabilities.remove(number).is_some();
                    if !was_played {
                        unused.push(*number);
                    }
                }
                _ => {}
            }
            let line: Arc<str> = {
                let mmr = match (&event.kind, &self.last_mmr) {
                    (EventKind::MatchEnded { number, .. }, Some((last, changes)))
                        if number == last =>
                    {
                        Some(changes.as_slice())
                    }
                    _ => None,
                };
                to_line(view::event(&self.engine, event, was_played, mmr)).into()
            };
            self.subscribers.retain(|conn| conn.send(line.clone()));
            self.events.add(line, self.settings.limits.keep_events);
            self.events_since_tidying += 1;
        }
        if newest > 0
            && let Err(error) = self.engine.mark_read(newest)
        {
            crate::log(&format!("events were not marked as read: {error}"));
        }
        unused
    }

    // --- Requests ---

    /// Handle one request. An error means that the disk failed and the server
    /// must stop; whoever caused it has been told.
    pub fn handle(&mut self, arrived: Arrived) -> Result<(), StoreError> {
        let Arrived {
            at_ms,
            conn,
            id,
            request,
            bytes,
        } = arrived;
        // Requests of several connections take turns, so one may be handled
        // after a later one, but never after a deadline between them.
        self.pass_time(at_ms.max(self.engine.now_ms()));
        if let Request::Subscribe { from } = request {
            self.subscribe(&conn, id, from);
        } else {
            let answer = self.answer(request);
            // After a failure the events would tell of a result that may not
            // be saved.
            if self.failure.is_none() {
                self.publish();
            }
            conn.send(answer_line(id, answer).into());
        }
        conn.end_request(bytes);
        match self.failure.take() {
            Some(error) => Err(error),
            None => self.store.compact_if_due().map(|_| ()),
        }
    }

    fn answer(&mut self, request: Request) -> Result<Fields, Refusal> {
        match request {
            Request::Ping => Ok(fields! { "now_ms": self.engine.now_ms() }),
            Request::Join {
                group,
                players,
                formats,
                waited_ms,
            } => self.join(group, players, formats, waited_ms),
            Request::Leave { player } => {
                let entry = self.engine.leave_queue(&player)?;
                Ok(view::entry(&entry, self.engine.now_ms()))
            }
            Request::Player { player } => self.player(&player),
            Request::Queue => {
                let now = self.engine.now_ms();
                let groups: Vec<Fields> =
                    self.engine.queue().map(|e| view::entry(e, now)).collect();
                Ok(fields! { "groups": groups, "next_event": self.events.newest + 1 })
            }
            Request::Matches => Ok(self.matches()),
            Request::Formats => {
                let formats: Vec<Value> = self.settings.formats.iter().map(view::format).collect();
                Ok(fields! { "formats": formats })
            }
            Request::Answer {
                reference,
                player,
                answer,
            } => {
                let state = self.engine.answer(&reference, &player, answer)?;
                Ok(match_state(&reference, &state))
            }
            Request::Start { reference } => {
                let capability = self.engine.start(&reference)?;
                self.capabilities.insert(reference.number, capability);
                Ok(match_state(&reference, &MatchState::Active))
            }
            Request::LeftEarly { reference, player } => {
                let state = self.engine.match_record(&reference)?.state;
                let capability = self
                    .capabilities
                    .get(&reference.number)
                    .ok_or(EngineError::WrongState { state })?;
                let is_new = self.engine.report_left_early(capability, &player)?;
                Ok(fields! { "player": player, "recorded_now": is_new })
            }
            Request::Result {
                reference,
                ranks,
                details,
            } => self.result(&reference, &ranks, &details),
            Request::Cancel { reference } => {
                self.engine.cancel(&reference)?;
                Ok(fields! { "match": view::reference(&reference), "state": "ended" })
            }
            Request::Clear { reference } => {
                let is_new = self.engine.confirm_clear(&reference)?;
                Ok(fields! {
                    "match": view::reference(&reference),
                    "cleared_now": is_new,
                })
            }
            Request::Penalty { player } => {
                let standing = self.engine.standing(&player)?;
                Ok(view::standing(&player, &standing))
            }
            Request::Pardon { player } => {
                let forgiven = self.engine.pardon(&player)?;
                Ok(fields! { "player": player, "forgiven": forgiven })
            }
            Request::Rating { player, format } => {
                let entry = self.format(&format)?;
                if !is_id(&player) {
                    return Err(EngineError::InvalidId.into());
                }
                if let Some(mmr) = &entry.mmr {
                    let skill = self.skill(entry, &player, unix_seconds());
                    let mut answer = view::skill(&player, &skill);
                    answer.extend(fields! {
                        "rating_list": entry.rating_list,
                        "placed": skill.matches >= mmr.placement_matches,
                        "stored": self.store.held(&entry.rating_list, &player).is_some(),
                    });
                    return Ok(answer);
                }
                let stored = self.store.rating(&entry.rating_list, &player);
                Ok(fields! {
                    "player": player,
                    "rating_list": entry.rating_list,
                    "rating": stored.unwrap_or(entry.starting_rating),
                    "stored": stored.is_some(),
                })
            }
            Request::Top { format, count } => {
                let entry = self.format(&format)?;
                let list = &entry.rating_list;
                if let Some(mmr) = &entry.mmr {
                    let board = self.store.board(list, mmr.placement_matches, count);
                    let players: Vec<Fields> = board
                        .iter()
                        .map(|(player, held)| view::skill(player, &held.skill))
                        .collect();
                    return Ok(fields! { "rating_list": list, "players": players });
                }
                let players: Vec<Value> = self
                    .store
                    .top(list, count)
                    .into_iter()
                    .map(|(player, rating)| json!({ "player": player, "rating": rating }))
                    .collect();
                Ok(fields! { "rating_list": list, "players": players })
            }
            Request::Chance { format, sides } => {
                let (entry, mmr) = self.mmr(&format)?;
                once(sides.iter().flatten())?;
                let now = unix_seconds();
                let mut seats: Vec<Vec<Seat>> = Vec::new();
                for side in &sides {
                    let one = |player: &String| self.skill(entry, player, now).into();
                    seats.push(side.iter().map(one).collect());
                }
                let chances = mmr.rules.chances(&seats).map_err(bad_match)?;
                Ok(fields! { "format": format, "chances": rounded(&chances) })
            }
            Request::Teams { format, players } => {
                let (entry, mmr) = self.mmr(&format)?;
                once(&players)?;
                let now = unix_seconds();
                let one = |player: &String| self.skill(entry, player, now);
                let skills: Vec<Skill> = players.iter().map(one).collect();
                let alone: Vec<usize> = (0..players.len()).collect();
                let split = even_teams(&mmr.rules, &skills, &alone).map_err(bad_match)?;
                let team = |team: &Vec<usize>| -> Vec<&String> {
                    team.iter().map(|&at| &players[at]).collect()
                };
                Ok(fields! {
                    "format": format,
                    "sides": split.teams.iter().map(team).collect::<Vec<_>>(),
                    "chances": rounded(&[split.chance, 1.0 - split.chance]),
                })
            }
            Request::Refused(refusal) => Err(refusal),
            // Handled before.
            Request::Subscribe { .. } => Err(Refusal::new(Code::Internal, "not handled")),
        }
    }

    fn format(&self, name: &str) -> Result<&FormatEntry, Refusal> {
        self.settings.format(name).ok_or_else(|| {
            Refusal::new(Code::UnknownFormat, format!("there is no format {name}"))
                .with("format", name)
        })
    }

    /// A format with an MMR.
    fn mmr(&self, name: &str) -> Result<(&FormatEntry, &MmrEntry), Refusal> {
        let entry = self.format(name)?;
        let none = || Refusal::new(Code::NoMmr, format!("the format {name} has no MMR"));
        Ok((entry, entry.mmr.as_ref().ok_or_else(none)?))
    }

    /// The skill of a player now. A plain rating from before the format had an
    /// MMR is where the player starts, with the doubt of a newcomer.
    fn skill(&self, entry: &FormatEntry, player: &str, now_s: u64) -> Skill {
        let Some(mmr) = &entry.mmr else {
            return Mmr::elo().newcomer();
        };
        if let Some(held) = self.store.held(&entry.rating_list, player) {
            let days = now_s.saturating_sub(held.at_s) as f64 / 86_400.0;
            return mmr.rules.after_days_away(held.skill, days);
        }
        let mut skill = mmr.rules.newcomer();
        if let Some(rating) = self.store.rating(&entry.rating_list, player) {
            skill.rating = f64::from(rating);
        }
        skill
    }

    fn join(
        &mut self,
        group: Option<String>,
        players: Vec<(String, Option<i32>)>,
        formats: Vec<String>,
        waited_ms: Option<u64>,
    ) -> Result<Fields, Refusal> {
        let mut entries = Vec::new();
        for name in &formats {
            entries.push(self.format(name)?);
        }
        let Some(first) = entries.first() else {
            return Err(Refusal::new(Code::NoFormat, "a join needs a format"));
        };
        // The engine knows one rating for each waiting player.
        if entries.iter().any(|e| e.rating_list != first.rating_list) {
            return Err(Refusal::new(
                Code::DifferentRatingLists,
                "the formats of one join must share a rating list",
            ));
        }
        let players: Vec<Player> = players
            .into_iter()
            .map(|(player, given)| {
                let now = unix_seconds();
                let mmr = || Some(self.skill(first, &player, now).matchmaking());
                let stored = || self.store.rating(&first.rating_list, &player);
                let known = || if first.mmr.is_some() { mmr() } else { stored() };
                let rating = given.or_else(known).unwrap_or(first.starting_rating);
                Player::new(&player, rating)
            })
            .collect();
        let shown = view::players(&players);
        let id = match (group, players.first()) {
            (Some(group), _) => group,
            (None, Some(player)) => player.id.clone(),
            (None, None) => return Err(Refusal::new(Code::NoPlayers, "nobody joins")),
        };
        let formats: Vec<&str> = formats.iter().map(String::as_str).collect();
        let mut request = JoinRequest::group(&id, players, &formats);
        if let Some(waited) = waited_ms {
            // The clock begins at this limit, so the difference is never below
            // zero.
            let waited = waited.min(CLOCK_START_MS);
            request = request.with_waiting_since(self.engine.now_ms().saturating_sub(waited));
        }
        self.engine.join(request)?;
        Ok(fields! { "group": id, "players": shown })
    }

    fn player(&self, player: &str) -> Result<Fields, Refusal> {
        if !is_id(player) {
            return Err(EngineError::InvalidId.into());
        }
        Ok(match self.engine.player(player) {
            PlayerPlace::Absent => fields! { "player": player, "where": "absent" },
            PlayerPlace::Queued { group, since_ms } => fields! {
                "player": player, "where": "queue", "group": group,
                "waited_ms": self.engine.now_ms().saturating_sub(since_ms),
            },
            PlayerPlace::InMatch(reference) => fields! {
                "player": player,
                "where": "match",
                "match": view::reference(&reference),
            },
        })
    }

    /// The matches that have not ended, and those whose place is not clear.
    fn matches(&self) -> Fields {
        let live: Vec<Fields> = self.engine.live_matches().map(view::record).collect();
        let running: BTreeSet<&MatchRef> =
            self.engine.live_matches().map(|m| &m.reference).collect();
        let to_clear: Vec<Value> = self
            .settings
            .places
            .iter()
            .filter_map(|place| {
                let holder = self.engine.place_holder(place)?;
                (!running.contains(&holder)).then(
                    || json!({ "match": view::reference(&holder), "place": view::place(place) }),
                )
            })
            .collect();
        fields! {
            "matches": live,
            "to_clear": to_clear,
            "next_event": self.events.newest + 1,
        }
    }

    // --- Results ---

    fn result(
        &mut self,
        reference: &MatchRef,
        ranks: &[u32],
        details: &Details,
    ) -> Result<Fields, Refusal> {
        if let Some(settled) = self.recorded(reference) {
            return same_result(&settled, ranks);
        }
        if reference.instance != self.engine.instance() {
            return Err(self.lost(reference));
        }
        let record = self.engine.match_record(reference)?;
        let expected = record.found.sides.len();
        if ranks.len() != expected {
            return Err(wrong_number_of_sides(expected, ranks.len()));
        }
        let state = record.state;
        let ranking = ranking(ranks)?;
        let now_s = unix_seconds();
        // Before anything changes, because the details may be wrong.
        let changes = self.mmr_changes(record, &ranking, details, now_s)?;
        let capability = self
            .capabilities
            .get(&reference.number)
            .ok_or(EngineError::WrongState { state })?;
        self.engine.report_result(capability, &ranking)?;
        let mut settled = self.settled(self.engine.match_record(reference)?, ranking);
        settled.at_s = now_s;
        if let Some(changes) = changes {
            // Whoever is back in the queue waits with the new rating.
            for change in changes.iter().flatten() {
                if !self.waits_in(settled.list.as_deref(), &change.player) {
                    continue;
                }
                if let Err(error) = self.engine.update_rating(&change.player, change.after) {
                    crate::log(&format!("a waiting player kept the old rating: {error}"));
                }
            }
            settled.ratings.clone_from(&changes);
            self.last_mmr = Some((reference.number, changes));
        }
        let answer = result_answer(&settled, "counted");
        if let Err(error) = self.store.settle(settled) {
            self.failure = Some(error);
            return Err(Refusal::new(
                Code::StorageFailed,
                "the result could not be saved and the server stops; report it again to the \
                 next run",
            ));
        }
        Ok(answer)
    }

    /// Whether a player waits for formats of this list. A substitute may wait
    /// for others, where this rating means nothing.
    fn waits_in(&self, list: Option<&str>, player: &str) -> bool {
        let entry = self
            .engine
            .queue()
            .find(|e| e.group.members().iter().any(|m| m.id == player));
        let format = entry.and_then(|e| self.settings.format(e.formats.first()?));
        format.is_some_and(|f| Some(f.rating_list.as_str()) == list)
    }

    /// What a result does in a format with an MMR.
    fn mmr_changes(
        &self,
        record: &MatchRecord,
        ranking: &Ranking,
        details: &Details,
        now_s: u64,
    ) -> Result<Option<Vec<Vec<Change>>>, Refusal> {
        let entry = self.format(&record.found.format)?;
        let Some(mmr) = &entry.mmr else {
            return Ok(None);
        };
        let wrong = |at: usize, text: &str| {
            Err(Refusal::new(
                Code::BadMessage,
                format!("pilots[{at}].{text}"),
            ))
        };
        let mut names: Vec<Vec<String>> = Vec::new();
        let mut seats: Vec<Vec<Seat>> = Vec::new();
        for side in &record.found.sides {
            let one = |player: &String| Seat::from(self.skill(entry, player, now_s));
            seats.push(side.players.iter().map(one).collect());
            names.push(side.players.clone());
        }
        let mut seen = BTreeSet::new();
        for (at, pilot) in details.pilots.iter().enumerate() {
            if !seen.insert(&pilot.player) {
                return wrong(at, "player: is there twice");
            }
            let found = names
                .iter()
                .enumerate()
                .find_map(|(side, all)| Some((side, all.iter().position(|p| *p == pilot.player)?)));
            let (side, seat) = match (found, pilot.side) {
                (Some((side, _)), Some(given)) if side + 1 != given => {
                    return wrong(at, "side: is not the side this player was on");
                }
                (Some(found), _) => found,
                (None, None) => {
                    return wrong(at, "side: is missing, and the player was not in the match");
                }
                (None, Some(given)) if given > names.len() || !is_id(&pilot.player) => {
                    return wrong(at, "side: or the name of the player is not possible");
                }
                (None, Some(given)) => {
                    names[given - 1].push(pilot.player.clone());
                    seats[given - 1].push(self.skill(entry, &pilot.player, now_s).into());
                    (given - 1, seats[given - 1].len() - 1)
                }
            };
            seats[side][seat].share = pilot.share;
            seats[side][seat].performance = pilot.performance;
        }
        let outcome = Outcome::new(ranking.clone())
            .with_margin(details.margin.unwrap_or(0.0))
            .with_stake(details.stake.unwrap_or(1.0));
        let after = mmr.rules.rate(&seats, &outcome).map_err(bad_match)?;
        let change = |((player, seat), after): ((&String, &Seat), &Skill)| Change {
            player: player.clone(),
            before: seat.skill.matchmaking(),
            after: after.matchmaking(),
            skill: Some((seat.skill, *after)),
        };
        let sides = names.iter().zip(&seats).zip(&after);
        Ok(Some(
            sides
                .map(|((names, seats), after)| {
                    names.iter().zip(seats).zip(after).map(change).collect()
                })
                .collect(),
        ))
    }

    fn settled(&self, record: &MatchRecord, ranking: Ranking) -> Settled {
        let format = record.found.format.clone();
        let list = self
            .settings
            .format(&format)
            .filter(|entry| entry.is_rated())
            .map(|entry| entry.rating_list.clone());
        Settled {
            reference: record.reference.clone(),
            format,
            ranking,
            list,
            ratings: view::changes(record),
            at_s: 0,
        }
    }

    /// The counted result of a match, of this run or an earlier one.
    fn recorded(&self, reference: &MatchRef) -> Option<Arc<Settled>> {
        if let Remembered::Counted(settled) = self.store.remembered(reference) {
            return Some(settled);
        }
        let record = self.engine.match_record(reference).ok()?;
        let ranking = record.settlement.as_ref()?.ranking.clone();
        Some(Arc::new(self.settled(record, ranking)))
    }

    /// Why a match of an earlier run has no result here.
    fn lost(&self, reference: &MatchRef) -> Refusal {
        if self.store.remembered(reference) == Remembered::TooOld {
            Refusal::new(
                Code::MatchTooOld,
                "the match is so old that it is not known whether it was counted",
            )
        } else {
            Refusal::new(
                Code::MatchLost,
                "the match is not from this run and no result of it is known here",
            )
        }
    }

    // --- Subscribing ---

    fn subscribe(&mut self, conn: &Arc<Conn>, id: Option<Value>, from: Option<(String, u64)>) {
        self.subscribers.retain(|other| other.is_open());
        let first = match self.first_event(conn, from) {
            Ok(first) => first,
            Err(refusal) => {
                conn.send(answer_line(id, Err(refusal)).into());
                return;
            }
        };
        let answer = fields! { "run": self.engine.instance(), "next_event": first };
        if conn.send(answer_line(id, Ok(answer)).into()) {
            conn.send_shared(self.events.since(first));
            self.subscribers.push(Arc::clone(conn));
        }
    }

    fn first_event(&self, conn: &Arc<Conn>, from: Option<(String, u64)>) -> Result<u64, Refusal> {
        if self.subscribers.iter().any(|c| Arc::ptr_eq(c, conn)) {
            let text = "this connection is subscribed already";
            return Err(Refusal::new(Code::AlreadySubscribed, text));
        }
        let (oldest, next) = (self.events.oldest(), self.events.newest + 1);
        let Some((run, from)) = from else {
            return Ok(next);
        };
        let refuse = |code, text: &str| {
            Err(Refusal::new(code, text)
                .with("oldest", oldest)
                .with("next_event", next))
        };
        if run != self.engine.instance() {
            refuse(Code::EventsOtherRun, "these events are not from this run")
        } else if from < oldest {
            refuse(Code::EventsGone, "these events are no longer kept")
        } else if from > next {
            refuse(Code::EventsNotYet, "there is no such event yet")
        } else {
            Ok(from)
        }
    }
}

fn match_state(reference: &MatchRef, state: &MatchState) -> Fields {
    let mut answer = fields! {
        "match": view::reference(reference),
        "state": view::state(state),
    };
    if let MatchState::Ready { until_ms } = state {
        answer.insert("start_before_ms".to_string(), json!(until_ms));
    }
    answer
}

fn bad_match(error: InvalidSkills) -> Refusal {
    Refusal::new(Code::BadMessage, error)
}

/// Every name is possible and there once.
fn once<'a>(names: impl IntoIterator<Item = &'a String>) -> Result<(), Refusal> {
    let mut seen = BTreeSet::new();
    match names.into_iter().find(|n| !is_id(n) || !seen.insert(*n)) {
        None => Ok(()),
        Some(name) => Err(Refusal::new(
            Code::BadMessage,
            "a player is there twice, or the name is not possible",
        )
        .with("player", name.as_str())),
    }
}

/// Four digits are enough for a chance.
fn rounded(chances: &[f64]) -> Vec<f64> {
    chances.iter().map(|c| (c * 1e4).round() / 1e4).collect()
}

fn ranking(ranks: &[u32]) -> Result<Ranking, Refusal> {
    Ranking::from_places(ranks).map_err(|e| Refusal::new(Code::Internal, e))
}

fn wrong_number_of_sides(expected: usize, given: usize) -> Refusal {
    EngineError::WrongNumberOfSides { expected, given }.into()
}

/// Answer a report about a match that has a result.
fn same_result(settled: &Settled, ranks: &[u32]) -> Result<Fields, Refusal> {
    let expected = settled.ranking.places().len();
    if ranks.len() != expected {
        return Err(wrong_number_of_sides(expected, ranks.len()));
    }
    if ranking(ranks)? != settled.ranking {
        let recorded = settled.ranking.clone();
        return Err(EngineError::ResultConflict { recorded }.into());
    }
    Ok(result_answer(settled, "already_counted"))
}

fn result_answer(settled: &Settled, result: &str) -> Fields {
    fields! {
        "match": view::reference(&settled.reference),
        "result": result,
        "ratings": view::rating_changes(&settled.ratings),
    }
}

#[cfg(test)]
mod tests;
