//! One connection: a thread that reads lines, a thread that writes them, and
//! the bounded outbox between the engine thread and the writer.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::lock;

/// Most bytes handed to the system in one write.
const WRITE_BYTES: usize = 65_536;

/// Most bytes of requests in line for one connection, whatever their number.
/// One request may always wait.
const MAX_WAITING_BYTES: usize = 262_144;

#[derive(Default)]
struct State {
    outbox: VecDeque<(Arc<str>, bool)>,
    /// Bytes in the outbox that count toward its limit.
    bytes: usize,
    /// Requests read but not answered.
    waiting: usize,
    /// The length of their lines.
    waiting_bytes: usize,
    /// Nothing is added any more; what is there is still written.
    finishing: bool,
    /// Broken or given up. Nothing is written any more.
    closed: bool,
    /// The writer has written its last line.
    written: bool,
}

/// The engine's side of a connection.
pub struct Conn {
    number: u64,
    max_bytes: usize,
    max_waiting: usize,
    /// `None` in tests without a network.
    stream: Option<TcpStream>,
    state: Mutex<State>,
    changed: Condvar,
}

impl Conn {
    pub fn new(
        number: u64,
        stream: Option<TcpStream>,
        max_bytes: usize,
        max_waiting: usize,
    ) -> Self {
        Self {
            number,
            max_bytes,
            max_waiting,
            stream,
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    /// Put a line in the outbox. Never waits. If the outbox is full already,
    /// the client is not reading and the connection is closed. Returns whether
    /// the connection still takes lines.
    ///
    /// One line may go past the limit, so that a long answer to a client that
    /// does read is not a reason to disconnect it. The memory in use is
    /// therefore at most the limit, one line and the block being written.
    pub fn send(&self, line: Arc<str>) -> bool {
        let mut state = lock(&self.state);
        if state.finishing || state.closed {
            return false;
        }
        if state.bytes >= self.max_bytes {
            drop(state);
            crate::log(&format!(
                "connection {} does not read and is closed",
                self.number
            ));
            self.close();
            return false;
        }
        state.bytes += line.len();
        state.outbox.push_back((line, true));
        self.changed.notify_all();
        true
    }

    /// Put lines in the outbox without counting them. Only for old events,
    /// which are shared with the event log, and only once per connection.
    pub fn send_shared(&self, lines: impl Iterator<Item = Arc<str>>) {
        let mut state = lock(&self.state);
        if !state.finishing && !state.closed {
            state.outbox.extend(lines.map(|line| (line, false)));
            self.changed.notify_all();
        }
    }

    /// Take no more lines, write what is there and hang up.
    pub fn finish(&self) {
        lock(&self.state).finishing = true;
        self.changed.notify_all();
    }

    /// Hang up at once.
    pub fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        state.outbox = VecDeque::new();
        state.bytes = 0;
        drop(state);
        if let Some(stream) = &self.stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.changed.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.state).closed
    }

    /// Whether lines can still be sent.
    pub fn is_open(&self) -> bool {
        let state = lock(&self.state);
        !state.finishing && !state.closed
    }

    /// Count one more request in line, with the length of its line, and wait
    /// while this connection has too many. Returns false if the connection was
    /// closed meanwhile.
    pub fn begin_request(&self, bytes: usize) -> bool {
        let mut state = lock(&self.state);
        while !self.has_room(&state, bytes) && !state.closed && !state.finishing {
            state = self.wait(state);
        }
        state.waiting += 1;
        state.waiting_bytes += bytes;
        !state.closed && !state.finishing
    }

    fn has_room(&self, state: &State, bytes: usize) -> bool {
        state.waiting < self.max_waiting
            && (state.waiting == 0 || state.waiting_bytes + bytes <= MAX_WAITING_BYTES)
    }

    /// A request has been answered.
    pub fn end_request(&self, bytes: usize) {
        let mut state = lock(&self.state);
        state.waiting = state.waiting.saturating_sub(1);
        state.waiting_bytes = state.waiting_bytes.saturating_sub(bytes);
        self.changed.notify_all();
    }

    /// Wait until every request that was read has been answered.
    pub fn wait_for_answers(&self) {
        let mut state = lock(&self.state);
        while state.waiting > 0 && !state.closed && !state.finishing {
            state = self.wait(state);
        }
    }

