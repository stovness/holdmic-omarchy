//! HoldMic: push-to-talk microphone mute for Linux.

mod audio;
mod autostart;
mod config;
mod cue;
mod engine;
mod icons;
mod input;
mod ipc;
mod keys;
mod level;
mod meter;
mod state;
mod tray;
mod ui;
mod windowmode;

use std::sync::mpsc;

use config::{Config, LoadOutcome, APP_NAME};
use engine::{EngineHandle, Msg, UiEvent, APP_VERSION};

const USAGE: &str = "\
HoldMic: keep the microphone muted, live only while you hold a key.

Usage:
  holdmic                 Open the window
  holdmic --background    Start hidden in the tray (used by autostart)
  holdmic --headless      Run without a window, print status JSON lines
  holdmic autostart on|off  Enable or disable starting at login
  holdmic ctl <command>   Talk to a running instance

Commands:
  status      Print the current state as one JSON object
  watch       Print a JSON line on every change and keep running
  enable      Turn push-to-talk on (mic muted unless the key is held)
  disable     Turn push-to-talk off (mic stays live)
  toggle      Flip push-to-talk
  show        Open the window of the running instance
  quit        Quit the running instance

Keys and mouse buttons are read straight from /dev/input, so side buttons
work everywhere and the key keeps working in other apps. Your user must be
in the input group to read them.

Options:
  -h, --help       Print this help and exit
  -V, --version    Print the version and exit
";

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Handle the informational flags before anything else starts: no threads,
    // no GTK, no D-Bus, no config file.
    for arg in &args {
        match arg.as_str() {
            "-h" | "--help" | "help" => {
                print!("{USAGE}");
                return 0;
            }
            "-V" | "--version" | "version" => {
                println!("{APP_NAME} {APP_VERSION}");
                return 0;
            }
            _ => {}
        }
    }

    if let Some(pos) = args.iter().position(|a| a == "ctl") {
        let rest: Vec<&str> = args[pos + 1..].iter().map(String::as_str).collect();
        return ipc::run_ctl(&rest);
    }

    if let Some(pos) = args.iter().position(|a| a == "autostart") {
        let rest: Vec<&str> = args[pos + 1..].iter().map(String::as_str).collect();
        return autostart_command(&rest);
    }

    let background = args.iter().any(|a| a == "--background");
    let headless = args.iter().any(|a| a == "--headless");
    let unknown: Vec<&String> = args
        .iter()
        .filter(|a| !matches!(a.as_str(), "--background" | "--headless"))
        .collect();
    if let Some(arg) = unknown.first() {
        eprintln!("unknown argument: {arg}");
        eprintln!("try: holdmic --help");
        return 2;
    }

    let (cfg, _) = load_config();
    if headless {
        run_headless(cfg)
    } else {
        let start_hidden = background || cfg.start_hidden;
        ui::run(cfg, start_hidden)
    }
}

/// `holdmic autostart on|off`: set the config flag and apply it.
fn autostart_command(args: &[&str]) -> i32 {
    let enabled = match parse_autostart(args) {
        Ok(enabled) => enabled,
        Err(problem) => {
            eprintln!("{problem}");
            eprintln!("usage: holdmic autostart on|off");
            return 2;
        }
    };

    let (mut cfg, _) = load_config();
    cfg.start_at_login = enabled;
    if let Err(err) = config::save(&cfg) {
        eprintln!("cannot save the config: {err}");
        return 1;
    }
    if let Some(problem) = autostart::apply(enabled) {
        eprintln!("{problem}");
        return 1;
    }

    if !enabled {
        println!("Autostart off.");
        return 0;
    }
    if config::autostart_path().exists() {
        println!("Autostart on: XDG autostart entry.");
    } else {
        println!("Autostart on: systemd user unit.");
    }
    0
}

/// Parse the argument after `autostart`; `on`/`off`, case-insensitive.
fn parse_autostart(args: &[&str]) -> Result<bool, String> {
    match args {
        [value] => match value.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" | "1" => Ok(true),
            "off" | "false" | "no" | "0" => Ok(false),
            other => Err(format!("expected on or off, got {other}")),
        },
        [] => Err("missing on or off".to_string()),
        _ => Err("too many arguments".to_string()),
    }
}

fn load_config() -> (Config, LoadOutcome) {
    let (cfg, outcome) = config::load();
    match &outcome {
        LoadOutcome::Created => {
            if let Err(err) = config::save(&cfg) {
                eprintln!("cannot write {}: {err}", config::config_path().display());
            }
        }
        LoadOutcome::Recovered(problem) => {
            eprintln!("config problem, using defaults: {problem}");
        }
        LoadOutcome::Loaded => {}
    }
    (cfg, outcome)
}

fn run_headless(cfg: Config) -> i32 {
    let window_mode = windowmode::detect();
    eprintln!("window mode: {}", window_mode.as_str());
    let (ui_tx, ui_rx) = mpsc::channel::<UiEvent>();
    let handle: EngineHandle = engine::spawn(cfg, window_mode, Some(ui_tx));

    let _server = match ipc::serve(&handle) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("cannot start HoldMic: {err}");
            let _ = handle.tx.send(Msg::Quit);
            return 1;
        }
    };

    eprintln!(
        "{APP_NAME} {APP_VERSION} running headless; socket {}",
        ipc::socket_path().display()
    );
    if let Some(status) = handle.shared.latest() {
        print_status_line(&status);
    }

    // Status lines on stdout make headless mode useful for debugging.
    loop {
        match ui_rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(UiEvent::Status(status)) => print_status_line(&status),
            Ok(UiEvent::Level(_)) => {}
            Ok(UiEvent::Show(_)) => {}
            Ok(UiEvent::Quit) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = handle.quit.recv_timeout(std::time::Duration::from_secs(2));
    0
}

fn print_status_line(status: &engine::Status) {
    match serde_json::to_string(status) {
        Ok(json) => println!("{json}"),
        Err(err) => eprintln!("cannot serialise status: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_arguments_parse() {
        assert_eq!(parse_autostart(&["on"]), Ok(true));
        assert_eq!(parse_autostart(&["OFF"]), Ok(false));
        assert_eq!(parse_autostart(&[" On "]), Ok(true));
        assert_eq!(parse_autostart(&["true"]), Ok(true));
        assert!(parse_autostart(&[]).is_err());
        assert!(parse_autostart(&["maybe"]).is_err());
        assert!(parse_autostart(&["on", "off"]).is_err());
    }
}
