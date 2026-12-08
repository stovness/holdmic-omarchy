//! The engine: owns the policy and wires input, audio, IPC and the UI.
//!
//! Every shortcut can control a set of microphones. A source is live while any
//! held shortcut covers it; released sources mute after the release delay,
//! tracked per source so overlapping shortcuts do not cut each other off.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::audio::{self, AudioHandle, AudioSnapshot, SourceEntry};
use crate::config::{self, Bind, Config, MicSelection};
use crate::cue::{Cue, CueHandle};
use crate::input::{
    self, DeviceDesc, DeviceEntry, InputEvent, InputHandle, InputStatus, UnreadableDevice,
};
use crate::keys;
use crate::level::LevelHandle;
use crate::meter::{self, MeterDisplay};
use crate::state::{self, ReleaseTimers};
use crate::windowmode::WindowMode;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Milliseconds since the Unix epoch (good enough for timers and status).
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Callback the UI hands in while the shortcut dialog is recording.
pub type CaptureSink = Box<dyn Fn(CapturedKey) + Send>;

/// One key of a newly captured shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedKey {
    pub code: u16,
    pub label: String,
    pub modifiers: Vec<String>,
}

/// One shortcut as reported by `holdmic ctl status`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BindStatus {
    pub id: String,
    /// Label of the bound key alone ("Mouse 5 (Forward)").
    pub bind: String,
    pub bind_code: u16,
    pub modifiers: Vec<String>,
    /// Full shortcut ("Ctrl+Mouse 5 (Forward)").
    pub shortcut: String,
    /// `"all"` or the list of source names.
    pub mics: MicSelection,
    pub held: bool,
}

/// Everything the app knows right now. Serialised for `holdmic ctl status`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub version: String,
    pub enabled: bool,
    pub live: bool,
    /// Any shortcut is held.
    pub held: bool,
    pub binds: Vec<BindStatus>,
    /// First shortcut, for the status line and simple scripts.
    pub bind: String,
    pub bind_code: u16,
    pub modifiers: Vec<String>,
    pub shortcut: String,
    /// Default source, human readable.
    pub source: String,
    /// Sources HoldMic muted right now.
    pub muted_sources: Vec<String>,
    /// Whether the tray icon should be shown.
    pub tray_visible: bool,
    pub sources: Vec<SourceEntry>,
    pub default_source: Option<String>,
    pub audio_ok: bool,
    pub audio_error: Option<String>,
    pub audio_server: Option<String>,
    pub input_ok: bool,
    /// False until the listener reported its first device scan.
    pub input_known: bool,
    pub input_devices: usize,
    /// Readable key devices with their owning group.
    pub devices: Vec<DeviceEntry>,
    /// Key devices that exist but cannot be opened.
    pub unreadable: Vec<UnreadableDevice>,
    pub input_error: Option<String>,
    pub last_key: Option<String>,
    pub release_delay_ms: u32,
    pub sound_cues: bool,
    pub cue_volume: u8,
    /// How the window behaves in this session: tiling or floating.
    pub window_mode: WindowMode,
}

impl Default for Status {
    fn default() -> Self {
        let bind = Bind::default();
        let status = BindStatus {
            id: bind.id.clone(),
            bind: bind.bind_label(),
            bind_code: bind.bind_code(),
            modifiers: bind.modifiers.clone(),
            shortcut: bind.shortcut(),
            mics: bind.mics.clone(),
            held: false,
        };
        Self {
            version: APP_VERSION.to_string(),
            enabled: true,
            live: false,
            held: false,
            binds: vec![status.clone()],
            bind: status.bind,
            bind_code: status.bind_code,
            modifiers: status.modifiers,
            shortcut: status.shortcut,
            source: "System default".to_string(),
            muted_sources: Vec::new(),
            tray_visible: true,
            sources: Vec::new(),
            default_source: None,
            audio_ok: false,
            audio_error: None,
            audio_server: None,
            input_ok: false,
            input_known: false,
            input_devices: 0,
            devices: Vec::new(),
            unreadable: Vec::new(),
            input_error: None,
            last_key: None,
            release_delay_ms: state::DEFAULT_RELEASE_DELAY_MS,
            sound_cues: true,
            cue_volume: 94,
            window_mode: WindowMode::Tiling,
        }
    }
}

