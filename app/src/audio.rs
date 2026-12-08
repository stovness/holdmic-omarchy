//! Microphone mute control over the PulseAudio protocol.
//!
//! Works with PulseAudio and with PipeWire's pipewire-pulse, which speaks the
//! same protocol. The audio work runs on its own thread; a plain PulseAudio
//! standard main loop is pumped in a short poll cycle so the thread can also
//! service commands from the rest of the app.
//!
//! The engine decides which sources should be muted; this thread only applies
//! the commands and reports what the server looks like.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pulse::callbacks::ListResult;
use pulse::context::subscribe::{Facility, InterestMaskSet};
use pulse::context::{Context, FlagSet, State};
use pulse::mainloop::standard::{IterateResult, Mainloop};
use serde::Serialize;

/// Poll interval of the audio thread.
const POLL: Duration = Duration::from_millis(10);
/// How long to wait for the server to become ready after connecting.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Delay before reconnecting after the server went away.
const RECONNECT_DELAY: Duration = Duration::from_secs(2);

/// One recording source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceEntry {
    pub name: String,
    pub description: String,
    /// Filter or virtual source (noise suppression, echo cancel, ...).
    pub is_virtual: bool,
    /// Monitor of a sink; never a microphone, never muted.
    pub is_monitor: bool,
    pub muted: bool,
}

/// Current view of the audio server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AudioSnapshot {
    pub ok: bool,
    pub error: Option<String>,
    pub server: Option<String>,
    pub default_source: Option<String>,
    pub sources: Vec<SourceEntry>,
    /// Sources HoldMic muted.
    pub muted_sources: Vec<String>,
}

/// Messages from the audio thread.
#[derive(Debug, Clone)]
pub enum AudioEvent {
    Snapshot(AudioSnapshot),
}

enum Cmd {
    SetSourceMute { name: String, mute: bool },
    /// Stop the thread; the optional channel is told when pending work was flushed.
    Shutdown(Option<Sender<()>>),
}

/// Handle used by the rest of the app.
#[derive(Clone)]
pub struct AudioHandle {
    tx: Sender<Cmd>,
}

impl AudioHandle {
    pub fn set_source_mute(&self, name: impl Into<String>, mute: bool) {
        let _ = self.tx.send(Cmd::SetSourceMute {
            name: name.into(),
            mute,
        });
    }

