//! The command line of Match Engine Server.
#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use match_engine_server::server::{Parts, Server};
use match_engine_server::settings::Settings;
use match_engine_server::token::Token;
use match_engine_server::{VERSION, log};

const HELP: &str = "\
Match Engine Server runs matchmaking beside a game zone.

Usage:
  match-engine-server --config FILE           start the server
  match-engine-server --config FILE --check   read the settings and the token,
                                              say what is wrong, start nothing
  match-engine-server --version               show the version
  match-engine-server --help                  show this text

Stop it with Ctrl+C. The settings are explained in docs/settings.md and the
messages in docs/protocol.md.
";

enum Command {
    Help,
    Version,
    Run { config: PathBuf, check: bool },
}

fn command(arguments: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let mut arguments = arguments;
    let mut config = None;
    let mut check = false;
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--help" | "-h") => return Ok(Command::Help),
            Some("--version" | "-V") => return Ok(Command::Version),
            Some("--check") => check = true,
            Some("--config") if config.is_none() => match arguments.next() {
                Some(file) => config = Some(PathBuf::from(file)),
                None => return Err("--config needs a file".to_string()),
            },
            _ => {
                let shown = argument.display();
                return Err(format!("{shown} is not expected here; try --help"));
            }
        }
    }
    match config {
        Some(config) => Ok(Command::Run { config, check }),
        None => Err("--config FILE is missing; try --help".to_string()),
    }
}

/// Print without a panic when nobody reads.
fn say(text: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{}", text.trim_end()).and_then(|()| out.flush());
}

fn main() -> ExitCode {
    let (config, check) = match command(std::env::args_os().skip(1)) {
        Ok(Command::Help) => {
            say(HELP);
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            say(&format!("match-engine-server {VERSION}"));
            return ExitCode::SUCCESS;
        }
        Ok(Command::Run { config, check }) => (config, check),
        Err(problem) => {
            log(&problem);
            return ExitCode::from(2);
        }
    };
    let (settings, token) = match prepare(&config) {
        Ok(ready) => ready,
        Err(problem) => {
            log(&problem);
            return ExitCode::from(2);
        }
    };
    if check {
        say("the settings and the token are fine");
        return ExitCode::SUCCESS;
    }
    match serve(settings, token) {
        Ok(()) => {
            log("stopped");
            ExitCode::SUCCESS
        }
        Err(problem) => {
            log(&format!("stopped: {problem}"));
            ExitCode::FAILURE
        }
    }
}

fn prepare(config: &Path) -> Result<(Settings, Token), String> {
    let settings = Settings::load(config)?;
    let token = Token::load(&settings.token)?;
    Ok((settings, token))
}

fn serve(settings: Settings, token: Token) -> Result<(), String> {
    let is_remote = !settings.address.ip().is_loopback();
    let server = Server::start(settings, token, Parts::default())?;
    let inbox = server.inbox();
    ctrlc::set_handler(move || inbox.stop())
        .map_err(|e| format!("cannot listen for the stop signal: {e}"))?;

    let report = server.report();
    if report.is_new {
        log("the data folder is empty; starting with no ratings");
    } else {
        log(&format!(
            "{} ratings and {} results read",
            report.players, report.results
        ));
    }
    if let Some(ignored) = &report.ignored {
        log(&format!(
            "{} ended in an unfinished record of {} bytes. They are now in {}. A crash leaves \
             this, and then the record was never acknowledged. If this data folder was copied or \
             restored, stop the server and check the copy: results may be missing",
            ignored.file, ignored.bytes, ignored.kept_in
        ));
    }
    if is_remote {
        log("other computers can connect, and the connection is not encrypted");
    }
    say(&format!(
        "listening on {} as run {}",
        server.address(),
        server.run_name()
    ));
    server.wait()
}