/// Messages the engine accepts.
pub enum Msg {
    Key { code: u16, down: bool, device: DeviceDesc },
    InputStatus(InputStatus),
    Audio(AudioSnapshot),
    Enable(bool),
    Toggle,
    Show(Option<String>),
    Quit,
    /// Replace the whole config (the UI writes it, then hands it over).
    Apply(Box<Config>),
    StartCapture(CaptureSink),
    StopCapture,
    /// Input peak from the level monitor, in 0..1.
    Level(f32),
    /// Ask for a status snapshot on this channel.
    Status(Sender<Status>),
    /// Read the input devices again (after fixing permissions).
    Rescan,
    /// An Omarchy bar widget watcher connected or disconnected.
    OmarchyClient { id: u64, connected: bool },
}

/// Things the engine asks the UI to do.
/// One meter frame, already mapped to 0..1 across the dBFS scale.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LevelFrame {
    pub level: f32,
    pub peak: f32,
}

#[derive(Debug, Clone)]
pub enum UiEvent {
    Status(Box<Status>),
    /// Meter frame: display position and peak hold, both 0..1.
    Level(LevelFrame),
    Show(Option<String>),
    Quit,
}

/// Status cache plus the list of live `ctl watch` clients.
#[derive(Clone, Default)]
pub struct Shared {
    inner: Arc<Mutex<SharedInner>>,
}

/// What a `ctl watch` client receives.
#[derive(Debug, Clone)]
pub enum WatchEvent {
    Status(Box<Status>),
    Level(LevelFrame),
}

#[derive(Default)]
struct SharedInner {
    latest: Option<Status>,
    watchers: Vec<Sender<WatchEvent>>,
}

impl Shared {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn latest(&self) -> Option<Status> {
        self.inner.lock().ok().and_then(|inner| inner.latest.clone())
    }

    /// Register a watcher; it receives the current status straight away.
    pub fn subscribe(&self, tx: Sender<WatchEvent>) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        if let Some(latest) = &inner.latest {
            let _ = tx.send(WatchEvent::Status(Box::new(latest.clone())));
        }
        inner.watchers.push(tx);
    }

    fn publish(&self, status: &Status) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        inner.latest = Some(status.clone());
        inner
            .watchers
            .retain(|watcher| {
                watcher
                    .send(WatchEvent::Status(Box::new(status.clone())))
                    .is_ok()
            });
    }

    /// Meter frames for watchers that draw a level meter.
    fn publish_level(&self, frame: LevelFrame) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        inner
            .watchers
            .retain(|watcher| watcher.send(WatchEvent::Level(frame)).is_ok());
    }
}

/// The handle the rest of the app holds.
pub struct EngineHandle {
    pub tx: Sender<Msg>,
    pub shared: Shared,
    /// Fires when the engine has quit.
    pub quit: Receiver<()>,
}

