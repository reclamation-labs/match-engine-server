//! Puts the parts together: the listener, the connections and the engine
//! thread.

use std::collections::HashMap;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

use crate::conn::{Conn, Line, Lines, Receiver};
use crate::core::{Core, run};
use crate::disk::{Disk, Folder};
use crate::inbox::{Clock, Inbox};
use crate::protocol::{Code, PROTOCOL, Refusal, Request, answer_line, read_hello, read_request};
use crate::settings::Settings;
use crate::store::{Report, Store};
use crate::token::Token;
use crate::view::fields;
use crate::{lock, log};

/// How long a refused client gets to read why, and a stopping server waits for
/// its last answers to go out.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// Clients over the limit that are told so at the same time. More are dropped
/// without a word.
const MAX_REFUSALS: usize = 8;

/// The threads need little; the parser does not nest deeper than 128 levels.
const STACK_BYTES: usize = 512 * 1024;

/// What tests replace.
pub struct Parts {
    pub clock: Clock,
    /// `None` for the data folder of the settings.
    pub disk: Option<Box<dyn Disk>>,
}

impl Default for Parts {
    fn default() -> Self {
        Self {
            clock: Clock::steady(),
            disk: None,
        }
    }
}

struct Shared {
    settings: Arc<Settings>,
    token: Token,
    inbox: Arc<Inbox>,
    run: String,
    connections: Mutex<HashMap<u64, Arc<Conn>>>,
    refusals: AtomicUsize,
}

/// A running server.
pub struct Server {
    address: SocketAddr,
    report: Report,
    shared: Arc<Shared>,
    engine: JoinHandle<Result<(), String>>,
    listener: JoinHandle<()>,
}

impl Server {
    pub fn start(settings: Settings, token: Token, parts: Parts) -> Result<Self, String> {
        // First the address, so that a second start by mistake leaves no trace
        // in the data folder.
        let listener = TcpListener::bind(settings.address)
            .map_err(|e| format!("cannot listen on {}: {e}", settings.address))?;
        let address = listener
            .local_addr()
            .map_err(|e| format!("cannot find the own address: {e}"))?;

        let only_user = lock_folder(&settings.data_folder)?;
        let disk = parts
            .disk
            .unwrap_or_else(|| Box::new(Folder::new(settings.data_folder.clone())));
        let limits = settings.limits;
        let (mut store, report) = Store::open(disk, limits.remember_results, limits.compact_after)
            .map_err(|e| e.to_string())?;
        let run_name = store.begin_run().map_err(|e| e.to_string())?;

        let settings = Arc::new(settings);
        let inbox = Arc::new(Inbox::new(parts.clock));
        let mut core = Core::new(Arc::clone(&settings), store, &run_name, inbox.now_ms())
            .map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            settings,
            token,
            inbox: Arc::clone(&inbox),
            run: run_name,
            connections: Mutex::default(),
            refusals: AtomicUsize::new(0),
        });

        let engine = thread("engine")
            .spawn(move || {
                let _only_user = only_user;
                // Also after a panic nobody must wait for this thread.
                let _stop = StopAtEnd(Arc::clone(&inbox));
                run(&mut core, &inbox).map_err(|e| e.to_string())
            })
            .map_err(|e| format!("cannot start a thread: {e}"))?;
        let accepting = Arc::clone(&shared);
        let listener = thread("listener")
            .stack_size(STACK_BYTES)
            .spawn(move || accept(&listener, &accepting))
            .map_err(|e| {
                shared.inbox.stop();
                format!("cannot start a thread: {e}")
            })?;
        Ok(Self {
            address,
            report,
            shared,
            engine,
            listener,
        })
    }

    /// The address in use, with the real port if the settings said 0.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The name of this run.
    pub fn run_name(&self) -> &str {
        &self.shared.run
    }

    /// What was found in the data folder.
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// Something that can stop the server from another thread.
    pub fn inbox(&self) -> Arc<Inbox> {
        Arc::clone(&self.shared.inbox)
    }

    /// Wait until the server is told to stop or fails, and put everything away.
    pub fn wait(self) -> Result<(), String> {
        self.shared.inbox.wait_for_stop();
        wake_listener(self.address);
        let _ = self.listener.join();
        // It works off what is in line first.
        let result = match self.engine.join() {
            Ok(result) => result,
            Err(_) => Err("the engine thread failed; this is a bug".to_string()),
        };

        let until = Instant::now() + LAST_WORDS;
        let open: Vec<Arc<Conn>> = lock(&self.shared.connections).values().cloned().collect();
        open.iter().for_each(|conn| conn.finish());
        open.iter().for_each(|conn| conn.wait_until_written(until));
        open.iter().for_each(|conn| conn.close());
        result
    }

    /// Stop now. The same as a signal.
    pub fn stop(self) -> Result<(), String> {
        self.shared.inbox.stop();
        self.wait()
    }
}

