//! Runs every example of docs/protocol.md and the README against a server.

mod common;

use common::{Client, Local, TOKEN, TempFolder};
use match_engine_server::protocol::Code;
use serde_json::{Value, json};

const DOCUMENT: &str = include_str!("../docs/protocol.md");
const README: &str = include_str!("../README.md");
const SETTINGS: &str = include_str!("../examples/settings.json");
const SETTINGS_MMR: &str = include_str!("../examples/settings-mmr.json");

/// Codes that no example shows, because they need a broken disk, a fault of
/// the server or 1,024 groups. Other tests cover the first and the last.
const NOT_SHOWN: [Code; 3] = [Code::Internal, Code::QueueFull, Code::StorageFailed];

struct Session {
    file: &'static str,
    /// Where it starts in the file.
    line: usize,
    limits: Value,
    /// With the settings that have an MMR.
    is_mmr: bool,
    lines: Vec<String>,
}

fn sessions(file: &'static str, text: &str) -> Vec<Session> {
    let mut sessions: Vec<Session> = Vec::new();
    let mut inside = false;
    for (at, line) in text.lines().enumerate() {
        if let Some(limits) = line.strip_prefix("```session") {
            let is_mmr = limits.trim() == "mmr";
            let limits = match limits.trim() {
                "" | "mmr" => serde_json::json!({}),
                limits => serde_json::from_str(limits).unwrap(),
            };
            sessions.push(Session {
                file,
                line: at + 1,
                limits,
                is_mmr,
                lines: Vec::new(),
            });
            inside = true;
        } else if line == "```" {
            inside = false;
        } else if inside {
            sessions.last_mut().unwrap().lines.push(line.to_string());
        }
    }
    sessions
}

/// The server and its clients in one example.
struct Stage {
    folder: TempFolder,
    changes: Value,
    /// `None` only while it starts again.
    server: Option<Local>,
    clients: Vec<Client>,
    clock: u64,
    /// The real names of the runs, which the document does not know.
    runs: Vec<String>,
}

impl Stage {
    fn new(limits: &Value, is_mmr: bool) -> Self {
        let settings = if is_mmr { SETTINGS_MMR } else { SETTINGS };
        let mut changes: Value = serde_json::from_str(settings).unwrap();
        changes["address"] = "127.0.0.1:0".into();
        changes["data_folder"] = "data".into();
        changes["limits"] = limits.clone();
        let mut stage = Self {
            folder: TempFolder::new(),
            changes,
            server: None,
            clients: Vec::new(),
            clock: 0,
            runs: Vec::new(),
        };
        stage.start();
        stage
    }

    fn start(&mut self) {
        self.clients.clear();
        if let Some(server) = self.server.take() {
            server.stop().unwrap();
        }
        let server = Local::start_manual(&self.folder, self.changes.clone());
        self.clock = 0;
        self.runs.push(server.run.clone());
        self.clients.push(Client::connect(server.address));
        self.server = Some(server);
    }

    fn server(&self) -> &Local {
        self.server.as_ref().unwrap()
    }

    fn client(&mut self) -> &mut Client {
        self.clients.last_mut().unwrap()
    }

    fn to_real(&self, line: &str) -> String {
        let mut line = line.replace("change-me-0123456789", TOKEN);
        for (at, run) in self.runs.iter().enumerate() {
            line = line.replace(&format!("r{}-0123456789abcdef", at + 1), run);
        }
        line
    }

    fn to_document(&self, line: &str) -> String {
        let mut line = line.to_string();
        for (at, run) in self.runs.iter().enumerate() {
            line = line.replace(run, &format!("r{}-0123456789abcdef", at + 1));
        }
        line
    }

    fn act(&mut self, action: &str) {
        let words: Vec<&str> = action.trim_matches(['(', ')']).split(' ').collect();
        match words[..] {
            [ms, "ms", "pass"] => {
                self.clock += ms.parse::<u64>().unwrap();
                self.server().set_clock(self.clock);
            }
            ["the", "match", "is", "formed"] => {
                let mut other = self.server().client();
                while other.ok(json!({ "do": "matches" }))["matches"] == json!([]) {}
            }
            ["the", "client", "connects", "again"] => {
                self.clients = vec![Client::connect(self.server().address)];
            }
            ["another", "client", "connects"] => {
                let client = Client::connect(self.server().address);
                self.clients.push(client);
            }
            ["the", "server", "starts", "again"] => self.start(),
            ["a", "line", "with", "the", "byte", "FF"] => self.client().send_bytes(b"\xFF\n"),
            ["a", "line", "of", count, "bytes"] => {
                let mut line = vec![b'x'; count.parse().unwrap()];
                line.push(b'\n');
                self.client().send_bytes(&line);
            }
            _ => panic!("unknown action {action}"),
        }
    }
}

#[test]
fn c1_every_example_in_the_document_is_true() {
    let mut all = sessions("docs/protocol.md", DOCUMENT);
    assert!(all.len() > 10);
    all.extend(sessions("README.md", README));
    assert!(all.last().unwrap().file == "README.md");
    for session in all {
        let mut stage = Stage::new(&session.limits, session.is_mmr);
        for (at, line) in session.lines.iter().enumerate() {
            let place = format!("{}, line {}", session.file, session.line + at + 1);
            if let Some(request) = line.strip_prefix("> ") {
                let request = stage.to_real(request);
                stage.client().send_bytes(format!("{request}\n").as_bytes());
            } else if let Some(expected) = line.strip_prefix("< ") {
                let given = stage.client().read_text();
                let given = given.unwrap_or_else(|| panic!("{place}: the server hung up"));
                assert_eq!(stage.to_document(&given), expected, "{place}");
            } else {
                stage.act(line);
            }
        }
        // Nothing more came than the document shows.
        for client in &mut stage.clients {
            client.end();
            assert_eq!(client.read_text(), None, "after line {}", session.line);
        }
    }
}

#[test]
fn c5_every_code_is_in_the_document_and_almost_all_are_shown() {
    let all: String = sessions("", DOCUMENT)
        .iter()
        .flat_map(|s| s.lines.clone())
        .collect();
    for code in Code::ALL {
        let name = code.name();
        assert!(
            DOCUMENT.contains(&format!("| `{name}` | ")),
            "{name} is not in the table"
        );
        assert_ne!(
            all.contains(&format!("\"code\":\"{name}\"")),
            NOT_SHOWN.contains(code),
            "{name}"
        );
    }
}
