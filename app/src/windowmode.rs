//! Tiling or floating window behaviour, detected from the session.
//!
//! A tiling compositor wants a plain resizable toplevel with no size hints so
//! it can place it. A floating desktop wants a normal decorated window with a
//! sensible default size.

use serde::Serialize;

/// Env override for testing only: `tiling` or `floating`.
pub const ENV_OVERRIDE: &str = "HOLDMIC_WINDOW_MODE";

/// Session variables that only exist on a tiling compositor.
const TILING_SOCKETS: [&str; 4] = [
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
];

/// Desktop names that are tiling. Wayfire, cosmic and labwc are not in the
/// list: they float by default.
const TILING_DESKTOPS: [&str; 13] = [
    "hyprland",
    "sway",
    "i3",
    "niri",
    "river",
    "qtile",
    "bspwm",
    "dwm",
    "awesome",
    "xmonad",
    "herbstluftwm",
    "leftwm",
    "miracle-wm",
];

const DESKTOP_VARS: [&str; 3] = ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    Tiling,
    Floating,
}

impl WindowMode {
    pub fn as_str(self) -> &'static str {
        match self {
            WindowMode::Tiling => "tiling",
            WindowMode::Floating => "floating",
        }
    }
}

/// Detection from the real environment, with the testing override first.
pub fn detect() -> WindowMode {
    if let Some(mode) = std::env::var(ENV_OVERRIDE).ok().as_deref().and_then(parse_override) {
        return mode;
    }
    detect_from(|name| std::env::var(name).ok())
}

fn parse_override(value: &str) -> Option<WindowMode> {
    match value.trim().to_ascii_lowercase().as_str() {
        "tiling" => Some(WindowMode::Tiling),
        "floating" => Some(WindowMode::Floating),
        _ => None,
    }
}

/// Pure detection over a variable lookup, so the table can be tested.
pub fn detect_from(get: impl Fn(&str) -> Option<String>) -> WindowMode {
    if TILING_SOCKETS
        .iter()
        .any(|name| get(name).map(|value| !value.trim().is_empty()).unwrap_or(false))
    {
        return WindowMode::Tiling;
    }
    for name in DESKTOP_VARS {
        if let Some(value) = get(name) {
            for part in value.split(':') {
                let part = part.trim().to_ascii_lowercase();
                if TILING_DESKTOPS.iter().any(|tiling| *tiling == part) {
                    return WindowMode::Tiling;
                }
            }
        }
    }
    WindowMode::Floating
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn hyprland_and_sway_are_tiling() {
        assert_eq!(
            detect_from(env(&[("HYPRLAND_INSTANCE_SIGNATURE", "abc")])),
            WindowMode::Tiling
        );
        assert_eq!(detect_from(env(&[("SWAYSOCK", "/run/user/1000/sway.sock")])), WindowMode::Tiling);
        assert_eq!(detect_from(env(&[("I3SOCK", "/run/i3.sock")])), WindowMode::Tiling);
        assert_eq!(detect_from(env(&[("NIRI_SOCKET", "/run/niri.sock")])), WindowMode::Tiling);
    }

    #[test]
    fn desktop_names_are_checked_case_insensitively_and_per_part() {
        assert_eq!(detect_from(env(&[("XDG_CURRENT_DESKTOP", "Hyprland")])), WindowMode::Tiling);
        assert_eq!(
            detect_from(env(&[("XDG_CURRENT_DESKTOP", "sway:something")])),
            WindowMode::Tiling
        );
        assert_eq!(detect_from(env(&[("DESKTOP_SESSION", "i3")])), WindowMode::Tiling);
    }

    #[test]
    fn floating_desktops_stay_floating() {
        assert_eq!(detect_from(env(&[("XDG_CURRENT_DESKTOP", "GNOME")])), WindowMode::Floating);
        assert_eq!(detect_from(env(&[("XDG_CURRENT_DESKTOP", "KDE")])), WindowMode::Floating);
        assert_eq!(detect_from(env(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")])), WindowMode::Floating);
        assert_eq!(detect_from(env(&[("DESKTOP_SESSION", "xfce")])), WindowMode::Floating);
        assert_eq!(detect_from(env(&[("DESKTOP_SESSION", "cinnamon")])), WindowMode::Floating);
    }

    #[test]
    fn empty_environment_is_floating() {
        assert_eq!(detect_from(env(&[])), WindowMode::Floating);
        assert_eq!(detect_from(env(&[("SWAYSOCK", "  ")])), WindowMode::Floating);
    }

    #[test]
    fn the_testing_override_wins() {
        assert_eq!(parse_override("tiling"), Some(WindowMode::Tiling));
        assert_eq!(parse_override(" Floating "), Some(WindowMode::Floating));
        assert_eq!(parse_override("nope"), None);
    }
}