struct StopAtEnd(Arc<Inbox>);

impl Drop for StopAtEnd {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn thread(name: &str) -> Builder {
    Builder::new().name(name.to_string())
}

/// Create the data folder if needed, and make sure that no other server uses
/// it. The system gives the lock back however this program ends.
fn lock_folder(folder: &Path) -> Result<File, String> {
    let shown = folder.display();
    let is_new = !folder.exists();
    std::fs::create_dir_all(folder).map_err(|e| format!("cannot create {shown}: {e}"))?;
    if is_new {
        // The parent of a plain name is the current folder.
        let parent = match folder.parent() {
            Some(parent) if parent != Path::new("") => parent,
            _ => Path::new("."),
        };
        if let Err(e) = Folder::new(parent.to_path_buf()).sync_folder() {
            log(&format!("cannot flush the folder around {shown}: {e}"));
        }
    }
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join("lock"))
        .map_err(|e| format!("cannot open the lock file in {shown}: {e}"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => {
            Err(format!("another server is using the data folder {shown}"))
        }
        Err(TryLockError::Error(e)) => Err(format!("cannot lock the data folder {shown}: {e}")),
    }
}

/// The listener sleeps until somebody connects, so connect.
fn wake_listener(mut address: SocketAddr) {
    if address.ip().is_unspecified() {
        address.set_ip(match address {
            SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    let _ = TcpStream::connect_timeout(&address, LAST_WORDS);
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>) {
    let mut number = 0;
    loop {
        let accepted = listener.accept();
        if shared.inbox.is_stopping() {
            return;
        }
        match accepted {
            Ok((stream, _)) => {
                number += 1;
                if let Err(e) = admit(number, stream, shared) {
                    log(&format!("connection {number} could not be set up: {e}"));
                }
            }
            Err(e) => {
                // Usually too many open files. Trying again at once would only
                // keep the processor busy.
                log(&format!("cannot accept a connection: {e}"));
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn admit(number: u64, stream: TcpStream, shared: &Arc<Shared>) -> std::io::Result<()> {
    let limits = shared.settings.limits;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_millis(limits.write_ms)))?;
    let mut connections = lock(&shared.connections);
    if connections.len() >= limits.max_connections {
        drop(connections);
        refuse(stream, shared);
        return Ok(());
    }
    let reading = stream.try_clone()?;
    let conn = Arc::new(Conn::new(
        number,
        Some(stream),
        limits.max_outbox_bytes,
        limits.max_waiting_requests,
    ));
    connections.insert(number, Arc::clone(&conn));
    drop(connections);

    let own = Arc::clone(shared);
    let spawned = thread("reader").stack_size(STACK_BYTES).spawn(move || {
        serve(&conn, reading, &own);
        conn.close();
        lock(&own.connections).remove(&number);
    });
    if let Err(e) = spawned {
        lock(&shared.connections).remove(&number);
        return Err(e);
    }
    Ok(())
}

/// Tell a client that there are too many. On a thread of its own, because the
/// listener must not wait for anybody.
fn refuse(mut stream: TcpStream, shared: &Arc<Shared>) {
    let own = Arc::clone(shared);
    if own.refusals.fetch_add(1, Ordering::SeqCst) >= MAX_REFUSALS {
        own.refusals.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let spawned = thread("refusal").stack_size(STACK_BYTES).spawn(move || {
        let refusal = Refusal::new(
            Code::TooManyConnections,
            "the server has as many connections as it allows",
        );
        let written = stream
            .write_all(answer_line(None, Err(refusal)).as_bytes())
            .and_then(|()| stream.shutdown(Shutdown::Write));
        if written.is_ok() {
            let max = own.settings.limits.max_line_bytes;
            Lines::new(Receiver::new(stream, None), max).drain_until(Instant::now() + LAST_WORDS);
        }
        own.refusals.fetch_sub(1, Ordering::SeqCst);
    });
    if spawned.is_err() {
        shared.refusals.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The whole life of one connection, on its reading thread.
fn serve(conn: &Arc<Conn>, stream: TcpStream, shared: &Shared) {
    let writing = Arc::clone(conn);
    let writer = thread("writer")
        .stack_size(STACK_BYTES)
        .spawn(move || writing.write_all_lines());
    let Ok(writer) = writer else {
        log("cannot start a thread for a connection");
        return;
    };
    let receiver = Receiver::new(stream, Some(Arc::clone(conn)));
    let mut lines = Lines::new(receiver, shared.settings.limits.max_line_bytes);
    if greet(conn, &mut lines, shared) {
        let silent = read_requests(conn, &mut lines, shared);
        // A client may close its sending side and still wait for answers.
        conn.wait_for_answers();
        if silent {
            let text = "nothing came for so long; send ping to stay connected";
            conn.send(answer_line(None, Err(Refusal::new(Code::IdleTimeout, text))).into());
        }
        conn.finish();
        if silent {
            lines.drain_until(Instant::now() + LAST_WORDS);
        }
    } else {
        conn.finish();
        lines.drain_until(Instant::now() + LAST_WORDS);
    }
    let _ = writer.join();
}

/// The first message. Returns whether the client may go on.
fn greet(conn: &Conn, lines: &mut Lines<Receiver>, shared: &Shared) -> bool {
    let limits = shared.settings.limits;
    let until = Instant::now() + Duration::from_millis(limits.hello_ms);
    let (id, hello) = match lines.read_line_until(until) {
        Line::End => return false,
        Line::TimedOut => {
            let text = "hello did not come in time";
            (None, Err(Refusal::new(Code::HelloTimeout, text)))
        }
        Line::TooLong => (None, Err(too_long(limits.max_line_bytes))),
        Line::Text(line) => read_hello(&line),
    };
    let answer = hello.and_then(|hello| {
        if shared.token.matches(&hello.token) {
            Ok(fields! {
                "protocol": PROTOCOL,
                "server": crate::VERSION,
                "run": shared.run,
                "now_ms": shared.inbox.now_ms(),
            })
        } else {
            log(&format!("connection {} has a wrong token", conn.number()));
            Err(Refusal::new(Code::BadToken, "the token is wrong"))
        }
    });
    let welcome = answer.is_ok();
    conn.send(answer_line(id, answer).into());
    welcome
}

/// Returns whether the client was silent for too long. Otherwise it hung up, or
/// the server stops.
fn read_requests(conn: &Arc<Conn>, lines: &mut Lines<Receiver>, shared: &Shared) -> bool {
    let limits = shared.settings.limits;
    let idle = Duration::from_millis(limits.idle_ms);
    loop {
        let (bytes, (id, request)) = match lines.read_line_until(Instant::now() + idle) {
            Line::End => return false,
            Line::TimedOut => return true,
            Line::TooLong => {
                let refusal = too_long(limits.max_line_bytes);
                (0, (None, Request::Refused(refusal)))
            }
            Line::Text(line) => (line.len(), read_request(&line)),
        };
        if !conn.begin_request(bytes) {
            return false;
        }
        if !shared.inbox.push(Arc::clone(conn), id, request, bytes) {
            conn.end_request(bytes);
            return false;
        }
    }
}

fn too_long(max: usize) -> Refusal {
    Refusal::new(
        Code::LineTooLong,
        format!("a line may have at most {max} bytes"),
    )
    .with("max_bytes", max)
}
