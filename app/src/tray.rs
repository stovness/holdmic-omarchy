//! StatusNotifierItem tray icon.
//!
//! Shows three states (live, muted, push-to-talk off) and a menu with the
//! master switch, "Open HoldMic" and "Quit". Left click opens the menu
//! (`ItemIsMenu`); hosts that call `activate` instead need a double click to
//! open the window.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Category, MenuItem, ToolTip};

use crate::engine::{Msg, Status};
use crate::icons;

/// Two activations closer together than this open the window.
const DOUBLE_ACTIVATE: Duration = Duration::from_millis(400);

/// Actions the tray asks the UI to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    Show,
    Quit,
}

/// Icon and tooltip variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Live,
    Muted,
    Off,
}

impl TrayState {
    pub fn of(status: &Status) -> Self {
        if !status.enabled {
            TrayState::Off
        } else if status.live {
            TrayState::Live
        } else {
            TrayState::Muted
        }
    }

    fn description(self, shortcut: &str) -> String {
        match self {
            TrayState::Live => "live: the microphone is on".to_string(),
            TrayState::Muted => format!("muted. hold {shortcut} to talk."),
            TrayState::Off => "push to talk is off: the microphone stays live".to_string(),
        }
    }
}

pub struct TrayItem {
    state: TrayState,
    enabled: bool,
    shortcut: String,
    tooltip: String,
    engine: Sender<Msg>,
    ui: async_channel::Sender<UiAction>,
    last_activate: Option<Instant>,
}

impl ksni::Tray for TrayItem {
    /// Left click opens the menu; hosts that call `activate` still get the
    /// double-click shortcut below.
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "holdmic".into()
    }

    fn title(&self) -> String {
        "holdmic".into()
    }

    fn category(&self) -> Category {
        Category::Hardware
    }

    fn icon_name(&self) -> String {
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        icons::tray_pixmaps(self.state)
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "holdmic".into(),
            description: self.tooltip.clone(),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let now = Instant::now();
        let double = self
            .last_activate
            .map(|last| now.duration_since(last) < DOUBLE_ACTIVATE)
            .unwrap_or(false);
        self.last_activate = Some(now);
        if double {
            self.last_activate = None;
            let _ = self.ui.try_send(UiAction::Show);
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let engine = self.engine.clone();
        let show = self.ui.clone();
        let quit = self.ui.clone();
        vec![
            CheckmarkItem {
                label: "push to talk".into(),
                checked: self.enabled,
                activate: Box::new(move |_| {
                    let _ = engine.send(Msg::Toggle);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "open holdmic".into(),
                activate: Box::new(move |_| {
                    let _ = show.try_send(UiAction::Show);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "quit".into(),
                activate: Box::new(move |_| {
                    let _ = quit.try_send(UiAction::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Live tray handle.
pub struct Tray {
    handle: Handle<TrayItem>,
}

impl Tray {
    /// Start the tray. A missing status notifier host is not fatal.
    pub fn spawn(engine: Sender<Msg>, ui: async_channel::Sender<UiAction>, status: &Status) -> Option<Tray> {
        let item = TrayItem {
            state: TrayState::of(status),
            enabled: status.enabled,
            shortcut: status.shortcut.clone(),
            tooltip: TrayState::of(status).description(&status.shortcut),
            engine,
            ui,
            last_activate: None,
        };
        match item.assume_sni_available(true).spawn() {
            Ok(handle) => Some(Tray { handle }),
            Err(err) => {
                eprintln!("tray unavailable: {err}");
                None
            }
        }
    }

    /// Push a new state to the host.
    pub fn update(&self, status: &Status) {
        let state = TrayState::of(status);
        let enabled = status.enabled;
        let shortcut = status.shortcut.clone();
        let tooltip = state.description(&shortcut);
        self.handle.update(move |item| {
            item.state = state;
            item.enabled = enabled;
            item.shortcut = shortcut;
            item.tooltip = tooltip;
        });
    }

    pub fn shutdown(&self) {
        self.handle.shutdown().wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(enabled: bool, live: bool) -> Status {
        Status {
            enabled,
            live,
            ..Status::default()
        }
    }

    #[test]
    fn states_follow_status() {
        assert_eq!(TrayState::of(&status(true, false)), TrayState::Muted);
        assert_eq!(TrayState::of(&status(true, true)), TrayState::Live);
        assert_eq!(TrayState::of(&status(false, true)), TrayState::Off);
        assert_eq!(TrayState::of(&status(false, false)), TrayState::Off);
    }

    #[test]
    fn tooltip_mentions_the_shortcut() {
        let text = TrayState::Muted.description("Ctrl+F13");
        assert!(text.contains("Ctrl+F13"), "{text}");
        assert!(text.starts_with("muted"), "{text}");
        assert!(TrayState::Live.description("x").starts_with("live"));
        assert!(TrayState::Off.description("x").contains("off"));
    }
}
