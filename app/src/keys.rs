//! evdev key codes, human labels and modifier handling.

use std::collections::HashSet;
use std::str::FromStr;

use evdev::KeyCode;

/// Default binding: the rear side button ("forward") found on most mice.
pub const DEFAULT_BIND: u16 = KeyCode::BTN_EXTRA.code();

/// Modifier names accepted in the config and shown in the UI.
pub const MODIFIERS: [&str; 4] = ["ctrl", "alt", "shift", "super"];

/// evdev name for a code (`KEY_F13`, `BTN_EXTRA`), or the decimal number when
/// the code has no name in the kernel headers.
pub fn code_name(code: u16) -> String {
    match evdev_name(code) {
        Some(name) => name.to_string(),
        None => code.to_string(),
    }
}

/// Parse a config binding back into a code.
pub fn parse_code(name: &str) -> Option<u16> {
    let name = name.trim();
    if let Ok(code) = KeyCode::from_str(name) {
        return Some(code.code());
    }
    if let Some(hex) = name.strip_prefix("0x") {
        return u16::from_str_radix(hex, 16).ok();
    }
    name.parse::<u16>().ok()
}

fn evdev_name(code: u16) -> Option<String> {
    let debug = format!("{:?}", KeyCode::new(code));
    if debug.starts_with("unknown key:") {
        None
    } else {
        Some(debug)
    }
}

/// Human label for a code: "Mouse 5 (Forward)", "F13", "Left Ctrl".
pub fn label(code: u16) -> String {
    const MOUSE: [(u16, &str); 8] = [
        (0x110, "Mouse 1"),
        (0x111, "Mouse 2"),
        (0x112, "Mouse 3"),
        (0x113, "Mouse 4 (Back)"),
        (0x114, "Mouse 5 (Forward)"),
        (0x115, "Mouse 6 (Forward)"),
        (0x116, "Mouse 7 (Back)"),
        (0x117, "Mouse 8 (Task)"),
    ];
    if let Some((_, label)) = MOUSE.iter().find(|(c, _)| *c == code) {
        return (*label).to_string();
    }
    // Extra mouse buttons above BTN_TASK keep their kernel order.
    if (0x118..=0x11f).contains(&code) {
        return format!("Mouse {}", code - 0x118 + 9);
    }
    if (0x120..=0x12f).contains(&code) {
        return format!("Gamepad button {}", code - 0x120 + 1);
    }
    match evdev_name(code) {
        Some(name) => pretty(&name),
        None => format!("Code {code}"),
    }
}