    /// Stop the audio thread and wait until pending commands reached the server.
    pub fn shutdown(&self) {
        let (done_tx, done_rx) = mpsc::channel();
        if self.tx.send(Cmd::Shutdown(Some(done_tx))).is_ok() {
            let _ = done_rx.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// Start the audio thread. `emit` is called from that thread.
pub fn spawn<F>(emit: F) -> AudioHandle
where
    F: Fn(AudioEvent) + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("holdmic-audio".into())
        .spawn(move || run(rx, emit))
        .expect("spawn audio thread");
    AudioHandle { tx }
}

fn run<F>(rx: Receiver<Cmd>, emit: F)
where
    F: Fn(AudioEvent),
{
    loop {
        match session(&rx, &emit) {
            Ok(SessionEnd::Shutdown) => return,
            Ok(SessionEnd::Lost(reason)) | Err(reason) => {
                emit(AudioEvent::Snapshot(AudioSnapshot {
                    ok: false,
                    error: Some(reason),
                    ..AudioSnapshot::default()
                }));
                // Wait out the reconnect delay, but stay responsive to commands.
                let retry_at = Instant::now() + RECONNECT_DELAY;
                loop {
                    let left = retry_at.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(left.max(Duration::from_millis(1))) {
                        Ok(Cmd::Shutdown(done)) => {
                            if let Some(done) = done {
                                let _ = done.send(());
                            }
                            return;
                        }
                        Ok(Cmd::SetSourceMute { .. }) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        }
    }
}

enum SessionEnd {
    Shutdown,
    Lost(String),
}

#[derive(Default)]
struct Inner {
    default_source: Option<String>,
    sources: Vec<SourceEntry>,
    server: Option<String>,
    server_done: bool,
    sources_done: bool,
    sources_failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reload {
    Idle,
    Server,
    Sources,
}

fn session<F>(rx: &Receiver<Cmd>, emit: &F) -> Result<SessionEnd, String>
where
    F: Fn(AudioEvent),
{
    let mut mainloop = Mainloop::new().ok_or_else(|| "cannot create the PulseAudio main loop".to_string())?;
    let mut context = Context::new(&mainloop, "HoldMic")
        .ok_or_else(|| "cannot create the PulseAudio context".to_string())?;
    context
        .connect(None, FlagSet::NOFLAGS, None)
        .map_err(|err| format!("cannot connect to the audio server: {err}"))?;
    wait_ready(&mut mainloop, &context)?;

    let dirty = Arc::new(AtomicBool::new(true));
    let inner = Arc::new(Mutex::new(Inner::default()));

    let flag = dirty.clone();
    context.set_subscribe_callback(Some(Box::new(move |facility, _operation, _index| {
        if matches!(
            facility,
            Some(Facility::Source) | Some(Facility::Server) | Some(Facility::Client) | None
        ) {
            flag.store(true, Ordering::SeqCst);
        }
    })));
    context.subscribe(InterestMaskSet::SOURCE | InterestMaskSet::SERVER, |_ok| {});

    let mut reload = Reload::Idle;
    let mut want_reload = true;
    // Sources HoldMic muted, for status and to answer "what did we change".
    let mut muted: Vec<String> = Vec::new();

    loop {
        // Commands from the app.
        loop {
            match rx.try_recv() {
                Ok(Cmd::Shutdown(done)) => {
                    // Give just-issued mute changes time to reach the server,
                    // then close the context while the main loop still runs.
                    flush(&mut mainloop, Duration::from_millis(150));
                    context.disconnect();
                    let deadline = Instant::now() + Duration::from_millis(300);
                    while context.get_state() != State::Terminated
                        && Instant::now() < deadline
                    {
                        let _ = mainloop.iterate(false);
                        thread::sleep(Duration::from_millis(2));
                    }
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                    return Ok(SessionEnd::Shutdown);
                }
                Ok(Cmd::SetSourceMute { name, mute }) => {
                    let _ = context
                        .introspect()
                        .set_source_mute_by_name(&name, mute, None);
                    if mute {
                        if !muted.iter().any(|known| known == &name) {
                            muted.push(name);
                        }
                    } else {
                        muted.retain(|known| known != &name);
                    }
                    want_reload = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(SessionEnd::Shutdown),
            }
        }

        if dirty.swap(false, Ordering::SeqCst) {
            want_reload = true;
        }

        match reload {
            Reload::Idle if want_reload => {
                want_reload = false;
                if let Ok(mut state) = inner.lock() {
                    state.server_done = false;
                }
                let shared = inner.clone();
                context.introspect().get_server_info(move |info| {
                    if let Ok(mut state) = shared.lock() {
                        state.default_source = info.default_source_name.as_ref().map(|s| s.to_string());
                        state.server = match (&info.server_name, &info.server_version) {
                            (Some(name), Some(version)) => Some(format!("{name} {version}")),
                            (Some(name), None) => Some(name.to_string()),
                            _ => None,
                        };
                        state.server_done = true;
                    }
                });
                reload = Reload::Server;
            }
            Reload::Server => {
                let done = inner.lock().map(|state| state.server_done).unwrap_or(false);
                if done {
                    if let Ok(mut state) = inner.lock() {
                        state.sources.clear();
                        state.sources_done = false;
                        state.sources_failed = false;
                    }
                    let shared = inner.clone();
                    context.introspect().get_source_info_list(move |result| {
                        let Ok(mut state) = shared.lock() else { return };
                        match result {
                            ListResult::Item(info) => {
                                let Some(name) = info.name.as_ref().map(|n| n.to_string()) else {
                                    return;
                                };
                                let description = info
                                    .description
                                    .as_ref()
                                    .map(|d| d.to_string())
                                    .unwrap_or_else(|| name.clone());
                                state.sources.push(SourceEntry {
                                    is_virtual: is_virtual(&name, &info.proplist),
                                    is_monitor: info.monitor_of_sink.is_some(),
                                    muted: info.mute,
                                    name,
                                    description,
                                });
                            }
                            ListResult::End => state.sources_done = true,
                            ListResult::Error => {
                                state.sources_failed = true;
                                state.sources_done = true;
                            }
                        }
                    });
                    reload = Reload::Sources;
                }
            }
            Reload::Sources => {
                let (done, failed) = inner
                    .lock()
                    .map(|state| (state.sources_done, state.sources_failed))
                    .unwrap_or((false, true));
                if done {
                    reload = Reload::Idle;
                    let snapshot = match inner.lock() {
                        Ok(state) => {
                            let mut sources = state.sources.clone();
                            sources.sort_by_key(|source| source.description.to_lowercase());
                            // Drop sources that no longer exist.
                            muted.retain(|name| sources.iter().any(|source| &source.name == name));
                            AudioSnapshot {
                                ok: !failed,
                                error: failed.then(|| "cannot list audio sources".to_string()),
                                server: state.server.clone(),
                                default_source: state.default_source.clone(),
                                sources,
                                muted_sources: muted.clone(),
                            }
                        }
                        Err(_) => AudioSnapshot {
                            ok: false,
                            error: Some("audio state is unavailable".to_string()),
                            ..AudioSnapshot::default()
                        },
                    };
                    emit(AudioEvent::Snapshot(snapshot));
                }
            }
            Reload::Idle => {}
        }

        let had_work = reload != Reload::Idle || want_reload;
        match mainloop.iterate(false) {
            IterateResult::Success(_) => {}
            IterateResult::Quit(_) => return Ok(SessionEnd::Lost("the audio main loop quit".to_string())),
            IterateResult::Err(err) => return Err(format!("audio main loop error: {err}")),
        }
        match context.get_state() {
            State::Failed | State::Terminated => {
                return Err("the connection to the audio server was lost".to_string())
            }
            _ => {}
        }
        if !had_work {
            thread::sleep(POLL);
        }
    }
}

/// Pump the main loop for a while so pending operations are sent.
fn flush(mainloop: &mut Mainloop, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        let _ = mainloop.iterate(false);
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_ready(mainloop: &mut Mainloop, context: &Context) -> Result<(), String> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        match mainloop.iterate(true) {
            IterateResult::Success(_) => {}
            IterateResult::Quit(_) => return Err("the audio main loop quit early".to_string()),
            IterateResult::Err(err) => return Err(format!("audio main loop error: {err}")),
        }
        match context.get_state() {
            State::Ready => return Ok(()),
            State::Failed | State::Terminated => {
                return Err("cannot talk to the audio server (is PulseAudio or PipeWire running?)".to_string())
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for the audio server".to_string());
        }
    }
}

/// Virtual or filter source (noise suppression, echo cancel, null sink monitor...).
fn is_virtual(name: &str, props: &pulse::proplist::Proplist) -> bool {
    if let Some(class) = props.get_str("device.class") {
        if class == "filter" || class == "monitor" {
            return true;
        }
    }
    if props.get_str("node.virtual").as_deref() == Some("true") {
        return true;
    }
    if let Some(class) = props.get_str("media.class") {
        if class.contains("Virtual") || class.contains("Monitor") {
            return true;
        }
    }
    name.contains(".virtual") || name.ends_with(".echo-cancel")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_snapshot_is_not_ok() {
        assert!(!AudioSnapshot::default().ok);
        assert!(AudioSnapshot::default().muted_sources.is_empty());
    }
}