    fn wait<'a>(
        &self,
        state: std::sync::MutexGuard<'a, State>,
    ) -> std::sync::MutexGuard<'a, State> {
        self.changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The next lines to write as one block, or `None` when all is written.
    fn next_block(&self) -> Option<Vec<u8>> {
        let mut state = lock(&self.state);
        loop {
            if state.closed {
                return None;
            }
            if !state.outbox.is_empty() {
                break;
            }
            if state.finishing {
                return None;
            }
            state = self.wait(state);
        }
        let mut block = Vec::new();
        while let Some((line, counted)) = state.outbox.front() {
            if !block.is_empty() && block.len() + line.len() > WRITE_BYTES {
                break;
            }
            block.extend_from_slice(line.as_bytes());
            if *counted {
                state.bytes -= line.len();
            }
            state.outbox.pop_front();
        }
        Some(block)
    }

    /// Wait until the writing thread is done, but not longer than `until`.
    pub fn wait_until_written(&self, until: Instant) {
        let mut state = lock(&self.state);
        while !state.written {
            let time = until.saturating_duration_since(Instant::now());
            if time.is_zero() {
                return;
            }
            state = match self.changed.wait_timeout(state, time) {
                Ok((state, _)) => state,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }

    /// The whole work of the writing thread.
    pub fn write_all_lines(&self) {
        self.write_lines();
        lock(&self.state).written = true;
        self.changed.notify_all();
    }

    fn write_lines(&self) {
        let Some(mut stream) = self.stream.as_ref() else {
            return;
        };
        while let Some(block) = self.next_block() {
            if stream.write_all(&block).is_err() {
                self.close();
                return;
            }
        }
        let _ = stream.shutdown(Shutdown::Write);
    }

    /// Whether every request has been answered.
    #[cfg(test)]
    pub fn is_answered(&self) -> bool {
        lock(&self.state).waiting == 0
    }

    /// Everything in the outbox, for tests without a network.
    #[cfg(test)]
    pub fn take_lines(&self) -> Vec<String> {
        let mut state = lock(&self.state);
        state.bytes = 0;
        let lines = std::mem::take(&mut state.outbox);
        lines
            .into_iter()
            .map(|(line, _)| line.to_string())
            .collect()
    }
}

/// What came from the client.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(Vec<u8>),
    /// The line is longer than allowed. The rest of it is skipped.
    TooLong,
    /// The time to wait is over.
    TimedOut,
    /// The client hung up. An unfinished last line is not a message.
    End,
}

/// How often a reading thread looks whether its connection has been closed.
const LOOK_AROUND: Duration = Duration::from_secs(1);

/// The receiving side of a connection.
///
/// Closing a connection does not wake a thread that is reading from it on
/// every system; Windows is one where it does not. So no read waits for long.
/// A read that is interrupted by its time limit may lose data there, which is
/// why the wait is a look at the next byte that leaves it in place.
pub struct Receiver {
    stream: TcpStream,
    /// Reading ends when this is closed.
    conn: Option<Arc<Conn>>,
    /// Reading fails after this time.
    until: Option<Instant>,
    limit: Option<Duration>,
}

impl Receiver {
    pub fn new(stream: TcpStream, conn: Option<Arc<Conn>>) -> Self {
        Self {
            stream,
            conn,
            until: None,
            limit: None,
        }
    }
}