fn pretty(evdev: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("KEY_ESC", "Esc"),
        ("KEY_TAB", "Tab"),
        ("KEY_CAPSLOCK", "Caps Lock"),
        ("KEY_LEFTSHIFT", "Left Shift"),
        ("KEY_RIGHTSHIFT", "Right Shift"),
        ("KEY_LEFTCTRL", "Left Ctrl"),
        ("KEY_RIGHTCTRL", "Right Ctrl"),
        ("KEY_LEFTALT", "Left Alt"),
        ("KEY_RIGHTALT", "Right Alt"),
        ("KEY_LEFTMETA", "Left Super"),
        ("KEY_RIGHTMETA", "Right Super"),
        ("KEY_SPACE", "Space"),
        ("KEY_ENTER", "Enter"),
        ("KEY_KPENTER", "Numpad Enter"),
        ("KEY_BACKSPACE", "Backspace"),
        ("KEY_DELETE", "Delete"),
        ("KEY_INSERT", "Insert"),
        ("KEY_HOME", "Home"),
        ("KEY_END", "End"),
        ("KEY_PAGEUP", "Page Up"),
        ("KEY_PAGEDOWN", "Page Down"),
        ("KEY_UP", "Up"),
        ("KEY_DOWN", "Down"),
        ("KEY_LEFT", "Left"),
        ("KEY_RIGHT", "Right"),
        ("KEY_SYSRQ", "Print Screen"),
        ("KEY_PAUSE", "Pause"),
        ("KEY_SCROLLLOCK", "Scroll Lock"),
        ("KEY_NUMLOCK", "Num Lock"),
        ("KEY_COMPOSE", "Menu"),
        ("KEY_MINUS", "-"),
        ("KEY_EQUAL", "="),
        ("KEY_LEFTBRACE", "["),
        ("KEY_RIGHTBRACE", "]"),
        ("KEY_SEMICOLON", ";"),
        ("KEY_APOSTROPHE", "'"),
        ("KEY_GRAVE", "`"),
        ("KEY_BACKSLASH", "\\"),
        ("KEY_COMMA", ","),
        ("KEY_DOT", "."),
        ("KEY_SLASH", "/"),
        ("KEY_102ND", "\\"),
        ("KEY_KPASTERISK", "Numpad *"),
        ("KEY_KPMINUS", "Numpad -"),
        ("KEY_KPPLUS", "Numpad +"),
        ("KEY_KPSLASH", "Numpad /"),
        ("KEY_KPDOT", "Numpad ."),
        ("KEY_KP0", "Numpad 0"),
        ("KEY_KP1", "Numpad 1"),
        ("KEY_KP2", "Numpad 2"),
        ("KEY_KP3", "Numpad 3"),
        ("KEY_KP4", "Numpad 4"),
        ("KEY_KP5", "Numpad 5"),
        ("KEY_KP6", "Numpad 6"),
        ("KEY_KP7", "Numpad 7"),
        ("KEY_KP8", "Numpad 8"),
        ("KEY_KP9", "Numpad 9"),
        ("KEY_MUTE", "Mute"),
        ("KEY_VOLUMEUP", "Volume Up"),
        ("KEY_VOLUMEDOWN", "Volume Down"),
        ("KEY_PLAYPAUSE", "Play/Pause"),
        ("KEY_NEXTSONG", "Next Track"),
        ("KEY_PREVIOUSSONG", "Previous Track"),
        ("KEY_STOPCD", "Stop"),
        ("KEY_MICMUTE", "Mic Mute"),
        ("KEY_BRIGHTNESSUP", "Brightness Up"),
        ("KEY_BRIGHTNESSDOWN", "Brightness Down"),
        ("KEY_CALC", "Calculator"),
        ("KEY_MAIL", "Mail"),
        ("KEY_HOMEPAGE", "Home Page"),
        ("KEY_BACK", "Browser Back"),
        ("KEY_FORWARD", "Browser Forward"),
        ("KEY_REFRESH", "Browser Refresh"),
        ("KEY_SEARCH", "Search"),
        ("KEY_SLEEP", "Sleep"),
        ("KEY_WAKEUP", "Wake Up"),
        ("KEY_POWER", "Power"),
        ("KEY_PRINT", "Print"),
        ("KEY_UNDO", "Undo"),
        ("KEY_AGAIN", "Redo"),
        ("KEY_PROPS", "Properties"),
        ("KEY_FRONT", "Front"),
        ("KEY_COPY", "Copy"),
        ("KEY_OPEN", "Open"),
        ("KEY_PASTE", "Paste"),
        ("KEY_CUT", "Cut"),
        ("KEY_HELP", "Help"),
        ("KEY_FIND", "Find"),
        ("KEY_ZOOMIN", "Zoom In"),
        ("KEY_ZOOMOUT", "Zoom Out"),
        ("KEY_KPCOMMA", "Numpad ,"),
        ("KEY_KPEQUAL", "Numpad ="),
        ("KEY_RO", "Romaji"),
        ("KEY_KATAKANA", "Katakana"),
        ("KEY_HANGEUL", "Hangul"),
        ("KEY_HANJA", "Hanja"),
        ("KEY_YEN", "Yen"),
        ("KEY_HENKAN", "Henkan"),
        ("KEY_MUHENKAN", "Muhenkan"),
    ];
    if let Some((_, label)) = NAMES.iter().find(|(name, _)| *name == evdev) {
        return (*label).to_string();
    }
    let short = evdev
        .strip_prefix("KEY_")
        .or_else(|| evdev.strip_prefix("BTN_"))
        .unwrap_or(evdev);
    if short.len() == 1 {
        return short.to_string();
    }
    // F1..F24 keep their kernel spelling.
    if let Some(num) = short.strip_prefix('F') {
        if !num.is_empty() && num.len() <= 2 && num.chars().all(|c| c.is_ascii_digit()) {
            return short.to_string();
        }
    }
    if short.len() <= 4 && !short.contains('_') {
        return short.to_string();
    }
    short
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars.flat_map(|c| c.to_lowercase())).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Canonical name for a modifier string, if it is one.
pub fn normalize_modifier(name: &str) -> Option<&'static str> {
    let lowered = name.trim().to_ascii_lowercase();
    MODIFIERS.iter().copied().find(|m| *m == lowered)
}

