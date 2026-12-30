//! X1 and X4: the example clients and the measuring tool against the real
//! program.
//!
//! They need Python, Node and .NET 10, so they run only when asked for:
//! `cargo test --test example_clients -- --ignored`.

mod common;

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};

use common::{Process, Random, TOKEN, TempFolder, program};
use serde_json::{Value, json};

/// The settings that the README tells people to use.
fn start(folder: &TempFolder, port: u16) -> Process {
    let example = include_str!("../examples/settings.json");
    let mut settings: Value = serde_json::from_str(example).unwrap();
    settings["address"] = json!(format!("127.0.0.1:{port}"));
    let path = folder.0.join("settings.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    let mut command = program();
    command
        .arg("--config")
        .arg(path)
        .env("MATCH_ENGINE_TOKEN", TOKEN)
        .stderr(Stdio::null());
    Process::spawn(command)
}

fn client(program: &str, arguments: &[&str], file: &str, address: &str) -> Command {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples/clients")
        .join(file);
    let mut command = Command::new(program);
    command
        .args(arguments)
        .arg(file)
        .arg(address)
        .env("MATCH_ENGINE_TOKEN", TOKEN)
        .stdout(Stdio::piped());
    command
}

fn python() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
}

fn plays_a_duel(program: &str, arguments: &[&str], file: &str, player: &str) {
    let folder = TempFolder::new();
    let process = start(&folder, 0);
    let address = process.address.to_string();
    for ratings in ["1500 -> 1516", "1516 -> 1531"] {
        let output = client(program, arguments, file, &address).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{text}");
        assert!(text.contains(&format!("{player} {ratings}")), "{text}");
    }
}

#[test]
#[ignore = "needs Python"]
fn x1_python_plays_a_duel() {
    plays_a_duel(python(), &[], "python/duel.py", "python-a");
}

#[test]
#[ignore = "needs Node"]
fn x1_javascript_plays_a_duel() {
    plays_a_duel("node", &[], "javascript/duel.mjs", "node-a");
}

#[test]
#[ignore = "needs .NET 10"]
fn x1_csharp_plays_a_duel() {
    plays_a_duel("dotnet", &["run"], "csharp/Duel.cs", "csharp-a");
}

/// The evening goes on although the server is killed in the middle of it.
#[test]
#[ignore = "needs Python"]
fn x1_an_evening_of_4v4_survives_a_killed_server() {
    let folder = TempFolder::new();
    let first = start(&folder, 0);
    let address = first.address.to_string();
    let mut command = client(python(), &["-u"], "python/evening.py", &address);
    let evening = command.arg("1500").spawn().unwrap();
    // Somewhere in the middle.
    let mut watcher = first.client();
    watcher.ok(json!({ "do": "subscribe" }));
    for _ in 0..100 {
        watcher.event("place_cleared");
    }
    let port = first.address.port();
    first.kill();
    let second = start(&folder, port);
    let output = evening.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    assert!(text.contains("the connection is lost"), "{text}");
    assert!(text.contains("1500 matches counted"), "{text}");
    assert_eq!(text.matches("connected to run").count(), 2, "{text}");
    let top = second.client().ok(json!({ "do": "top", "format": "4v4" }));
    assert_eq!(top["players"].as_array().unwrap().len(), 10);
}

/// Something between the client and the server that cuts the connection after
/// so many bytes to the client, and leaves it alone after the last cut.
fn shaky_line(server: SocketAddr, cuts: Vec<usize>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for left in cuts.into_iter().chain([usize::MAX]) {
            let (mut client, _) = listener.accept().unwrap();
            let mut server = TcpStream::connect(server).unwrap();
            let mut from_client = client.try_clone().unwrap();
            let mut to_server = server.try_clone().unwrap();
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from_client, &mut to_server);
                let _ = to_server.shutdown(Shutdown::Both);
            });
            let mut left = left;
            let mut buffer = [0; 4096];
            while left > 0 {
                let most = left.min(buffer.len());
                match server.read(&mut buffer[..most]) {
                    Ok(count) if count > 0 && client.write_all(&buffer[..count]).is_ok() => {
                        left -= count;
                    }
                    _ => break,
                }
            }
            let _ = client.shutdown(Shutdown::Both);
            let _ = server.shutdown(Shutdown::Both);
        }
    });
    address
}

/// The connection is lost again and again, in the middle of lines too, while
/// the server runs on. No result is lost or counted twice, and at the end
/// nobody waits and no place is taken.
#[test]
#[ignore = "needs Python"]
fn x1_an_evening_of_4v4_survives_lost_connections() {
    let folder = TempFolder::new();
    let process = start(&folder, 0);
    let mut watcher = process.client();
    watcher.ok(json!({ "do": "subscribe" }));
    let mut random = Random(4_4444);
    // The first ones are cut while the client is still saying hello.
    let mut cuts = vec![1, 60, 150, 700];
    cuts.extend((0..40).map(|_| 200 + random.below(30_000)));
    let lost = cuts.len();
    let address = shaky_line(process.address, cuts).to_string();
    let mut command = client(python(), &["-u"], "python/evening.py", &address);
    let evening = command.arg("300").spawn().unwrap();
    let mut settled = 0;
    while settled < 300 {
        let ended = watcher.event("match_ended");
        settled += usize::from(ended["reason"] == json!("settled"));
    }
    let output = evening.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    assert_eq!(
        text.matches("the connection is lost").count(),
        lost,
        "{text}"
    );
    assert_eq!(text.matches("connected to run").count(), 1, "{text}");
    assert!(
        text.contains("300 matches counted, 0 lost with their run"),
        "{text}"
    );
    let state = watcher.ok(json!({ "do": "matches" }));
    assert_eq!(state["matches"], json!([]));
    assert_eq!(state["to_clear"], json!([]));
    assert_eq!(watcher.ok(json!({ "do": "queue" }))["groups"], json!([]));
    let more = |e: &Value| e["reason"] == json!("settled");
    assert!(!watcher.events.iter().any(more), "one match too many");
}

#[test]
#[ignore = "needs Python"]
fn x4_the_measuring_tool_works() {
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/measure.py");
    let output = Command::new(python())
        .arg(tool)
        .args([env!("CARGO_BIN_EXE_match-engine-server"), "--quick"])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}{errors}");
    for line in [
        "idle for",
        "answer to result",
        "one search",
        "are compacted",
    ] {
        assert!(text.contains(line), "{text}");
    }
}
