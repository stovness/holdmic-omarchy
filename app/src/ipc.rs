//! Unix socket IPC: `holdmic ctl ...` and the future bar widget.
//!
//! Protocol: one JSON object per line. Requests are `{"cmd":"status"}`;
//! responses are the status object, or `{"ok":false,"error":"..."}`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;

use crate::config;
use crate::engine::{EngineHandle, Msg, Shared, Status, WatchEvent};

const SOCKET_NAME: &str = "holdmic.sock";

/// Commands accepted from a client.
const COMMANDS: [&str; 8] = [
    "status", "watch", "enable", "disable", "toggle", "show", "quit", "ping",
];

pub fn socket_path() -> PathBuf {
    config::runtime_dir().join(SOCKET_NAME)
}

/// Watchers by client id. A new watcher for the same id wins: the older one is
/// told to go away and its socket is closed, so only one process per shell
/// keeps reading the status stream.
type WatchMap = Arc<Mutex<HashMap<String, Vec<(u64, UnixStream)>>>>;

#[derive(Clone, Default)]
struct Watchers {
    inner: WatchMap,
    next_id: Arc<AtomicU64>,
}

impl Watchers {
    fn register(&self, client: &str, stream: UnixStream) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let older = {
            let mut inner = self.inner.lock().unwrap_or_else(|err| err.into_inner());
            let list = inner.entry(client.to_string()).or_default();
            let older: Vec<UnixStream> = list.drain(..).map(|(_, stream)| stream).collect();
            list.push((id, stream));
            older
        };
        for mut stream in older {
            let _ = stream.write_all(b"{\"bye\":\"superseded\"}\n");
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Both);
        }
        id
    }

    fn unregister(&self, client: &str, id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(list) = inner.get_mut(client) {
            list.retain(|(other, _)| *other != id);
        }
    }
}

/// A running server; unlinks its socket on drop.
pub struct Server {
    path: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Bind the socket and serve clients in the background.
pub fn serve(handle: &EngineHandle) -> std::io::Result<Server> {
    let path = socket_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if path.exists() {
        // A live app answers, a dead one left a stale socket behind.
        if UnixStream::connect(&path).is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another HoldMic instance is already running",
            ));
        }
        let _ = std::fs::remove_file(&path);
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

    let tx = handle.tx.clone();
    let shared = handle.shared.clone();
    let watchers = Watchers::default();
    std::thread::Builder::new()
        .name("holdmic-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let tx = tx.clone();
                let shared = shared.clone();
                let watchers = watchers.clone();
                std::thread::Builder::new()
                    .name("holdmic-ipc-client".into())
                    .spawn(move || {
                        let _ = handle_client(stream, &tx, &shared, &watchers);
                    })
                    .ok();
            }
        })
        .expect("spawn ipc thread");

    Ok(Server { path })
}

#[derive(Deserialize)]
struct Request {
    cmd: String,
    #[serde(default)]
    section: Option<String>,
    #[serde(default)]
    client: Option<String>,
}

/// A parsed request: the command plus its optional arguments.
struct ParsedRequest {
    cmd: String,
    section: Option<String>,
    client: Option<String>,
}

fn parse_request(line: &str) -> Option<ParsedRequest> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(request) = serde_json::from_str::<Request>(trimmed) {
        return Some(ParsedRequest {
            cmd: request.cmd.trim().to_ascii_lowercase(),
            section: request.section,
            client: request.client,
        });
    }
    // Plain word commands are handier for shell one-liners.
    let word = trimmed.to_ascii_lowercase();
    COMMANDS.contains(&word.as_str()).then_some(ParsedRequest {
        cmd: word,
        section: None,
        client: None,
    })
}