/// Start the engine thread.
pub fn spawn(cfg: Config, window_mode: WindowMode, ui: Option<Sender<UiEvent>>) -> EngineHandle {
    let (tx, rx) = mpsc::channel();
    let (quit_tx, quit_rx) = mpsc::channel();
    let shared = Shared::new();

    let audio_tx = tx.clone();
    let input_tx = tx.clone();
    let level_tx = tx.clone();
    let shared_thread = shared.clone();
    let mut ui = ui;

    std::thread::Builder::new()
        .name("holdmic-engine".into())
        .spawn(move || {
            let audio = audio::spawn(move |event| match event {
                audio::AudioEvent::Snapshot(snapshot) => {
                    let _ = audio_tx.send(Msg::Audio(snapshot));
                }
            });
            let input = input::spawn(move |event| match event {
                InputEvent::Key { code, down, device } => {
                    let _ = input_tx.send(Msg::Key { code, down, device });
                }
                InputEvent::Status(status) => {
                    let _ = input_tx.send(Msg::InputStatus(status));
                }
            });

            let cue_volume = cfg.cue_volume;
            let mut engine = Engine {
                cfg,
                held_keys: HashSet::new(),
                held_binds: HashSet::new(),
                timers: ReleaseTimers::new(),
                known_sources: HashSet::new(),
                last_key: None,
                input: InputStatus::default(),
                input_known: false,
                audio: AudioSnapshot::default(),
                capture: None,
                shared: shared_thread,
                ui: ui.take(),
                audio_handle: audio,
                input_handle: input,
                cue: CueHandle::spawn(cue_volume),
                level: LevelHandle::spawn(move |value| {
                    let _ = level_tx.send(Msg::Level(value));
                }),
                meter_display: MeterDisplay::new(),
                window_mode,
                was_live: false,
                meter_source_last: None,
                omarchy_clients: HashSet::new(),
                last_published: None,
                last_mute_cmd: HashMap::new(),
            };
            engine.start();
            engine.run(rx);
            // Make sure the final unmute reached the audio server, then take
            // the level stream down in order, before the UI quits.
            engine.audio_handle.shutdown();
            engine.level.shutdown();
            if let Some(ui) = &engine.ui {
                let _ = ui.send(UiEvent::Quit);
            }
            let _ = quit_tx.send(());
        })
        .expect("spawn engine thread");

    EngineHandle { tx, shared, quit: quit_rx }
}

/// Which source the level meter should read. A filter-chain or remap source
/// goes silent when it is muted or suspended, so prefer the physical capture
/// source feeding it; fall back to the default source.
fn pick_meter_source(
    configured: &Option<String>,
    sources: &[SourceEntry],
    default_source: &Option<String>,
) -> Option<String> {
    if let Some(name) = configured {
        return Some(name.clone());
    }
    sources
        .iter()
        .find(|source| !source.is_monitor && !source.is_virtual)
        .map(|source| source.name.clone())
        .or_else(|| default_source.clone())
        .or_else(|| {
            sources
                .iter()
                .find(|source| !source.is_monitor)
                .map(|source| source.name.clone())
        })
}

struct Engine {
    cfg: Config,
    /// evdev codes currently down, for modifier matching.
    held_keys: HashSet<u16>,
    /// Ids of shortcuts that are currently held.
    held_binds: HashSet<String>,
    timers: ReleaseTimers,
    /// Sources present in the previous snapshot, to spot new ones.
    known_sources: HashSet<String>,
    last_key: Option<u16>,
    input: InputStatus,
    input_known: bool,
    audio: AudioSnapshot,
    capture: Option<CaptureSink>,
    shared: Shared,
    ui: Option<Sender<UiEvent>>,
    audio_handle: AudioHandle,
    input_handle: InputHandle,
    cue: CueHandle,
    level: LevelHandle,
    /// Smoothing and peak hold for the meter.
    meter_display: MeterDisplay,
    window_mode: WindowMode,
    /// Live state at the last cue, so only real transitions click.
    was_live: bool,
    /// Source the level monitor is attached to.
    meter_source_last: Option<String>,
    /// Connected Omarchy bar widgets, by connection id.
    omarchy_clients: HashSet<u64>,
    last_published: Option<Status>,
    last_mute_cmd: HashMap<String, Instant>,
}

impl Engine {
    fn start(&mut self) {
        // No cue for the state the app starts in (the startup mute is silent).
        self.was_live = self.is_live();
        // The meter reads all the time; the window decides what to show.
        self.meter_source_last = self.meter_source();
        self.level.start(self.meter_source_last.clone());
        if self.cfg.migrated {
            // Upgrade the file to the binds format straight away.
            self.cfg.migrated = false;
            self.persist();
        }
        self.publish();
    }

