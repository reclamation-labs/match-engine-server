//! S1, S3, S4, C3 and M6, with the real program.

mod common;

use std::io::Read;
use std::process::Output;

use common::{Client, Process, TOKEN, TempFolder, program, write_settings};
use serde_json::json;

fn run(arguments: &[&str], token: Option<&str>) -> (Option<i32>, String, String) {
    let mut command = program();
    command.args(arguments);
    if let Some(token) = token {
        command.env("MATCH_ENGINE_TOKEN", token);
    }
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().unwrap();
    (
        status.code(),
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

#[test]
fn s1_version_and_help() {
    let (code, out, _) = run(&["--version"], None);
    assert_eq!((code, out.trim()), (Some(0), "match-engine-server 0.1.0"));
    let (code, out, _) = run(&["--help"], None);
    assert_eq!(code, Some(0));
    for word in ["--config", "--check", "--version", "--help"] {
        assert!(out.contains(word), "{word}");
    }
}

#[test]
fn s1_a_wrong_command_line_says_what_is_wrong() {
    for (arguments, expected) in [
        (&[][..], "--config FILE is missing"),
        (&["--config"], "--config needs a file"),
        (&["--port", "5"], "--port is not expected"),
        (
            &["--config", "no-such-file.json"],
            "cannot read no-such-file.json",
        ),
    ] {
        let (code, out, error) = run(arguments, Some(TOKEN));
        assert_eq!((code, out.as_str()), (Some(2), ""), "{arguments:?}");
        assert!(error.contains(expected), "{arguments:?}: {error}");
    }
}

#[test]
fn s1_check_reads_everything_and_starts_nothing() {
    let folder = TempFolder::new();
    let config = write_settings(&folder.0, json!({}));
    let config = config.to_str().unwrap();
    let (code, out, _) = run(&["--config", config, "--check"], Some(TOKEN));
    assert_eq!(code, Some(0));
    assert!(out.contains("fine"));
    assert!(!folder.data().exists());

    write_settings(&folder.0, json!({ "places": [] }));
    let (code, _, error) = run(&["--check", "--config", config], Some(TOKEN));
    assert_eq!(code, Some(2));
    assert!(error.contains("places: must have"), "{error}");
}

#[test]
fn c3_without_a_token_nothing_starts() {
    let folder = TempFolder::new();
    let config = write_settings(&folder.0, json!({}));
    for more in [&[][..], &["--check"]] {
        let mut arguments = vec!["--config", config.to_str().unwrap()];
        arguments.extend(more);
        let (code, _, error) = run(&arguments, None);
        assert_eq!(code, Some(2));
        assert!(error.contains("MATCH_ENGINE_TOKEN is not set"), "{error}");
        let (code, _, error) = run(&arguments, Some("weak-secret"));
        assert_eq!(code, Some(2));
        assert!(!error.contains("weak-secret"), "{error}");
    }
    assert!(!folder.data().exists());
}

#[test]
fn m6_only_one_server_can_use_a_data_folder() {
    let folder = TempFolder::new();
    let first = Process::start(&folder, json!({}));
    let config = folder.0.join("settings.json");
    let arguments = ["--config", config.to_str().unwrap()];
    let (code, out, error) = run(&arguments, Some(TOKEN));
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert!(
        error.contains("another server is using the data folder"),
        "{error}"
    );
    // The first one does not mind, and a hard stop gives the folder free.
    first.client().ok(json!({ "do": "ping" }));
    first.kill();
    Process::start(&folder, json!({})).client();
}

/// The message about a cut journal does not promise more than is known.
#[test]
fn m3_a_cut_journal_is_reported_with_the_file_that_has_the_rest() {
    let folder = TempFolder::new();
    Process::start(&folder, json!({})).kill();
    let journal = folder.journal();
    let mut bytes = std::fs::read(&journal).unwrap();
    // Somebody removed the last line feed.
    bytes.pop();
    std::fs::write(&journal, &bytes).unwrap();
    let config = folder.0.join("settings.json");
    let mut command = program();
    command
        .arg("--config")
        .arg(&config)
        .env("MATCH_ENGINE_TOKEN", TOKEN);
    let mut process = Process::spawn(command);
    process.child.kill().unwrap();
    let mut log = String::new();
    let mut stderr = process.child.stderr.take().unwrap();
    stderr.read_to_string(&mut log).unwrap();
    let name = "removed-from-journal-000000000000.jsonl.1";
    assert!(log.contains(name), "{log}");
    assert!(log.contains("copied or restored"), "{log}");
    let kept = std::fs::read(folder.data().join(name)).unwrap();
    assert!(!kept.is_empty() && bytes.ends_with(&kept));
}

#[test]
fn s3_two_starts_in_a_row_have_different_names() {
    let folder = TempFolder::new();
    let mut names = std::collections::BTreeSet::new();
    for number in 1..=5 {
        let process = Process::start(&folder, json!({}));
        assert!(process.run.starts_with(&format!("r{number}-")));
        assert!(names.insert(process.run.clone()));
        process.kill();
    }
}

/// Send the signal that a person or the system would send, and expect a clean
/// end: the last answers arrive, the exit code is 0 and nothing is left over.
#[test]
fn s4_the_stop_signal_ends_it_cleanly() {
    let folder = TempFolder::new();
    let config = write_settings(&folder.0, json!({}));
    for signal in SIGNALS {
        let mut command = program();
        command
            .arg("--config")
            .arg(&config)
            .env("MATCH_ENGINE_TOKEN", TOKEN);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NEW_PROCESS_GROUP, so that the signal reaches only it.
            command.creation_flags(0x0000_0200);
        }
        let mut process = Process::spawn(command);
        let mut client = process.client();
        let mut idle = Client::connect(process.address);
        client.ok(json!({ "do": "ping" }));

        send_signal(process.child.id(), signal);
        assert_eq!(client.read(), None);
        assert_eq!(idle.read(), None);
        let status = process.child.wait().unwrap();
        assert_eq!(status.code(), Some(0), "{signal}");
        let mut log = String::new();
        let mut stderr = process.child.stderr.take().unwrap();
        stderr.read_to_string(&mut log).unwrap();
        assert!(log.ends_with("stopped\n"), "{log}");
        assert!(!log.contains("unfinished"), "{log}");
        assert!(!log.contains(TOKEN), "{log}");
    }
}

#[cfg(unix)]
const SIGNALS: [&str; 2] = ["INT", "TERM"];

#[cfg(unix)]
fn send_signal(process: u32, signal: &str) {
    let status = std::process::Command::new("kill")
        .args(["-s", signal, &process.to_string()])
        .status()
        .unwrap();
    assert!(status.success());
}

/// Windows can send Ctrl+C only to everybody on the console, this test
/// included. Ctrl+Break takes the same way through the program.
#[cfg(windows)]
const SIGNALS: [&str; 1] = ["BREAK"];

#[cfg(windows)]
fn send_signal(process: u32, _: &str) {
    let script = format!(
        "$k = Add-Type -Name K -Namespace N -PassThru -MemberDefinition '[DllImport(\"kernel32.dll\", \
         SetLastError=true)] public static extern bool GenerateConsoleCtrlEvent(uint e, uint g);'; \
         if (-not $k::GenerateConsoleCtrlEvent(1, {process})) {{ exit 1 }}"
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .unwrap();
    assert!(status.success());
}
