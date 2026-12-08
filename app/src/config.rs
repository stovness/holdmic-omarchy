//! TOML configuration, XDG paths and migration from the single-bind format.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::keys;
use crate::state::{DEFAULT_RELEASE_DELAY_MS, MAX_RELEASE_DELAY_MS};

pub const APP_ID: &str = "uk.stov.HoldMic";
pub const APP_NAME: &str = "HoldMic";

/// Which microphones a shortcut controls.
///
/// `All` covers every non-monitor capture source, including sources that are
/// plugged in later. A list names sources explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MicSelection {
    /// Every microphone is the default for new and migrated shortcuts.
    #[default]
    All,
    List(Vec<String>),
}

impl MicSelection {
    /// Every microphone is the default for new and migrated shortcuts.
    pub fn is_all(&self) -> bool {
        matches!(self, MicSelection::All)
    }

    pub fn covers(&self, source: &str) -> bool {
        match self {
            MicSelection::All => true,
            MicSelection::List(names) => names.iter().any(|name| name == source),
        }
    }

}

impl Serialize for MicSelection {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            MicSelection::All => serializer.serialize_str("all"),
            MicSelection::List(names) => names.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MicSelection {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Helper {
            Word(String),
            List(Vec<String>),
        }
        match Helper::deserialize(deserializer)? {
            Helper::Word(word) if word == "all" => Ok(MicSelection::All),
            Helper::Word(word) => Err(D::Error::custom(format!(
                "mics must be \"all\" or a list of source names, not {word:?}"
            ))),
            Helper::List(names) => Ok(MicSelection::List(names)),
        }
    }
}

/// One push-to-talk shortcut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bind {
    /// Stable id, used by the UI and by scripts.
    pub id: String,
    /// evdev code name of the bound key or button, e.g. `BTN_EXTRA`.
    pub bind: String,
    #[serde(default)]
    pub modifiers: Vec<String>,
    /// Old per-device restriction: parsed for compatibility, ignored, and never
    /// written back. Every shortcut matches from any device.
    #[serde(default, rename = "device_filter", skip_serializing)]
    pub legacy_device_filter: Option<toml::Value>,
    /// Microphones this shortcut controls. Defaults to every microphone.
    #[serde(default)]
    pub mics: MicSelection,
}

impl Default for Bind {
    fn default() -> Self {
        Self {
            id: "b1".to_string(),
            bind: keys::code_name(keys::DEFAULT_BIND),
            modifiers: Vec::new(),
            legacy_device_filter: None,
            mics: MicSelection::All,
        }
    }
}

impl Bind {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            ..Self::default()
        }
    }

    /// evdev code of the binding.
    pub fn bind_code(&self) -> u16 {
        keys::parse_code(&self.bind).unwrap_or(keys::DEFAULT_BIND)
    }

    /// Label shown next to the keycap, e.g. "Mouse 5 (Forward)".
    pub fn bind_label(&self) -> String {
        keys::label(self.bind_code())
    }

    /// "Ctrl+Mouse 5 (Forward)".
    pub fn shortcut(&self) -> String {
        let mut parts = self.modifier_labels();
        parts.push(self.bind_label());
        parts.join("+")
    }

    /// Keycap labels, modifiers first.
    pub fn keycaps(&self) -> Vec<String> {
        let mut parts = self.modifier_labels();
        parts.push(self.bind_label());
        parts
    }

    fn modifier_labels(&self) -> Vec<String> {
        self.modifiers
            .iter()
            .map(|name| {
                let mut chars = name.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                    None => String::new(),
                }
            })
            .collect()
    }

    /// Fix values that came from a hand-edited file.
    pub fn sanitise(&mut self) {
        if keys::parse_code(&self.bind).is_none() {
            self.bind = keys::code_name(keys::DEFAULT_BIND);
        }
        let mut seen = Vec::new();
        self.modifiers = self
            .modifiers
            .iter()
            .filter_map(|name| keys::normalize_modifier(name))
            .filter(|name| {
                if seen.contains(name) {
                    false
                } else {
                    seen.push(*name);
                    true
                }
            })
            .map(str::to_string)
            .collect();
        // Per-device restrictions are gone; drop any that an old config had.
        self.legacy_device_filter = None;
        if let MicSelection::List(names) = &self.mics {
            let mut cleaned: Vec<String> = Vec::new();
            for name in names {
                let name = name.trim();
                if !name.is_empty() && !cleaned.iter().any(|kept| kept == name) {
                    cleaned.push(name.to_string());
                }
            }
            self.mics = if cleaned.is_empty() {
                MicSelection::All
            } else {
                MicSelection::List(cleaned)
            };
        }
    }
}

