//! Where requests wait for the engine thread, and the clock.
//!
//! A request gets its time under the same lock that puts it in line, and the
//! engine thread learns that the line is empty, and what time that was, under
//! that lock too. So no request can turn up later with a time that the engine
//! has already passed.
//!
//! # Turns
//!
//! Each connection has a line of its own, and the connections take turns, so
//! that one with many requests does not hold up the others. Within a
//! connection the order is kept. Between connections one rule comes first: as
//! long as anybody waits with a request from before the next deadline, requests
//! from after it have to wait. That is what makes "answers that arrived before
//! a deadline count" exact.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::conn::Conn;
use crate::lock;
use crate::protocol::Request;

/// What the clock shows when a run begins: one hour. A player who joins can
/// have waited before, also before this run, and the engine knows no times
/// before zero.
pub const CLOCK_START_MS: u64 = 3_600_000;

/// How long a stopping server goes on with requests at most.
const WORK_OFF: Duration = Duration::from_secs(3);

/// A stopping server is done when nothing came for this time. Requests that a
/// client had sent before may still be on their way through its connection.
const LAST_CALL: Duration = Duration::from_millis(250);

/// Milliseconds on the clock of the run. Never goes back.
#[derive(Debug, Clone)]
pub enum Clock {
    Steady(Instant),
    /// For tests: moves only when told to.
    Manual(Arc<AtomicU64>),
}

impl Clock {
    pub fn steady() -> Self {
        Self::Steady(Instant::now())
    }

    pub fn manual(start_ms: u64) -> Self {
        Self::Manual(Arc::new(AtomicU64::new(start_ms)))
    }

    fn now_ms(&self) -> u64 {
        match self {
            Self::Steady(start) => u64::try_from(start.elapsed().as_millis())
                .unwrap_or(u64::MAX)
                .saturating_add(CLOCK_START_MS),
            Self::Manual(now) => now.load(Ordering::SeqCst),
        }
    }
}

/// One request in line.
pub struct Arrived {
    pub at_ms: u64,
    pub conn: Arc<Conn>,
    pub id: Option<Value>,
    pub request: Request,
    /// The length of its line.
    pub bytes: usize,
}

/// What the engine thread should do next.
pub enum Next {
    Handle(Arrived),
    /// Nobody is in line at this time.
    Quiet(u64),
    Stop,
}

#[derive(Default)]
struct State {
    /// The requests of each connection that has any. The first has its turn.
    lines: VecDeque<VecDeque<Arrived>>,
    /// Set once the server is told to stop: until when it goes on.
    stop_at: Option<Instant>,
    /// The engine thread has ended, or will not come back for more.
    closed: bool,
}

impl State {
    fn push(&mut self, arrived: Arrived) {
        let own = self.lines.iter_mut().find(|line| {
            line.front()
                .is_some_and(|a| Arc::ptr_eq(&a.conn, &arrived.conn))
        });
        match own {
            Some(line) => line.push_back(arrived),
            None => self.lines.push_back(VecDeque::from([arrived])),
        }
    }

    /// Take the request whose turn it is.
    fn take(&mut self, deadline_ms: Option<u64>) -> Option<Arrived> {
        let in_time = |line: &VecDeque<Arrived>| {
            line.front()
                .is_some_and(|a| deadline_ms.is_none_or(|deadline| a.at_ms < deadline))
        };
        let turn = self.lines.iter().position(in_time).unwrap_or(0);
        let mut line = self.lines.remove(turn)?;
        let arrived = line.pop_front();
        if !line.is_empty() {
            self.lines.push_back(line);
        }
        arrived
    }
}

pub struct Inbox {
    clock: Clock,
    state: Mutex<State>,
    changed: Condvar,
}

impl Inbox {
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// Put a request in line. Returns false if the server has stopped and takes
    /// no more. How many one connection may have in line is limited by
    /// [`Conn::begin_request`].
    pub fn push(&self, conn: Arc<Conn>, id: Option<Value>, request: Request, bytes: usize) -> bool {
        let mut state = lock(&self.state);
        if state.closed {
            return false;
        }
        let at_ms = self.clock.now_ms();
        state.push(Arrived {
            at_ms,
            conn,
            id,
            request,
            bytes,
        });
        self.changed.notify_all();
        true
    }

    /// The next request, or the time once `wake_ms` has come and nobody is in
    /// line. Without a time to wake, it sleeps until something happens.
    /// `deadline_ms` is the next one of the engine.
    pub fn next(&self, wake_ms: Option<u64>, deadline_ms: Option<u64>) -> Next {
        let mut state = lock(&self.state);
        let mut last_call = None;
        loop {
            let now = Instant::now();
            if state.stop_at.is_some_and(|at| at <= now) {
                state.closed = true;
                return Next::Stop;
            }
            if let Some(arrived) = state.take(deadline_ms) {
                return Next::Handle(arrived);
            }
            if let Some(stop_at) = state.stop_at {
                let until = *last_call.get_or_insert(stop_at.min(now + LAST_CALL));
                if until <= now {
                    state.closed = true;
                    return Next::Stop;
                }
                state = self.wait(state, Some(until - now));
                continue;
            }
            let now = self.clock.now_ms();
            let left = match wake_ms {
                Some(wake) if wake <= now => return Next::Quiet(now),
                Some(wake) => Some(wake - now),
                None => None,
            };
            let left = match self.clock {
                // Longer waits than an hour are not worth a risk of overflow
                // in the system.
                Clock::Steady(_) => left.map(|ms| Duration::from_millis(ms.min(3_600_000))),
                Clock::Manual(_) => None,
            };
            state = self.wait(state, left);
        }
    }

    fn wait<'a>(
        &self,
        state: MutexGuard<'a, State>,
        time: Option<Duration>,
    ) -> MutexGuard<'a, State> {
        match time {
            Some(time) => {
                let waited = self.changed.wait_timeout(state, time);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
            None => self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner),
        }
    }

    /// Stop the engine thread once it has handled the requests in line and no
    /// more come, but not later than in a few seconds.
    pub fn stop(&self) {
        self.stop_within(WORK_OFF);
    }

    pub fn stop_within(&self, time: Duration) {
        lock(&self.state)
            .stop_at
            .get_or_insert_with(|| Instant::now() + time);
        self.changed.notify_all();
    }

    /// The engine thread has ended, for whatever reason.
    pub fn close(&self) {
        self.stop_within(Duration::ZERO);
        lock(&self.state).closed = true;
    }

    /// Whether the server was told to stop.
    pub fn is_stopping(&self) -> bool {
        lock(&self.state).stop_at.is_some()
    }

    /// Wait until [`Inbox::stop`] is called.
    pub fn wait_for_stop(&self) {
        let mut state = lock(&self.state);
        while state.stop_at.is_none() {
            state = self.wait(state, None);
        }
    }

    /// Move a manual clock. Does nothing to a steady one.
    pub fn set_clock(&self, now_ms: u64) {
        let _state = lock(&self.state);
        if let Clock::Manual(now) = &self.clock {
            now.fetch_max(now_ms, Ordering::SeqCst);
        }
        self.changed.notify_all();
    }
}
