//! What the tests over a real connection share.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use match_engine_server::disk::Disk;
use match_engine_server::inbox::{CLOCK_START_MS, Clock};
use match_engine_server::server::{Parts, Server};
use match_engine_server::settings::Settings;
use match_engine_server::token::Token;
use serde_json::{Value, json};

pub const TOKEN: &str = "a-token-only-for-tests";

/// Long enough for any computer. A test that needs it has failed.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// A folder of its own, removed at the end.
pub struct TempFolder(pub PathBuf);

impl TempFolder {
    pub fn new() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::SeqCst);
        let name = format!("match-engine-server-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    /// The newest journal.
    pub fn journal(&self) -> PathBuf {
        let mut journals: Vec<PathBuf> = std::fs::read_dir(self.data())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains("journal-"))
            .collect();
        journals.sort();
        journals.pop().unwrap()
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Settings with a duel and a 4v4, two places and a port of the system's
/// choice. `changes` replaces or adds fields.
pub fn settings(changes: Value) -> Value {
    let mut settings = json!({
        "address": "127.0.0.1:0",
        "token": { "env": "MATCH_ENGINE_TOKEN" },
        "data_folder": "data",
        "formats": [
            { "name": "duel", "sides": 2, "players": 1, "rating": "elo" },
            { "name": "4v4", "sides": 2, "players": 4, "rating": "elo" },
        ],
        "places": [
            { "server": "zone", "arena": "one", "slot": "1" },
            { "server": "zone", "arena": "two", "slot": "1" },
        ],
    });
    for (field, value) in changes.as_object().unwrap() {
        settings[field] = value.clone();
    }
    settings
}

/// A server inside the test.
pub struct Local {
    pub server: Option<Server>,
    pub address: SocketAddr,
    pub run: String,
}

impl Local {
    pub fn start(folder: &TempFolder, changes: Value) -> Self {
        Self::start_with(folder, changes, Parts::default()).unwrap()
    }

    /// With a clock that moves only by [`Local::set_clock`].
    pub fn start_manual(folder: &TempFolder, changes: Value) -> Self {
        let parts = Parts {
            clock: Clock::manual(CLOCK_START_MS),
            disk: None,
        };
        Self::start_with(folder, changes, parts).unwrap()
    }

    pub fn start_with_disk(folder: &TempFolder, changes: Value, disk: Box<dyn Disk>) -> Self {
        let parts = Parts {
            clock: Clock::manual(CLOCK_START_MS),
            disk: Some(disk),
        };
        Self::start_with(folder, changes, parts).unwrap()
    }

    pub fn start_with(folder: &TempFolder, changes: Value, parts: Parts) -> Result<Self, String> {
        let text = settings(changes).to_string();
        let settings = Settings::parse(&text, &folder.0).map_err(|e| e.to_string())?;
        let server = Server::start(settings, Token::new(TOKEN)?, parts)?;
        Ok(Self {
            address: server.address(),
            run: server.run_name().to_string(),
            server: Some(server),
        })
    }

    /// Counted from the start of the run.
    pub fn set_clock(&self, passed_ms: u64) {
        let inbox = self.server.as_ref().unwrap().inbox();
        inbox.set_clock(CLOCK_START_MS + passed_ms);
    }

    pub fn client(&self) -> Client {
        Client::greeted(self.address)
    }

    pub fn stop(mut self) -> Result<(), String> {
        self.server.take().unwrap().stop()
    }

    /// Wait until the server stops by itself.
    pub fn wait(mut self) -> Result<(), String> {
        self.server.take().unwrap().wait()
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            let _ = server.stop();
        }
    }
}

/// The real program in a process of its own.
pub struct Process {
    pub child: Child,
    pub address: SocketAddr,
    pub run: String,
    pub stdout: BufReader<std::process::ChildStdout>,
}

pub fn program() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_match-engine-server"));
    command
        .env_remove("MATCH_ENGINE_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub fn write_settings(folder: &Path, changes: Value) -> PathBuf {
    let path = folder.join("settings.json");
    std::fs::write(&path, settings(changes).to_string()).unwrap();
    path
}

impl Process {
    pub fn start(folder: &TempFolder, changes: Value) -> Self {
        let config = write_settings(&folder.0, changes);
        let mut command = program();
        command
            .arg("--config")
            .arg(config)
            .env("MATCH_ENGINE_TOKEN", TOKEN)
            .stderr(Stdio::null());
        Self::spawn(command)
    }

    pub fn spawn(mut command: Command) -> Self {
        let mut child = command.spawn().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        // "listening on 127.0.0.1:1234 as run r1-..."
        let words: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(words.len(), 6, "the server said: {line:?}");
        Self {
            address: words[2].parse().unwrap(),
            run: words[5].to_string(),
            child,
            stdout,
        }
    }