    fn run(&mut self, rx: Receiver<Msg>) {
        loop {
            let now = now_ms();
            let timeout = match self.timers.next_deadline() {
                Some(at) => Duration::from_millis(at.saturating_sub(now).max(1)),
                None => Duration::from_millis(500),
            };
            match rx.recv_timeout(timeout) {
                Ok(msg) => {
                    if self.handle(msg) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.tick(now_ms());
            self.cue_if_changed();
            self.publish();
        }
    }

    /// Returns true when the engine should stop.
    fn handle(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Key { code, down, device } => self.on_key(code, down, device),
            Msg::InputStatus(status) => {
                self.input = status;
                self.input_known = true;
            }
            Msg::Audio(snapshot) => self.on_audio(snapshot),
            Msg::Enable(enabled) => {
                if self.cfg.enabled != enabled {
                    self.cfg.enabled = enabled;
                    self.reconcile(now_ms(), false);
                    self.persist();
                }
            }
            Msg::Toggle => {
                let target = !self.cfg.enabled;
                return self.handle(Msg::Enable(target));
            }
            Msg::Show(section) => {
                if let Some(ui) = &self.ui {
                    let _ = ui.send(UiEvent::Show(section));
                }
            }
            Msg::Quit => {
                // Leave the microphones live; the audio thread is flushed by the
                // caller before the UI is told to quit.
                self.leave_live();
                return true;
            }
            Msg::Apply(cfg) => self.apply_config(*cfg),
            Msg::StartCapture(sink) => self.capture = Some(sink),
            Msg::StopCapture => self.capture = None,
            Msg::Level(value) => {
                let (level, peak) = self
                    .meter_display
                    .update(meter::position(value), now_ms());
                let frame = LevelFrame { level, peak };
                if let Some(ui) = &self.ui {
                    let _ = ui.send(UiEvent::Level(frame));
                }
                self.shared.publish_level(frame);
            }
            Msg::Status(tx) => {
                let _ = tx.send(self.status());
            }
            Msg::Rescan => self.input_handle.rescan(),
            Msg::OmarchyClient { id, connected } => {
                if connected {
                    self.omarchy_clients.insert(id);
                } else {
                    self.omarchy_clients.remove(&id);
                }
            }
        }
        false
    }

    fn on_key(&mut self, code: u16, down: bool, _device: DeviceDesc) {
        if down {
            self.held_keys.insert(code);
        } else {
            self.held_keys.remove(&code);
        }
        self.last_key = Some(code);

        if let Some(sink) = &self.capture {
            if down && !keys::is_modifier(code) {
                sink(CapturedKey {
                    code,
                    label: keys::label(code),
                    modifiers: self.held_modifiers(),
                });
            }
            return;
        }

        let now = now_ms();
        if down {
            let pressed: Vec<String> = self
                .cfg
                .binds
                .iter()
                .filter(|bind| {
                    bind.bind_code() == code
                        && keys::modifiers_held(&self.held_keys, &bind.modifiers)
                })
                .map(|bind| bind.id.clone())
                .collect();
            let mut changed = false;
            for id in pressed {
                if self.held_binds.insert(id) {
                    changed = true;
                }
            }
            if changed {
                self.unmute_live();
            }
        } else {
            let released = self
                .cfg
                .binds
                .iter()
                .filter(|bind| bind.bind_code() == code)
                .map(|bind| bind.id.clone())
                .collect::<Vec<_>>();
            let mut any = false;
            for id in released {
                if self.held_binds.remove(&id) {
                    any = true;
                }
            }
            if any {
                self.reconcile(now, true);
            }
        }
    }

    fn on_audio(&mut self, snapshot: AudioSnapshot) {
        self.audio = snapshot;

        // The old "selected" mute scope named the system default source; now
        // that the server told us its name, turn it into an explicit list.
        if self.cfg.legacy_selected_default {
            if let Some(default) = self.audio.default_source.clone() {
                if let Some(bind) = self.cfg.binds.first_mut() {
                    bind.mics = MicSelection::List(vec![default]);
                }
                self.cfg.legacy_selected_default = false;
                self.persist();
            }
        }

        self.reconcile(now_ms(), false);

        // The physical source that feeds the microphone may have changed.
        let source = self.meter_source();
        if source != self.meter_source_last {
            self.meter_source_last = source.clone();
            self.level.start(source);
        }
    }

    /// The source the level meter reads: the configured one, else the physical
    /// capture source feeding a filter-chain/remap, else the default source.
    fn meter_source(&self) -> Option<String> {
        pick_meter_source(&self.cfg.meter_source, &self.audio.sources, &self.audio.default_source)
    }

    /// Unmute every source that a held shortcut covers, and cancel its timer.
    fn unmute_live(&mut self) {
        for (name, muted) in self.capture_sources() {
            let live = state::source_is_live(
                self.cfg.enabled,
                &self.held_binds,
                &self.cfg.binds,
                &name,
            );
            if live {
                self.timers.cancel(&name);
                if muted {
                    self.set_mute(&name, false);
                }
            }
        }
    }

    /// Bring every source in line with the policy.
    ///
    /// `released` is true when a shortcut was just let go, which is when the
    /// release delay starts; everything else mutes immediately.
    fn reconcile(&mut self, now: u64, released: bool) {
        let sources = self.capture_sources();
        let mut seen: HashSet<String> = HashSet::new();
        for (name, muted) in &sources {
            seen.insert(name.clone());
            let is_new = !self.known_sources.contains(name);
            let live = state::source_is_live(
                self.cfg.enabled,
                &self.held_binds,
                &self.cfg.binds,
                name,
            );
            if live {
                self.timers.cancel(name);
                if *muted {
                    self.set_mute(name, false);
                }
            } else if self.timers.has(name) && !is_new {
                // Waiting out a release delay.
            } else if released && !is_new && self.cfg.release_delay_ms > 0 && !*muted {
                self.timers
                    .schedule(name, now + u64::from(self.cfg.release_delay_ms));
            } else if !*muted {
                self.timers.cancel(name);
                self.set_mute(name, true);
            }
        }
        self.timers.retain(&seen);
        self.known_sources = seen;
    }

    fn tick(&mut self, now: u64) {
        for name in self.timers.due(now) {
            let live = state::source_is_live(
                self.cfg.enabled,
                &self.held_binds,
                &self.cfg.binds,
                &name,
            );
            let muted = self
                .audio
                .sources
                .iter()
                .find(|source| source.name == name)
                .map(|source| source.muted)
                .unwrap_or(true);
            if !live && !muted {
                self.set_mute(&name, true);
            }
        }
    }

    /// Play a cue and start/stop the level monitor when the live state changes.
    fn cue_if_changed(&mut self) {
        let live = self.is_live();
        if live == self.was_live {
            return;
        }
        self.was_live = live;
        if self.cfg.sound_cues {
            self.cue.play(if live { Cue::Live } else { Cue::Mute });
        }
    }

    fn capture_sources(&self) -> Vec<(String, bool)> {
        self.audio
            .sources
            .iter()
            .filter(|source| !source.is_monitor)
            .map(|source| (source.name.clone(), source.muted))
            .collect()
    }

    /// Apply a mute command, with a small throttle so a source that ignores
    /// the mute switch cannot make us spam the server.
    fn set_mute(&mut self, name: &str, mute: bool) {
        if mute {
            if let Some(at) = self.last_mute_cmd.get(name) {
                if at.elapsed() < Duration::from_millis(500) {
                    return;
                }
            }
            self.last_mute_cmd.insert(name.to_string(), Instant::now());
        } else {
            self.last_mute_cmd.remove(name);
        }
        self.audio_handle.set_source_mute(name.to_string(), mute);
    }

    /// Hand the microphones back live (quit).
    fn leave_live(&mut self) {
        self.held_binds.clear();
        self.timers = ReleaseTimers::new();
        for (name, muted) in self.capture_sources() {
            if muted {
                self.set_mute(&name, false);
            }
        }
    }

    fn apply_config(&mut self, mut cfg: Config) {
        cfg.sanitise();
        let policy_changed = cfg.binds != self.cfg.binds
            || cfg.enabled != self.cfg.enabled
            || cfg.release_delay_ms != self.cfg.release_delay_ms;
        let meter_changed = cfg.meter_source != self.cfg.meter_source;
        self.cfg = cfg;
        self.cue.set_volume(self.cfg.cue_volume);
        if meter_changed && self.is_live() {
            self.level.start(self.cfg.meter_source.clone());
        }
        if policy_changed {
            self.reconcile(now_ms(), false);
        }
        self.persist();
    }

    fn persist(&mut self) {
        if let Err(err) = config::save(&self.cfg) {
            if let Some(ui) = &self.ui {
                let mut status = self.status();
                status.audio_error = Some(format!("cannot save the config: {err}"));
                let _ = ui.send(UiEvent::Status(Box::new(status)));
            }
        }
    }

    fn held_modifiers(&self) -> Vec<String> {
        keys::MODIFIERS
            .iter()
            .filter(|name| {
                keys::modifier_codes(name)
                    .iter()
                    .any(|code| self.held_keys.contains(code))
            })
            .map(|name| name.to_string())
            .collect()
    }

    fn is_live(&self) -> bool {
        if !self.cfg.enabled {
            return true;
        }
        let sources: Vec<&SourceEntry> = self
            .audio
            .sources
            .iter()
            .filter(|source| !source.is_monitor)
            .collect();
        if sources.is_empty() {
            return false;
        }
        sources.iter().any(|source| {
            state::source_is_live(true, &self.held_binds, &self.cfg.binds, &source.name)
                || self.timers.has(&source.name)
        })
    }

    fn source_label(&self) -> String {
        match &self.audio.default_source {
            Some(name) => self
                .audio
                .sources
                .iter()
                .find(|source| &source.name == name)
                .map(|source| format!("System default ({})", source.description))
                .unwrap_or_else(|| name.clone()),
            None => "System default".to_string(),
        }
    }

    fn status(&self) -> Status {
        let binds: Vec<BindStatus> = self
            .cfg
            .binds
            .iter()
            .map(|bind| BindStatus {
                id: bind.id.clone(),
                bind: bind.bind_label(),
                bind_code: bind.bind_code(),
                modifiers: bind.modifiers.clone(),
                shortcut: bind.shortcut(),
                mics: bind.mics.clone(),
                held: self.held_binds.contains(&bind.id),
            })
            .collect();
        let (first_bind, first_code, first_modifiers, first_shortcut) = (
            binds[0].bind.clone(),
            binds[0].bind_code,
            binds[0].modifiers.clone(),
            binds[0].shortcut.clone(),
        );
        Status {
            version: APP_VERSION.to_string(),
            enabled: self.cfg.enabled,
            live: self.is_live(),
            held: !self.held_binds.is_empty(),
            binds,
            bind: first_bind,
            bind_code: first_code,
            modifiers: first_modifiers,
            shortcut: first_shortcut,
            source: self.source_label(),
            muted_sources: self.audio.muted_sources.clone(),
            // Hidden while an Omarchy bar widget is reading the status, shown
            // otherwise.
            tray_visible: self.omarchy_clients.is_empty(),
            sources: self.audio.sources.clone(),
            default_source: self.audio.default_source.clone(),
            audio_ok: self.audio.ok,
            audio_error: self.audio.error.clone(),
            audio_server: self.audio.server.clone(),
            input_ok: self.input.devices > 0,
            input_known: self.input_known,
            input_devices: self.input.devices,
            devices: self.input.readable.clone(),
            unreadable: self.input.unreadable.clone(),
            input_error: self.input.error.clone(),
            last_key: self
                .last_key
                .map(|code| format!("{} ({})", keys::label(code), keys::code_name(code))),
            release_delay_ms: self.cfg.release_delay_ms,
            sound_cues: self.cfg.sound_cues,
            cue_volume: self.cfg.cue_volume,
            window_mode: self.window_mode,
        }
    }

    fn publish(&mut self) {
        let status = self.status();
        if self.last_published.as_ref() == Some(&status) {
            return;
        }
        self.shared.publish(&status);
        if let Some(ui) = &self.ui {
            let _ = ui.send(UiEvent::Status(Box::new(status.clone())));
        }
        self.last_published = Some(status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_status_has_one_shortcut() {
        let status = Status::default();
        assert!(status.enabled);
        assert_eq!(status.binds.len(), 1);
        assert_eq!(status.binds[0].shortcut, "Mouse 5 (Forward)");
        assert_eq!(status.binds[0].mics, MicSelection::All);
        assert_eq!(status.bind, "Mouse 5 (Forward)");
        assert!(!status.input_ok);
        assert_eq!(status.window_mode, WindowMode::Tiling);
        let json = serde_json::to_value(&status).expect("json");
        assert_eq!(json["window_mode"], "tiling");
        assert!(serde_json::to_string(&status).is_ok());
    }

    #[test]
    fn status_lists_each_shortcut_with_its_held_state() {
        let cfg = Config {
            binds: vec![
                Bind {
                    id: "b1".into(),
                    bind: "KEY_F13".into(),
                    mics: MicSelection::List(vec!["mic-a".into()]),
                    ..Bind::default()
                },
                Bind {
                    id: "b2".into(),
                    bind: "BTN_EXTRA".into(),
                    ..Bind::default()
                },
            ],
            ..Config::default()
        };
        let mut held = HashSet::new();
        held.insert("b2".to_string());
        let binds: Vec<BindStatus> = cfg
            .binds
            .iter()
            .map(|bind| BindStatus {
                id: bind.id.clone(),
                bind: bind.bind_label(),
                bind_code: bind.bind_code(),
                modifiers: bind.modifiers.clone(),
                shortcut: bind.shortcut(),
                mics: bind.mics.clone(),
                held: held.contains(&bind.id),
            })
            .collect();
        assert!(!binds[0].held);
        assert!(binds[1].held);
        let json = serde_json::to_value(&binds).unwrap();
        assert_eq!(json[0]["mics"], serde_json::json!(["mic-a"]));
        assert_eq!(json[1]["mics"], serde_json::json!("all"));
    }

    fn source(name: &str, is_virtual: bool, is_monitor: bool) -> SourceEntry {
        SourceEntry {
            name: name.into(),
            description: name.into(),
            is_virtual,
            is_monitor,
            muted: false,
        }
    }

    #[test]
    fn meter_prefers_the_physical_input_behind_a_filter_source() {
        let sources = vec![
            source("hushmic_source", true, false),
            source("alsa_input.usb-mic", false, false),
            source("auto_null.monitor", false, true),
        ];
        let default = Some("hushmic_source".to_string());
        assert_eq!(
            pick_meter_source(&None, &sources, &default).as_deref(),
            Some("alsa_input.usb-mic"),
            "the physical input feeding the filter source"
        );
        // An explicit choice wins, even a virtual one.
        assert_eq!(
            pick_meter_source(&Some("hushmic_source".into()), &sources, &default).as_deref(),
            Some("hushmic_source")
        );
    }

    #[test]
    fn meter_falls_back_to_the_default_source() {
        let sources = vec![
            source("hushmic_source", true, false),
            source("auto_null.monitor", false, true),
        ];
        let default = Some("hushmic_source".to_string());
        assert_eq!(
            pick_meter_source(&None, &sources, &default).as_deref(),
            Some("hushmic_source")
        );
        assert_eq!(pick_meter_source(&None, &[], &None), None);
        assert_eq!(
            pick_meter_source(&None, &[source("m", false, true)], &None),
            None,
            "monitors are never metered"
        );
    }

    #[test]
    fn shared_remembers_and_fans_out() {
        let shared = Shared::new();
        let (tx, rx) = mpsc::channel();
        shared.subscribe(tx);
        assert!(rx.try_recv().is_err());

        let status = Status::default();
        shared.publish(&status);
        match rx.try_recv() {
            Ok(WatchEvent::Status(received)) => assert_eq!(*received, status),
            other => panic!("unexpected event: {other:?}"),
        }
        assert_eq!(shared.latest(), Some(status.clone()));

        let (tx2, rx2) = mpsc::channel();
        shared.subscribe(tx2);
        match rx2.try_recv() {
            Ok(WatchEvent::Status(received)) => assert_eq!(*received, status),
            other => panic!("unexpected event: {other:?}"),
        }

        let frame = LevelFrame {
            level: 0.5,
            peak: 0.75,
        };
        shared.publish_level(frame);
        match rx.try_recv() {
            Ok(WatchEvent::Level(received)) => assert_eq!(received, frame),
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn shared_drops_dead_watchers() {
        let shared = Shared::new();
        let (tx, rx) = mpsc::channel();
        shared.subscribe(tx);
        drop(rx);
        shared.publish(&Status::default());
        let inner = shared.inner.lock().unwrap();
        assert!(inner.watchers.is_empty());
    }
}