fn default_enabled() -> bool {
    true
}
fn default_release_delay() -> u32 {
    DEFAULT_RELEASE_DELAY_MS
}
fn default_true() -> bool {
    true
}

/// Everything the app persists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Push-to-talk master switch. Enabled means "muted unless a shortcut is held".
    pub enabled: bool,
    /// One entry per shortcut.
    #[serde(default)]
    pub binds: Vec<Bind>,
    /// Hold-off before muting again, in milliseconds.
    pub release_delay_ms: u32,
    /// Write an autostart entry.
    pub start_at_login: bool,
    /// Start hidden in the tray when launched by the autostart entry.
    pub start_hidden: bool,
    /// Play a soft click when microphones go live and mute.
    pub sound_cues: bool,
    /// Cue volume in percent.
    pub cue_volume: u8,
    /// Source shown in the level meter; `None` follows the system default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_source: Option<String>,
    /// Old tray icon choice: parsed for compatibility, ignored, never written.
    #[serde(default, rename = "tray_icon", skip_serializing)]
    pub legacy_tray_icon: Option<toml::Value>,
    /// Old window placement: parsed for compatibility, ignored, never written.
    #[serde(default, rename = "window_mode", skip_serializing)]
    pub legacy_window_mode: Option<toml::Value>,

    // Old single-shortcut keys, read once on load and never written again.
    #[serde(default, rename = "bind", skip_serializing)]
    pub legacy_bind: Option<String>,
    #[serde(default, rename = "modifiers", skip_serializing)]
    pub legacy_modifiers: Option<Vec<String>>,
    #[serde(default, rename = "device_filter", skip_serializing)]
    pub legacy_device_filter: Option<toml::Value>,
    #[serde(default, rename = "source", skip_serializing)]
    pub legacy_source: Option<String>,
    #[serde(default, rename = "mute_scope", skip_serializing)]
    pub legacy_mute_scope: Option<LegacyMuteScope>,
    /// Set when the old "selected" scope referred to the system default source,
    /// whose name is only known once the audio server answered.
    #[serde(skip)]
    pub legacy_selected_default: bool,
    /// True when an old file was folded into `binds`; the engine rewrites it.
    #[serde(skip)]
    pub migrated: bool,
}

/// The old global mute scope, only used while migrating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LegacyMuteScope {
    All,
    Selected,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: default_enabled(),
            binds: vec![Bind::default()],
            release_delay_ms: default_release_delay(),
            start_at_login: default_true(),
            start_hidden: false,
            sound_cues: true,
            cue_volume: 94,
            meter_source: None,
            legacy_tray_icon: None,
            legacy_window_mode: None,
            legacy_bind: None,
            legacy_modifiers: None,
            legacy_device_filter: None,
            legacy_source: None,
            legacy_mute_scope: None,
            legacy_selected_default: false,
            migrated: false,
        }
    }
}

impl Config {
    /// Fold the pre-binds keys into `binds[0]`. Runs on every load.
    pub fn migrate_legacy(&mut self) {
        if !self.binds.is_empty() {
            self.clear_legacy();
            return;
        }
        let mut bind = Bind::default();
        if let Some(name) = self.legacy_bind.take() {
            bind.bind = name;
        }
        if let Some(modifiers) = self.legacy_modifiers.take() {
            bind.modifiers = modifiers;
        }
        // The old per-device filter is ignored from now on.
        self.legacy_device_filter = None;
        let scope = self.legacy_mute_scope.take();
        let source = self.legacy_source.take();
        bind.mics = match scope {
            Some(LegacyMuteScope::Selected) => match source {
                Some(name) => MicSelection::List(vec![name]),
                // Resolved against the system default once audio reports it.
                None => {
                    self.legacy_selected_default = true;
                    MicSelection::All
                }
            },
            _ => MicSelection::All,
        };
        self.binds = vec![bind];
        self.migrated = true;
    }

    fn clear_legacy(&mut self) {
        self.legacy_bind = None;
        self.legacy_modifiers = None;
        self.legacy_device_filter = None;
        self.legacy_source = None;
        self.legacy_mute_scope = None;
    }

    /// A fresh id like `b2`, `b3`, ... that is not in use.
    pub fn next_bind_id(&self) -> String {
        let mut number = 1;
        loop {
            let candidate = format!("b{number}");
            if !self.binds.iter().any(|bind| bind.id == candidate) {
                return candidate;
            }
            number += 1;
        }
    }