/// Codes that count as the given modifier, both sides.
pub fn modifier_codes(modifier: &str) -> &'static [u16] {
    const CTRL: [u16; 2] = [KeyCode::KEY_LEFTCTRL.code(), KeyCode::KEY_RIGHTCTRL.code()];
    const ALT: [u16; 2] = [KeyCode::KEY_LEFTALT.code(), KeyCode::KEY_RIGHTALT.code()];
    const SHIFT: [u16; 2] = [KeyCode::KEY_LEFTSHIFT.code(), KeyCode::KEY_RIGHTSHIFT.code()];
    const SUPER: [u16; 2] = [KeyCode::KEY_LEFTMETA.code(), KeyCode::KEY_RIGHTMETA.code()];
    match modifier {
        "ctrl" => &CTRL,
        "alt" => &ALT,
        "shift" => &SHIFT,
        "super" => &SUPER,
        _ => &[],
    }
}

/// True when every required modifier is down (either side counts).
pub fn modifiers_held(held: &HashSet<u16>, modifiers: &[String]) -> bool {
    modifiers.iter().all(|m| {
        let codes = modifier_codes(m);
        !codes.is_empty() && codes.iter().any(|code| held.contains(code))
    })
}

/// True when the pressed code is one of the modifiers itself.
pub fn is_modifier(code: u16) -> bool {
    MODIFIERS
        .iter()
        .any(|m| modifier_codes(m).contains(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bind_round_trips() {
        assert_eq!(parse_code("BTN_EXTRA"), Some(DEFAULT_BIND));
        assert_eq!(code_name(DEFAULT_BIND), "BTN_EXTRA");
        assert_eq!(label(DEFAULT_BIND), "Mouse 5 (Forward)");
    }

    #[test]
    fn mouse_labels() {
        assert_eq!(label(0x110), "Mouse 1");
        assert_eq!(label(0x113), "Mouse 4 (Back)");
        assert_eq!(label(0x116), "Mouse 7 (Back)");
        assert_eq!(label(0x118), "Mouse 9");
    }

    #[test]
    fn keyboard_labels() {
        assert_eq!(label(KeyCode::KEY_ESC.code()), "Esc");
        assert_eq!(label(KeyCode::KEY_F13.code()), "F13");
        assert_eq!(label(KeyCode::KEY_A.code()), "A");
        assert_eq!(label(KeyCode::KEY_1.code()), "1");
        assert_eq!(label(KeyCode::KEY_RIGHTCTRL.code()), "Right Ctrl");
        assert_eq!(label(KeyCode::KEY_CAPSLOCK.code()), "Caps Lock");
        assert_eq!(label(KeyCode::KEY_KP5.code()), "Numpad 5");
        assert_eq!(label(KeyCode::KEY_LEFTMETA.code()), "Left Super");
    }

    #[test]
    fn unknown_codes_do_not_panic() {
        assert_eq!(label(0xfffe), "Code 65534");
        assert_eq!(code_name(0xfffe), "65534");
        assert_eq!(parse_code("65534"), Some(0xfffe));
        assert_eq!(parse_code("0xfffe"), Some(0xfffe));
        assert_eq!(parse_code("KEY_NOPE"), None);
    }

    #[test]
    fn modifiers_match_any_side() {
        let mut held = HashSet::new();
        held.insert(KeyCode::KEY_RIGHTCTRL.code());
        let mods = vec!["ctrl".to_string()];
        assert!(modifiers_held(&held, &mods));
        let mods = vec!["ctrl".to_string(), "shift".to_string()];
        assert!(!modifiers_held(&held, &mods));
        held.insert(KeyCode::KEY_LEFTSHIFT.code());
        assert!(modifiers_held(&held, &mods));
        assert!(modifiers_held(&held, &[]));
    }

    #[test]
    fn modifier_names_are_canonical() {
        assert_eq!(normalize_modifier("Ctrl"), Some("ctrl"));
        assert_eq!(normalize_modifier(" SUPER "), Some("super"));
        assert_eq!(normalize_modifier("hyper"), None);
        assert!(is_modifier(KeyCode::KEY_LEFTALT.code()));
        assert!(!is_modifier(KeyCode::KEY_A.code()));
    }
}