impl Read for Receiver {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.conn.as_ref().is_some_and(|conn| conn.is_closed()) {
                return Ok(0);
            }
            let mut wait = LOOK_AROUND;
            if let Some(until) = self.until {
                wait = wait.min(until.saturating_duration_since(Instant::now()));
                if wait.is_zero() {
                    return Err(ErrorKind::TimedOut.into());
                }
            }
            if self.limit != Some(wait) {
                self.stream.set_read_timeout(Some(wait))?;
                self.limit = Some(wait);
            }
            match self.stream.peek(&mut [0]) {
                Ok(0) => return Ok(0),
                Ok(_) => return self.stream.read(buffer),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// Splits a stream into lines without ever holding more than one line.
pub struct Lines<R> {
    source: R,
    max: usize,
    chunk: Box<[u8]>,
    at: usize,
    filled: usize,
    line: Vec<u8>,
    skipping: bool,
}

impl<R: Read> Lines<R> {
    pub fn new(source: R, max: usize) -> Self {
        Self {
            source,
            max,
            chunk: vec![0; 8192].into_boxed_slice(),
            at: 0,
            filled: 0,
            line: Vec::new(),
            skipping: false,
        }
    }

    pub fn read_line(&mut self) -> Line {
        loop {
            if self.at == self.filled {
                self.at = 0;
                self.filled = 0;
                match self.source.read(&mut self.chunk) {
                    Ok(0) => return Line::End,
                    Ok(count) => self.filled = count,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::TimedOut => return Line::TimedOut,
                    Err(_) => return Line::End,
                }
            }
            let rest = &self.chunk[self.at..self.filled];
            let end = rest.iter().position(|&b| b == b'\n');
            let part = &rest[..end.unwrap_or(rest.len())];
            self.at += part.len() + usize::from(end.is_some());
            if self.skipping {
                self.skipping = end.is_none();
                continue;
            }
            if self.line.len() + part.len() > self.max {
                self.line = Vec::new();
                self.skipping = end.is_none();
                return Line::TooLong;
            }
            self.line.extend_from_slice(part);
            if end.is_some() {
                let line = std::mem::take(&mut self.line);
                // An empty line is not a message, only a pressed key.
                if !line.iter().all(u8::is_ascii_whitespace) {
                    return Line::Text(line);
                }
            }
        }
    }
}

impl Lines<Receiver> {
    /// The next line, if it is complete before the deadline.
    pub fn read_line_until(&mut self, until: Instant) -> Line {
        self.source.until = Some(until);
        let line = self.read_line();
        self.source.until = None;
        line
    }

    /// Read and throw away, until the client hangs up or the deadline comes.
    /// Closing with unread data would make the system drop the last answer.
    pub fn drain_until(&mut self, until: Instant) {
        while !matches!(self.read_line_until(until), Line::End | Line::TimedOut) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives its data in pieces of the given size.
    struct Pieces<'a>(&'a [u8], usize);

    impl Read for Pieces<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = self.0.len().min(self.1).min(buffer.len());
            buffer[..count].copy_from_slice(&self.0[..count]);
            self.0 = &self.0[count..];
            Ok(count)
        }
    }

    #[test]
    fn c6_lines_are_split_and_limited_however_they_arrive() {
        let input = b"one\r\n\n  \n12345678\n123456789\nafter\nunfinished";
        for size in 1..=input.len() {
            let mut lines = Lines::new(Pieces(input, size), 8);
            assert_eq!(lines.read_line(), Line::Text(b"one\r".to_vec()));
            assert_eq!(lines.read_line(), Line::Text(b"12345678".to_vec()));
            assert_eq!(lines.read_line(), Line::TooLong);
            assert_eq!(lines.read_line(), Line::Text(b"after".to_vec()));
            assert_eq!(lines.read_line(), Line::TooLong);
            assert_eq!(lines.read_line(), Line::End);
        }
    }

    #[test]
    fn c6_an_endless_line_does_not_grow_the_memory() {
        let input = vec![b'x'; 1_000_000];
        let mut lines = Lines::new(Pieces(&input, 8192), 100);
        assert_eq!(lines.read_line(), Line::TooLong);
        assert_eq!(lines.read_line(), Line::End);
        assert!(lines.line.capacity() <= 200);
    }

    #[test]
    fn c6_long_requests_wait_in_smaller_numbers() {
        let conn = Conn::new(1, None, 1000, 100);
        let has_room = |bytes| conn.has_room(&lock(&conn.state), bytes);
        // One alone may be as long as it likes.
        assert!(has_room(MAX_WAITING_BYTES * 2));
        for _ in 0..4 {
            assert!(conn.begin_request(MAX_WAITING_BYTES / 4));
        }
        assert!(!has_room(1));
        conn.end_request(MAX_WAITING_BYTES / 4);
        assert!(has_room(MAX_WAITING_BYTES / 4));
        assert!(!has_room(MAX_WAITING_BYTES / 4 + 1));
    }

    #[test]
    fn c7_a_full_outbox_closes_the_connection_and_frees_it() {
        let conn = Conn::new(1, None, 1000, 1);
        let line: Arc<str> = "x".repeat(100).into();
        let mut sent = 0;
        while conn.send(line.clone()) {
            sent += 1;
            assert!(lock(&conn.state).bytes < 1000 + 100);
        }
        assert_eq!(sent, 10);
        assert!(!conn.is_open());
        assert!(conn.take_lines().is_empty());
        assert!(!conn.send(line));
    }

    #[test]
    fn c7_a_client_that_reads_can_get_one_long_answer() {
        let conn = Conn::new(1, None, 1000, 1);
        assert!(conn.send("short".into()));
        assert!(conn.send("x".repeat(5000).into()));
        assert_eq!(conn.next_block().map(|b| b.len()), Some(5005));
        assert!(conn.send("next".into()));
    }
}