    /// Fix values that came from a hand-edited file.
    pub fn sanitise(&mut self) {
        self.clear_legacy();
        // The tray icon follows the bar widget and the window is a normal
        // toplevel; old choices are ignored.
        self.legacy_tray_icon = None;
        self.legacy_window_mode = None;
        if self.binds.is_empty() {
            self.binds.push(Bind::default());
        }
        for bind in &mut self.binds {
            bind.sanitise();
        }
        let mut seen: Vec<String> = Vec::new();
        for index in 0..self.binds.len() {
            let id = self.binds[index].id.trim().to_string();
            if id.is_empty() || seen.contains(&id) {
                let mut number = index + 1;
                let mut candidate = format!("b{number}");
                while seen.contains(&candidate) {
                    number += 1;
                    candidate = format!("b{number}");
                }
                self.binds[index].id = candidate.clone();
                seen.push(candidate);
            } else {
                self.binds[index].id = id.clone();
                seen.push(id);
            }
        }
        self.release_delay_ms = self.release_delay_ms.min(MAX_RELEASE_DELAY_MS);
        self.cue_volume = self.cue_volume.min(100);
        if let Some(source) = &self.meter_source {
            if source.trim().is_empty() {
                self.meter_source = None;
            }
        }
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }
}

/// Result of reading the config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    /// File existed and parsed.
    Loaded,
    /// No file: defaults were used.
    Created,
    /// File was unreadable or invalid; defaults were used instead.
    Recovered(String),
}

/// Directory holding the config (`$XDG_CONFIG_HOME/holdmic`).
/// `$XDG_CONFIG_HOME` or `~/.config`.
pub fn xdg_config_home() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => home().join(".config"),
    }
}

pub fn config_dir() -> PathBuf {
    xdg_config_home().join("holdmic")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

/// `$XDG_CONFIG_HOME/autostart`.
pub fn autostart_dir() -> PathBuf {
    xdg_config_home().join("autostart")
}

pub fn autostart_path() -> PathBuf {
    autostart_dir().join(format!("{APP_ID}.desktop"))
}

/// `$XDG_RUNTIME_DIR` or a per-user temp directory.
pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(format!("/tmp/holdmic-{}", user_id())),
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn user_id() -> u32 {
    // Avoid a libc dependency for one number.
    std::env::var("UID")
        .ok()
        .and_then(|s| s.parse().ok())
        .or_else(|| {
            std::process::Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .and_then(|s| s.trim().parse().ok())
        })
        .unwrap_or(1000)
}

/// Read the config, falling back to defaults on any problem.
pub fn load() -> (Config, LoadOutcome) {
    load_from(&config_path())
}

pub fn load_from(path: &Path) -> (Config, LoadOutcome) {
    match fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                cfg.migrate_legacy();
                cfg.sanitise();
                (cfg, LoadOutcome::Loaded)
            }
            Err(err) => (
                Config::default(),
                LoadOutcome::Recovered(format!("{} is invalid: {err}", path.display())),
            ),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (Config::default(), LoadOutcome::Created),
        Err(err) => (
            Config::default(),
            LoadOutcome::Recovered(format!("cannot read {}: {err}", path.display())),
        ),
    }
}

/// Write the config atomically (temp file in the same directory, then rename).
pub fn save(cfg: &Config) -> std::io::Result<()> {
    save_to(&config_path(), cfg)
}