fn write_line(stream: &mut UnixStream, value: &str) -> std::io::Result<()> {
    stream.write_all(value.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

fn write_status(stream: &mut UnixStream, status: &Status) -> std::io::Result<()> {
    match serde_json::to_string(status) {
        Ok(json) => write_line(stream, &json),
        Err(err) => write_error(stream, &format!("cannot serialise status: {err}")),
    }
}

fn write_error(stream: &mut UnixStream, message: &str) -> std::io::Result<()> {
    let json = serde_json::json!({ "ok": false, "error": message });
    write_line(stream, &json.to_string())
}

fn status_now(tx: &Sender<Msg>) -> Option<Status> {
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    tx.send(Msg::Status(reply_tx)).ok()?;
    reply_rx.recv_timeout(Duration::from_secs(2)).ok()
}

fn handle_client(
    mut stream: UnixStream,
    tx: &Sender<Msg>,
    shared: &Shared,
    watchers: &Watchers,
) -> std::io::Result<()> {
    let reader = stream.try_clone()?;
    let mut reader = BufReader::new(reader);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let Some(request) = parse_request(&line) else {
        return write_error(&mut stream, "malformed request, expected {\"cmd\":\"status\"}");
    };
    let cmd = request.cmd;

    match cmd.as_str() {
        "status" => match status_now(tx) {
            Some(status) => write_status(&mut stream, &status),
            None => write_error(&mut stream, "HoldMic is not responding"),
        },
        "ping" => write_line(&mut stream, "{\"ok\":true}"),
        "watch" => {
            // The Omarchy bar widget identifies itself so the tray icon can
            // step aside while it is connected. A shell with several bars may
            // start one watcher per screen; only the newest keeps reading.
            let omarchy = request.client.as_deref() == Some("omarchy");
            let registration = match (&request.client, stream.try_clone()) {
                (Some(client), Ok(clone)) => Some((client.clone(), watchers.register(client, clone))),
                _ => None,
            };
            if omarchy {
                if let Some((_, id)) = &registration {
                    let _ = tx.send(Msg::OmarchyClient {
                        id: *id,
                        connected: true,
                    });
                }
            }
            let (watch_tx, watch_rx) = std::sync::mpsc::channel();
            shared.subscribe(watch_tx);
            // Status lines are pushed as they happen; the short timeout only
            // exists to notice that the watcher went away.
            let _ = reader.get_ref().set_read_timeout(Some(Duration::from_millis(250)));
            let mut probe = [0u8; 1];
            loop {
                match watch_rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(WatchEvent::Status(status)) => {
                        if write_status(&mut stream, &status).is_err() {
                            break;
                        }
                    }
                    Ok(WatchEvent::Level(frame)) => {
                        let Ok(json) = serde_json::to_string(&frame) else {
                            continue;
                        };
                        if write_line(&mut stream, &json).is_err() {
                            break;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => match reader.read(&mut probe) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => break,
                    },
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            if let Some((client, id)) = registration {
                watchers.unregister(&client, id);
                if omarchy {
                    let _ = tx.send(Msg::OmarchyClient {
                        id,
                        connected: false,
                    });
                }
            }
            Ok(())
        }
        "enable" | "disable" | "toggle" | "show" | "quit" => {
            let msg = match cmd.as_str() {
                "enable" => Msg::Enable(true),
                "disable" => Msg::Enable(false),
                "toggle" => Msg::Toggle,
                "show" => Msg::Show(request.section),
                _ => Msg::Quit,
            };
            if tx.send(msg).is_err() {
                return write_error(&mut stream, "HoldMic is not running");
            }
            write_line(&mut stream, "{\"ok\":true}")
        }
        other => write_error(&mut stream, &format!("unknown command: {other}")),
    }
}

/// `holdmic ctl <command>`; returns the process exit code.
pub fn run_ctl(args: &[&str]) -> i32 {
    let Some(command) = args.first() else {
        eprintln!("usage: holdmic ctl status|watch|enable|disable|toggle|show|quit");
        return 2;
    };
    let command = command.to_ascii_lowercase();
    if !COMMANDS.contains(&command.as_str()) {
        eprintln!("unknown ctl command: {command}");
        eprintln!("usage: holdmic ctl status|watch|enable|disable|toggle|show|quit");
        return 2;
    }
    let mut section: Option<String> = None;
    let mut client: Option<String> = None;
    let mut index = 1;
    while index < args.len() {
        match args[index] {
            "--section" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("--section needs a name");
                    return 2;
                };
                section = Some((*value).to_string());
                index += 2;
            }
            "--client" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("--client needs a name");
                    return 2;
                };
                client = Some((*value).to_string());
                index += 2;
            }
            other => {
                eprintln!("unknown option: {other}");
                return 2;
            }
        }
    }

    let path = socket_path();
    let stream = match UnixStream::connect(&path) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!(
                "HoldMic is not running ({}): {err}",
                path.display()
            );
            return 1;
        }
    };

    let mut writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(err) => {
            eprintln!("cannot talk to HoldMic: {err}");
            return 1;
        }
    };
    let mut request = serde_json::json!({ "cmd": command });
    if let Some(section) = &section {
        request["section"] = serde_json::Value::String(section.clone());
    }
    if let Some(client) = &client {
        request["client"] = serde_json::Value::String(client.clone());
    }
    if let Err(err) = write_line(&mut writer, &request.to_string()) {
        eprintln!("cannot send the request: {err}");
        return 1;
    }

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut printed = false;
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                if is_error(text) {
                    eprintln!("{}", error_message(text));
                    return 1;
                }
                println!("{text}");
                printed = true;
                if command != "watch" {
                    return 0;
                }
                if is_bye(text) {
                    // Another watcher for this client id took over.
                    return 3;
                }
            }
            Err(err) => {
                eprintln!("cannot read the response: {err}");
                return 1;
            }
        }
    }
    if printed || command == "watch" {
        0
    } else {
        eprintln!("HoldMic closed the connection without a reply");
        1
    }
}