    pub fn client(&self) -> Client {
        Client::greeted(self.address)
    }

    /// Stop it as hard as the system can.
    pub fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One connection. Reads never wait longer than [`PATIENCE`].
pub struct Client {
    pub stream: TcpStream,
    reader: BufReader<TcpStream>,
    /// Events read while waiting for an answer.
    pub events: Vec<Value>,
}

impl Client {
    pub fn connect(address: SocketAddr) -> Self {
        let stream = TcpStream::connect(address).unwrap();
        stream.set_nodelay(true).unwrap();
        let mut client = Self {
            reader: BufReader::new(stream.try_clone().unwrap()),
            stream,
            events: Vec::new(),
        };
        client.set_patience(Some(PATIENCE)).unwrap();
        client
    }

    pub fn greeted(address: SocketAddr) -> Self {
        let mut client = Self::connect(address);
        let answer = client.ask(json!({ "do": "hello", "protocol": 1, "token": TOKEN }));
        assert_eq!(answer["ok"], json!(true), "{answer}");
        client
    }

    pub fn send(&mut self, message: Value) {
        self.send_bytes(format!("{message}\n").as_bytes());
    }

    pub fn send_bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).unwrap();
    }

    /// On the socket that reads: on Windows its clone has its own time limit.
    pub fn set_patience(&mut self, patience: Option<Duration>) -> std::io::Result<()> {
        self.reader.get_ref().set_read_timeout(patience)
    }

    /// The next line, or `None` when the server hung up. It may hang up in the
    /// middle of a line, which is then not a message.
    pub fn read_text(&mut self) -> Option<String> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(_) if !line.ends_with('\n') => None,
            Ok(_) => Some(line.trim_end().to_string()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                panic!("the server did not answer")
            }
            Err(_) => None,
        }
    }

    pub fn read(&mut self) -> Option<Value> {
        self.read_text()
            .map(|line| serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}")))
    }

    /// The next answer. Events on the way are kept.
    pub fn answer(&mut self) -> Value {
        loop {
            let message = self.read().expect("the server hung up");
            if message.get("event").is_none() {
                return message;
            }
            self.events.push(message);
        }
    }

    pub fn ask(&mut self, message: Value) -> Value {
        self.send(message);
        self.answer()
    }

    /// Ask, and expect it to work.
    pub fn ok(&mut self, message: Value) -> Value {
        let answer = self.ask(message.clone());
        assert_eq!(answer["ok"], json!(true), "{message} got {answer}");
        answer
    }

    /// Ask, and expect a refusal with this code.
    pub fn refused(&mut self, message: Value, code: &str) -> Value {
        let answer = self.ask(message.clone());
        assert_eq!(answer["error"]["code"], json!(code), "{message}: {answer}");
        assert_eq!(answer["ok"], json!(false));
        assert!(!answer["error"]["text"].as_str().unwrap().is_empty());
        answer
    }

    /// The next event with this name. Others before it are dropped.
    pub fn event(&mut self, name: &str) -> Value {
        while !self.events.is_empty() {
            let event = self.events.remove(0);
            if event["event"] == json!(name) {
                return event;
            }
        }
        loop {
            let message = self.read().expect("the server hung up");
            if message["event"] == json!(name) {
                return message;
            }
            assert!(message.get("event").is_some(), "unexpected {message}");
        }
    }

    /// Tell the server that nothing more is coming, but keep reading.
    pub fn end(&mut self) {
        self.stream.shutdown(Shutdown::Write).unwrap();
    }

    pub fn join(&mut self, player: &str, format: &str) -> Value {
        self.ok(json!({ "do": "join", "player": player, "formats": [format] }))
    }

    pub fn accept_all(&mut self, formed: &Value) {
        for player in players_of(formed) {
            self.ok(json!({
                "do": "answer", "match": formed["match"], "player": player, "answer": "accept"
            }));
        }
    }

    /// Bring two players who are not queued into a started duel. The client
    /// must be subscribed.
    pub fn play_duel(&mut self, a: &str, b: &str) -> Value {
        self.join(a, "duel");
        self.join(b, "duel");
        let formed = self.event("match_formed");
        self.accept_all(&formed);
        self.ok(json!({ "do": "start", "match": formed["match"] }));
        formed["match"].clone()
    }
}

pub fn players_of(record: &Value) -> Vec<String> {
    record["sides"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|side| side.as_array().unwrap())
        .map(|p| p["player"].as_str().unwrap().to_string())
        .collect()
}

/// A small generator of repeatable random numbers (xorshift).
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }
}