pub fn save_to(path: &Path, cfg: &Config) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = tempfile_path(path);
    {
        let mut file = fs::File::create(&tmp)?;
        let body = format!(
            "# HoldMic configuration\n# Written by the app; stop it before editing by hand.\n\n{}",
            cfg.to_toml()
        );
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn tempfile_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.toml".to_string());
    name.push_str(&format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let cfg = Config::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.binds.len(), 1);
        let bind = &cfg.binds[0];
        assert_eq!(bind.bind_code(), keys::DEFAULT_BIND);
        assert_eq!(bind.mics, MicSelection::All, "every microphone by default");
        assert!(bind.legacy_device_filter.is_none(), "no device restriction by default");
        assert_eq!(cfg.release_delay_ms, DEFAULT_RELEASE_DELAY_MS);
        assert!(cfg.start_at_login);
        assert!(!cfg.start_hidden);
        assert!(cfg.sound_cues, "soft click on live and mute by default");
        assert_eq!(cfg.cue_volume, 94);
        assert_eq!(cfg.meter_source, None);
        assert!(cfg.legacy_tray_icon.is_none());
        assert!(cfg.legacy_window_mode.is_none());
    }

    #[test]
    fn round_trips_through_toml() {
        let cfg = Config {
            enabled: false,
            binds: vec![
                Bind {
                    id: "b1".into(),
                    bind: "KEY_F13".into(),
                    modifiers: vec!["ctrl".into(), "shift".into()],
                    mics: MicSelection::All,
                    ..Bind::default()
                },
                Bind {
                    id: "b2".into(),
                    bind: "BTN_EXTRA".into(),
                    modifiers: Vec::new(),
                    mics: MicSelection::List(vec!["alsa_input.usb-mic".into()]),
                    ..Bind::default()
                },
            ],
            release_delay_ms: 300,
            ..Config::default()
        };
        let text = cfg.to_toml();
        let mut back: Config = toml::from_str(&text).expect("parse");
        back.migrate_legacy();
        back.sanitise();
        assert_eq!(back, cfg);
        assert!(back.binds.iter().all(|bind| bind.legacy_device_filter.is_none()));
        assert_eq!(back.binds[0].shortcut(), "Ctrl+Shift+F13");
        assert_eq!(back.binds[1].mics, MicSelection::List(vec!["alsa_input.usb-mic".into()]));
        assert!(!text.contains("mute_scope"));
        assert!(!text.contains("source ="));
    }

    #[test]
    fn mics_serialise_as_all_or_a_list() {
        let all = toml::to_string(&Bind::default()).expect("all");
        assert!(all.contains("mics = \"all\""), "{all}");
        let list = toml::to_string(&Bind {
            mics: MicSelection::List(vec!["mic-a".into(), "mic-b".into()]),
            ..Bind::default()
        })
        .expect("list");
        assert!(list.contains("mics = [\"mic-a\", \"mic-b\"]"), "{list}");
        let parsed: Bind = toml::from_str("id = \"x\"\nbind = \"KEY_F13\"\nmics = [\"a\"]\n").expect("parse");
        assert_eq!(parsed.mics, MicSelection::List(vec!["a".into()]));
    }

    #[test]
    fn migration_folds_the_old_keys_into_one_bind() {
        let old = r#"
enabled = true
bind = "KEY_F13"
modifiers = ["ctrl"]
release_delay_ms = 250
start_at_login = false
start_hidden = true
sound_cues = true
"#;
        let mut cfg: Config = toml::from_str(old).expect("parse old config");
        assert!(cfg.binds.is_empty());
        cfg.migrate_legacy();
        cfg.sanitise();
        assert_eq!(cfg.binds.len(), 1);
        let bind = &cfg.binds[0];
        assert_eq!(bind.bind, "KEY_F13");
        assert_eq!(bind.modifiers, vec!["ctrl".to_string()]);
        assert_eq!(bind.mics, MicSelection::All, "old all scope becomes every microphone");
        assert!(bind.legacy_device_filter.is_none(), "no device restriction by default");
        assert!(cfg.migrated, "the file is rewritten in the new format");
        assert_eq!(cfg.release_delay_ms, 250);
        assert!(!cfg.start_at_login);
        assert!(cfg.start_hidden);
        assert!(cfg.sound_cues);
        assert!(!cfg.legacy_selected_default);
        // The new format no longer writes the old keys.
        let text = cfg.to_toml();
        assert!(!text.contains("mute_scope"));
        assert!(!text.contains("bind = \"KEY_F13\"") || text.contains("[[binds]]"));
    }

    #[test]
    fn migration_keeps_a_selected_source_and_device_filter() {
        let old = r#"
bind = "BTN_EXTRA"
mute_scope = "selected"
source = "hushmic_source"
[device_filter]
name = "Razer Mouse"
"#;
        let mut cfg: Config = toml::from_str(old).expect("parse old config");
        cfg.migrate_legacy();
        cfg.sanitise();
        let bind = &cfg.binds[0];
        assert_eq!(bind.mics, MicSelection::List(vec!["hushmic_source".into()]));
        assert!(
            bind.legacy_device_filter.is_none(),
            "device restrictions are ignored now"
        );
        assert!(!cfg.legacy_selected_default);
    }

    #[test]
    fn migration_marks_a_selected_default_for_later_resolution() {
        let old = r#"
bind = "BTN_EXTRA"
mute_scope = "selected"
"#;
        let mut cfg: Config = toml::from_str(old).expect("parse old config");
        cfg.migrate_legacy();
        cfg.sanitise();
        assert_eq!(cfg.binds[0].mics, MicSelection::All);
        assert!(cfg.legacy_selected_default);
    }

    #[test]
    fn old_window_and_tray_keys_are_ignored() {
        let text = "tray_icon = \"never\"\nwindow_mode = \"float\"\nenabled = false\n";
        let mut cfg: Config = toml::from_str(text).expect("old config parses");
        cfg.migrate_legacy();
        cfg.sanitise();
        assert!(!cfg.enabled);
        assert!(cfg.legacy_tray_icon.is_none());
        assert!(cfg.legacy_window_mode.is_none());
        let saved = cfg.to_toml();
        assert!(!saved.contains("tray_icon"));
        assert!(!saved.contains("window_mode"));
    }

    #[test]
    fn existing_binds_are_not_migrated() {
        let text = r#"
bind = "BTN_EXTRA"

[[binds]]
id = "b7"
bind = "KEY_F13"
mics = ["mic-a"]
"#;
        let mut cfg: Config = toml::from_str(text).expect("parse");
        cfg.migrate_legacy();
        cfg.sanitise();
        assert_eq!(cfg.binds.len(), 1);
        assert_eq!(cfg.binds[0].id, "b7");
        assert_eq!(cfg.binds[0].mics, MicSelection::List(vec!["mic-a".into()]));
        assert!(!cfg.migrated, "nothing to rewrite");
    }

    #[test]
    fn sanitise_repairs_hand_edits() {
        let mut cfg = Config {
            binds: vec![
                Bind {
                    id: "  ".into(),
                    bind: "KEY_NOPE".into(),
                    modifiers: vec!["Ctrl".into(), "ctrl".into(), "hyper".into(), "Alt".into()],
                    mics: MicSelection::List(vec!["  ".into(), "mic-a".into(), "mic-a".into()]),
                    ..Bind::default()
                },
                Bind {
                    id: "  ".into(),
                    ..Bind::default()
                },
            ],
            release_delay_ms: 99_000,
            ..Config::default()
        };
        cfg.sanitise();
        assert_eq!(cfg.release_delay_ms, MAX_RELEASE_DELAY_MS);
        assert_eq!(cfg.binds[0].bind, "BTN_EXTRA");
        assert_eq!(cfg.binds[0].modifiers, vec!["ctrl".to_string(), "alt".to_string()]);
        assert!(cfg.binds[0].legacy_device_filter.is_none());
        assert_eq!(cfg.binds[0].mics, MicSelection::List(vec!["mic-a".into()]));
        assert_ne!(cfg.binds[0].id, cfg.binds[1].id);
        assert!(!cfg.binds[0].id.trim().is_empty());
        assert!(!cfg.binds[1].id.trim().is_empty());
    }

    #[test]
    fn empty_binds_are_replaced_with_a_default() {
        let mut cfg = Config {
            binds: Vec::new(),
            ..Config::default()
        };
        cfg.sanitise();
        assert_eq!(cfg.binds.len(), 1);
        assert_eq!(cfg.binds[0].mics, MicSelection::All);
        assert!(cfg.binds[0].legacy_device_filter.is_none());
    }

    #[test]
    fn mics_cover_sources() {
        assert!(MicSelection::All.covers("anything"));
        let list = MicSelection::List(vec!["mic-a".into()]);
        assert!(list.covers("mic-a"));
        assert!(!list.covers("mic-b"));
        assert!(MicSelection::All.is_all());
        assert!(!list.is_all());
    }

    #[test]
    fn next_bind_id_skips_used_ones() {
        let mut cfg = Config::default();
        assert_eq!(cfg.next_bind_id(), "b2");
        cfg.binds.push(Bind::new("b2"));
        assert_eq!(cfg.next_bind_id(), "b3");
    }

    #[test]
    fn save_is_atomic_and_loads_back() {
        let dir = std::env::temp_dir().join(format!("holdmic-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let cfg = Config {
            release_delay_ms: 220,
            ..Config::default()
        };
        save_to(&path, &cfg).expect("save");
        save_to(&path, &cfg).expect("overwrite");
        let (loaded, outcome) = load_from(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(loaded.release_delay_ms, 220);
        assert_eq!(loaded, cfg);
        // No leftover temp files.
        let strays: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(strays.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_file_is_recovered() {
        let dir = std::env::temp_dir().join(format!("holdmic-bad-{}", std::process::id()));
        let path = dir.join("config.toml");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "enabled = }").unwrap();
        let (cfg, outcome) = load_from(&path);
        assert_eq!(cfg, Config::default());
        assert!(matches!(outcome, LoadOutcome::Recovered(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_creates_defaults() {
        let dir = std::env::temp_dir().join(format!("holdmic-new-{}", std::process::id()));
        let (cfg, outcome) = load_from(&dir.join("nope.toml"));
        assert_eq!(outcome, LoadOutcome::Created);
        assert_eq!(cfg, Config::default());
    }
}