/// True for the line the app sends before closing a superseded watcher.
fn is_bye(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|value| value.get("bye").cloned())
        .is_some()
}

fn is_error(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|value| value.get("ok").map(|ok| ok == &serde_json::Value::Bool(false)))
        .unwrap_or(false)
}

fn error_message(json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|value| value.get("error").and_then(|e| e.as_str()).map(str::to_string))
        .unwrap_or_else(|| json.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_and_plain_requests() {
        assert_eq!(parse_request("{\"cmd\":\"status\"}").map(|r| r.cmd), Some("status".into()));
        assert_eq!(parse_request("{\"cmd\":\"Watch\"}").map(|r| r.cmd), Some("watch".into()));
        assert_eq!(parse_request("toggle").map(|r| r.cmd), Some("toggle".into()));
        assert_eq!(parse_request("  enable  ").map(|r| r.cmd), Some("enable".into()));
        assert!(parse_request("nonsense").is_none());
        assert!(parse_request("").is_none());
        assert!(parse_request("{\"nope\":1}").is_none());
    }

    #[test]
    fn parses_section_and_client_arguments() {
        let request = parse_request(
            "{\"cmd\":\"show\",\"section\":\"shortcuts\",\"client\":\"omarchy\"}",
        )
        .expect("parsed");
        assert_eq!(request.cmd, "show");
        assert_eq!(request.section.as_deref(), Some("shortcuts"));
        assert_eq!(request.client.as_deref(), Some("omarchy"));
    }

    #[test]
    fn bye_detection() {
        assert!(is_bye("{\"bye\":\"superseded\"}"));
        assert!(!is_bye("{\"enabled\":true}"));
        assert!(!is_bye("plain"));
    }

    #[test]
    fn error_detection() {
        assert!(is_error("{\"ok\":false,\"error\":\"nope\"}"));
        assert!(!is_error("{\"enabled\":true}"));
        assert_eq!(error_message("{\"ok\":false,\"error\":\"nope\"}"), "nope");
        assert_eq!(error_message("plain"), "plain");
    }

    #[test]
    fn newest_watcher_wins_and_the_old_one_is_told() {
        let watchers = Watchers::default();
        let (first, first_client) = UnixStream::pair().expect("pair");
        let (second, _second_client) = UnixStream::pair().expect("pair");
        let first_id = watchers.register("omarchy", first);
        let second_id = watchers.register("omarchy", second);
        assert_ne!(first_id, second_id);

        first_client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .expect("timeout");
        let mut reader = BufReader::new(first_client);
        let mut line = String::new();
        reader.read_line(&mut line).expect("read the bye line");
        assert!(line.contains("superseded"), "{line}");

        watchers.unregister("omarchy", second_id);
        assert!(!watchers
            .inner
            .lock()
            .unwrap()
            .get("omarchy")
            .map(|list| list.iter().any(|(id, _)| *id == second_id))
            .unwrap_or(false));
    }

    #[test]
    fn different_client_ids_do_not_kick_each_other() {
        let watchers = Watchers::default();
        let (a, a_client) = UnixStream::pair().expect("pair");
        let (b, b_client) = UnixStream::pair().expect("pair");
        let a_id = watchers.register("omarchy", a);
        let b_id = watchers.register("another-shell", b);
        a_client
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("timeout");
        b_client
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("timeout");
        let mut line = String::new();
        let mut a_reader = BufReader::new(a_client);
        let mut b_reader = BufReader::new(b_client);
        assert!(a_reader.read_line(&mut line).is_err(), "no bye line for omarchy");
        line.clear();
        assert!(b_reader.read_line(&mut line).is_err(), "no bye line for the other id");
        watchers.unregister("omarchy", a_id);
        watchers.unregister("another-shell", b_id);
    }

    #[test]
    fn socket_path_lives_in_the_runtime_dir() {
        let path = socket_path();
        assert_eq!(path.file_name().unwrap(), "holdmic.sock");
    }
}
