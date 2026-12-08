//! Omarchy theme integration.
//!
//! Omarchy resolves the active theme into a directory with a flat `colors.toml`
//! and an optional `shell.toml`. When that directory exists HoldMic tints
//! libadwaita with those colours, forces light/dark from `mode`, and follows
//! theme switches live by watching the theme directory and its parent.
//!
//! Outside Omarchy (no colours file) nothing is installed and plain libadwaita
//! keeps following the system.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde::Deserialize;

/// Point at a directory with colors.toml for testing; unset in normal use.
pub const ENV_THEME_DIR: &str = "HOLDMIC_OMARCHY_THEME_DIR";

/// Brand colours used when the theme colour is not readable on its background.
pub const BRAND_LIVE: &str = "#2ee59d";
pub const BRAND_MUTED: &str = "#ff5a6e";

/// Called with the active palette, or `None` when there is no Omarchy theme.
pub type ThemeCallback = Rc<dyn Fn(Option<&Palette>)>;

/// Minimum contrast between the badge colour and the window background.
const MIN_CONTRAST: f64 = 3.0;
/// Debounce for theme switch events.
const RELOAD_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

/// The colours HoldMic cares about, all normalised to `#rrggbb`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub mode: Mode,
    pub accent: String,
    pub selection: String,
    pub muted: String,
    pub background: String,
    pub dark_background: String,
    pub darker_background: String,
    pub lighter_background: String,
    pub foreground: String,
    pub dark_foreground: String,
    pub light_foreground: String,
    pub bright_foreground: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
    pub orange: String,
    pub blue: String,
    pub cyan: String,
    pub magenta: String,
    pub font_family: Option<String>,
}

#[derive(Deserialize)]
struct ColoursFile {
    mode: Option<String>,
    accent: Option<String>,
    selection: Option<String>,
    muted: Option<String>,
    background: Option<String>,
    dark_background: Option<String>,
    darker_background: Option<String>,
    lighter_background: Option<String>,
    foreground: Option<String>,
    dark_foreground: Option<String>,
    light_foreground: Option<String>,
    bright_foreground: Option<String>,
    red: Option<String>,
    green: Option<String>,
    yellow: Option<String>,
    orange: Option<String>,
    blue: Option<String>,
    cyan: Option<String>,
    magenta: Option<String>,
}

#[derive(Deserialize)]
struct ShellFile {
    font: Option<FontSection>,
}

#[derive(Deserialize)]
struct FontSection {
    family: Option<String>,
}

impl Palette {
    /// Parse `colors.toml` and the optional `shell.toml` from the same theme.
    pub fn parse(colors: &str, shell: Option<&str>) -> Result<Self, String> {
        let file: ColoursFile =
            toml::from_str(colors).map_err(|err| format!("cannot parse colors.toml: {err}"))?;
        let mode = match file.mode.as_deref() {
            Some("light") => Mode::Light,
            Some("dark") | None => Mode::Dark,
            Some(other) => return Err(format!("unknown theme mode {other:?}")),
        };
        let background = required(file.background, "background")?;
        let foreground = required(file.foreground, "foreground")?;
        let accent = required(file.accent, "accent")?;
        let muted = required(file.muted, "muted")?;
        let selection = optional(file.selection).unwrap_or_else(|| accent.clone());
        let dark_background =
            optional(file.dark_background).unwrap_or_else(|| background.clone());
        let darker_background =
            optional(file.darker_background).unwrap_or_else(|| dark_background.clone());
        let lighter_background =
            optional(file.lighter_background).unwrap_or_else(|| background.clone());
        let dark_foreground = optional(file.dark_foreground).unwrap_or_else(|| foreground.clone());
        let light_foreground =
            optional(file.light_foreground).unwrap_or_else(|| foreground.clone());
        let bright_foreground =
            optional(file.bright_foreground).unwrap_or_else(|| foreground.clone());
        let red = required(file.red, "red")?;
        let green = optional(file.green).unwrap_or_else(|| accent.clone());
        let yellow = optional(file.yellow).unwrap_or_else(|| accent.clone());
        let orange = optional(file.orange).unwrap_or_else(|| accent.clone());
        let blue = optional(file.blue).unwrap_or_else(|| accent.clone());
        let cyan = optional(file.cyan).unwrap_or_else(|| accent.clone());
        let magenta = optional(file.magenta).unwrap_or_else(|| accent.clone());
        let font_family = shell
            .and_then(|text| toml::from_str::<ShellFile>(text).ok())
            .and_then(|file| file.font)
            .and_then(|font| font.family)
            .map(|family| family.trim().to_string())
            .filter(|family| !family.is_empty());

        Ok(Self {
            mode,
            accent,
            selection,
            muted,
            background,
            dark_background,
            darker_background,
            lighter_background,
            foreground,
            dark_foreground,
            light_foreground,
            bright_foreground,
            red,
            green,
            yellow,
            orange,
            blue,
            cyan,
            magenta,
            font_family,
        })
    }

    /// CSS that overrides the libadwaita named colours.
    pub fn css(&self) -> String {
        let shade = format!("alpha({}, 0.4)", self.muted);
        let dim = self.dim_colour();
        let mut css = String::new();
        for (name, value) in [
            ("accent_bg_color", &self.accent),
            ("accent_color", &self.accent),
            ("accent_fg_color", &self.background),
            ("window_bg_color", &self.background),
            ("window_fg_color", &self.foreground),
            ("view_bg_color", &self.dark_background),
            ("view_fg_color", &self.foreground),
            ("card_bg_color", &self.lighter_background),
            ("card_fg_color", &self.foreground),
            ("headerbar_bg_color", &self.lighter_background),
            ("headerbar_fg_color", &self.foreground),
            ("popover_bg_color", &self.lighter_background),
            ("popover_fg_color", &self.foreground),
            ("dialog_bg_color", &self.lighter_background),
            ("dialog_fg_color", &self.foreground),
            ("sidebar_bg_color", &self.dark_background),
            ("sidebar_fg_color", &self.foreground),
            ("secondary_sidebar_bg_color", &self.darker_background),
            ("secondary_sidebar_fg_color", &self.foreground),
            ("selection_bg_color", &self.selection),
            ("selection_fg_color", &self.foreground),
            ("borders", &self.muted),
            ("destructive_bg_color", &self.red),
            ("destructive_color", &self.red),
            ("destructive_fg_color", &self.background),
            ("error_bg_color", &self.red),
            ("error_color", &self.red),
            ("success_bg_color", &self.green),
            ("success_color", &self.green),
            ("success_fg_color", &self.background),
            ("warning_bg_color", &self.yellow),
            ("warning_color", &self.yellow),
            ("warning_fg_color", &self.background),
            ("scrollbar_outline_color", &self.lighter_background),
            // Colours the terminal panel uses directly.
            ("omarchy_bg", &self.background),
            ("omarchy_bg_dark", &self.dark_background),
            ("omarchy_bg_light", &self.lighter_background),
            ("omarchy_fg", &self.foreground),
            ("omarchy_dim", &dim),
            ("omarchy_muted", &self.muted),
            ("omarchy_selection", &self.selection),
            ("omarchy_accent", &self.accent),
            ("omarchy_red", &self.red),
        ] {
            css.push_str(&format!("@define-color {name} {value};\n"));
        }
        css.push_str(&format!("@define-color card_shade_color {shade};\n"));
        css.push_str(&format!("@define-color headerbar_shade_color {shade};\n"));
        css.push_str(&format!("@define-color popover_shade_color {shade};\n"));
        css
    }

    /// Dim text colour, mixed towards the foreground until it reaches 3:1
    /// against the window background.
    pub fn dim_colour(&self) -> String {
        let readable_on_background = |colour: &str| {
            contrast_ratio(colour, &self.background)
                .map(|ratio| ratio >= MIN_CONTRAST)
                .unwrap_or(false)
        };
        if readable_on_background(&self.dark_foreground) {
            return self.dark_foreground.clone();
        }
        let Some(dim) = rgb(&self.dark_foreground) else {
            return self.foreground.clone();
        };
        let Some(fg) = rgb(&self.foreground) else {
            return self.foreground.clone();
        };
        for step in 1..=10 {
            let t = f64::from(step) / 10.0;
            let mixed = format!(
                "#{:02x}{:02x}{:02x}",
                channel_byte(mix(dim.0, fg.0, t)),
                channel_byte(mix(dim.1, fg.1, t)),
                channel_byte(mix(dim.2, fg.2, t))
            );
            if readable_on_background(&mixed) {
                return mixed;
            }
        }
        self.foreground.clone()
    }

    /// Colour for the live badge: the theme accent when it reads well.
    pub fn live_colour(&self) -> String {
        readable(&self.accent, &self.background).unwrap_or_else(|| BRAND_LIVE.to_string())
    }

    /// Colour for the muted badge: the theme red when it reads well.
    pub fn muted_colour(&self) -> String {
        readable(&self.red, &self.background).unwrap_or_else(|| BRAND_MUTED.to_string())
    }
}

fn required(value: Option<String>, name: &str) -> Result<String, String> {
    match value {
        Some(value) => normalise(&value).ok_or_else(|| format!("{name} is not a hex colour: {value}")),
        None => Err(format!("colors.toml is missing {name}")),
    }
}

fn optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| normalise(&value))
}

fn normalise(value: &str) -> Option<String> {
    let hex = value.trim().trim_start_matches('#');
    let expanded = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => hex.to_string(),
        _ => return None,
    };
    if !expanded.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", expanded.to_ascii_lowercase()))
}

/// Parse a `#rrggbb` colour into components in the 0..1 range.
pub fn rgb(value: &str) -> Option<(f64, f64, f64)> {
    let hex = normalise(value)?;
    let channel = |start: usize| u8::from_str_radix(&hex[start..start + 2], 16).ok().map(|v| f64::from(v) / 255.0);
    Some((channel(1)?, channel(3)?, channel(5)?))
}

/// Mix `foreground` into `background` by `amount` (0..1), as a hex colour.
pub fn blend(background: &str, foreground: &str, amount: f64) -> Option<String> {
    let (br, bg, bb) = rgb(background)?;
    let (fr, fg, fb) = rgb(foreground)?;
    let t = amount.clamp(0.0, 1.0);
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        channel_byte(mix(br, fr, t)),
        channel_byte(mix(bg, fg, t)),
        channel_byte(mix(bb, fb, t))
    ))
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn channel_byte(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn relative_luminance(value: &str) -> Option<f64> {
    let (r, g, b) = rgb(value)?;
    let linear = |channel: f64| {
        if channel <= 0.039_28 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b))
}

/// WCAG contrast ratio between two colours.
pub fn contrast_ratio(first: &str, second: &str) -> Option<f64> {
    let a = relative_luminance(first)?;
    let b = relative_luminance(second)?;
    let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
    Some((lighter + 0.05) / (darker + 0.05))
}

/// The colour itself when it is readable on `background`, otherwise `None`.
fn readable(colour: &str, background: &str) -> Option<String> {
    match contrast_ratio(colour, background) {
        Some(ratio) if ratio >= MIN_CONTRAST => Some(colour.to_string()),
        _ => None,
    }
}

/// Directory of the active theme, or `None` outside Omarchy.
pub fn theme_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(ENV_THEME_DIR) {
        let dir = PathBuf::from(dir);
        return dir.is_dir().then_some(dir);
    }
    let home = std::env::var_os("HOME")?;
    let dir = PathBuf::from(home).join(".local/state/omarchy/current/theme");
    dir.is_dir().then_some(dir)
}

/// Read the active theme, if there is one.
pub fn load() -> Option<Palette> {
    let dir = theme_dir()?;
    let colors = std::fs::read_to_string(dir.join("colors.toml")).ok()?;
    let shell = std::fs::read_to_string(dir.join("shell.toml")).ok();
    Palette::parse(&colors, shell.as_deref()).ok()
}

struct Inner {
    provider: gtk::CssProvider,
    installed: Cell<bool>,
    current: RefCell<Option<Palette>>,
    on_change: ThemeCallback,
    pending: RefCell<Option<glib::SourceId>>,
}

/// Keeps the theme applied and watches for switches. Drop it to stop watching.
pub struct Theme {
    // Only held: dropping either stops the provider or the watchers.
    #[allow(dead_code)]
    inner: Rc<Inner>,
    #[allow(dead_code)]
    monitors: Vec<gio::FileMonitor>,
}

impl Theme {
    /// Apply the Omarchy theme now, then follow theme switches.
    pub fn install(on_change: ThemeCallback) -> Self {
        let inner = Rc::new(Inner {
            provider: gtk::CssProvider::new(),
            installed: Cell::new(false),
            current: RefCell::new(None),
            on_change,
            pending: RefCell::new(None),
        });
        apply(&inner);

        let mut monitors = Vec::new();
        if let Some(dir) = theme_dir() {
            let mut watched = vec![dir.clone()];
            if let Some(parent) = dir.parent() {
                watched.push(parent.to_path_buf());
            }
            for path in watched {
                let file = gio::File::for_path(&path);
                if let Ok(monitor) =
                    file.monitor_directory(gio::FileMonitorFlags::NONE, None::<&gio::Cancellable>)
                {
                    let inner = inner.clone();
                    monitor.connect_changed(move |_, _, _, _| schedule(&inner));
                    monitors.push(monitor);
                }
            }
        }
        Self { inner, monitors }
    }

}

fn apply(inner: &Rc<Inner>) {
    let palette = load();
    let Some(display) = gdk::Display::default() else {
        return;
    };
    if let Some(palette) = &palette {
        inner.provider.load_from_string(&palette.css());
        if !inner.installed.replace(true) {
            gtk::style_context_add_provider_for_display(
                &display,
                &inner.provider,
                gtk::STYLE_PROVIDER_PRIORITY_USER,
            );
        }
        let manager = adw::StyleManager::for_display(&display);
        manager.set_color_scheme(match palette.mode {
            Mode::Dark => adw::ColorScheme::ForceDark,
            Mode::Light => adw::ColorScheme::ForceLight,
        });
    }
    inner.current.replace(palette.clone());
    (inner.on_change)(palette.as_ref());
}

/// Debounce theme switches: several files change for one switch.
fn schedule(inner: &Rc<Inner>) {
    if let Some(id) = inner.pending.borrow_mut().take() {
        id.remove();
    }
    let pending_inner = inner.clone();
    let id = glib::timeout_add_local_once(RELOAD_DELAY, move || {
        pending_inner.pending.borrow_mut().take();
        apply(&pending_inner);
    });
    inner.pending.replace(Some(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATTE_BLACK: &str = r##"
mode = "dark"

accent = "#e68e0d"
selection = "#2a2a2a"
muted = "#333333"

background = "#121212"
dark_background = "#0d0d0d"
darker_background = "#090909"
lighter_background = "#1e1e1e"

foreground = "#bebebe"
dark_foreground = "#555555"
light_foreground = "#8a8a8d"
bright_foreground = "#bebebe"

red = "#D35F5F"
yellow = "#b91c1c"
orange = "#c63d3d"
green = "#FFC107"
cyan = "#bebebe"
blue = "#e68e0d"
magenta = "#D35F5F"
brown = "#631e1e"

bright_red = "#B91C1C"
bright_yellow = "#b90a0a"
bright_green = "#FFC107"
bright_cyan = "#eaeaea"
bright_blue = "#f59e0b"
bright_magenta = "#B91C1C"
"##;

    const CATPPUCCIN_LATTE: &str = r##"
mode = "light"

accent = "#1e66f5"
selection = "#ccd0da"
muted = "#acb0be"

background = "#eff1f5"
dark_background = "#e3e4e8"
darker_background = "#d7d8dc"
lighter_background = "#dce0e8"

foreground = "#4c4f69"
dark_foreground = "#9ca0b0"
light_foreground = "#5c5f77"
bright_foreground = "#4c4f69"

red = "#d20f39"
yellow = "#df8e1d"
orange = "#d84e2b"
green = "#40a02b"
cyan = "#179299"
blue = "#1e66f5"
magenta = "#ea76cb"
brown = "#6c2715"
"##;

    #[test]
    fn parses_a_dark_theme() {
        let palette = Palette::parse(MATTE_BLACK, None).expect("parse");
        assert_eq!(palette.mode, Mode::Dark);
        assert_eq!(palette.accent, "#e68e0d");
        assert_eq!(palette.background, "#121212");
        assert_eq!(palette.dark_background, "#0d0d0d");
        assert_eq!(palette.lighter_background, "#1e1e1e");
        assert_eq!(palette.foreground, "#bebebe");
        assert_eq!(palette.red, "#d35f5f", "colours are lowercased");
        assert_eq!(palette.selection, "#2a2a2a");
        assert_eq!(palette.muted, "#333333");
        assert_eq!(palette.font_family, None);
    }

    #[test]
    fn parses_a_light_theme() {
        let palette = Palette::parse(CATPPUCCIN_LATTE, None).expect("parse");
        assert_eq!(palette.mode, Mode::Light);
        assert_eq!(palette.accent, "#1e66f5");
        assert_eq!(palette.background, "#eff1f5");
        assert_eq!(palette.green, "#40a02b");
    }

    #[test]
    fn reads_the_font_family_from_shell_toml() {
        let shell = "[font]\nfamily = \"JetBrainsMono Nerd Font\"\nbase-size = 12\n";
        let palette = Palette::parse(MATTE_BLACK, Some(shell)).expect("parse");
        assert_eq!(palette.font_family.as_deref(), Some("JetBrainsMono Nerd Font"));
    }

    #[test]
    fn css_overrides_the_libadwaita_colours() {
        let css = Palette::parse(MATTE_BLACK, None).expect("parse").css();
        assert!(css.contains("@define-color accent_bg_color #e68e0d;"), "{css}");
        assert!(css.contains("@define-color accent_color #e68e0d;"));
        assert!(css.contains("@define-color accent_fg_color #121212;"));
        assert!(css.contains("@define-color window_bg_color #121212;"));
        assert!(css.contains("@define-color view_bg_color #0d0d0d;"));
        assert!(css.contains("@define-color card_bg_color #1e1e1e;"));
        assert!(css.contains("@define-color headerbar_bg_color #1e1e1e;"));
        assert!(css.contains("@define-color popover_bg_color #1e1e1e;"));
        assert!(css.contains("@define-color window_fg_color #bebebe;"));
        assert!(css.contains("@define-color borders #333333;"));
        assert!(css.contains("@define-color destructive_color #d35f5f;"));
        assert!(css.contains("@define-color success_color #ffc107;"));
        assert!(css.contains("@define-color warning_color #b91c1c;"));
        assert!(css.contains("@define-color selection_bg_color #2a2a2a;"));
        assert!(css.contains("alpha(#333333, 0.4)"));
        assert!(css.contains("@define-color omarchy_bg #121212;"));
        assert!(css.contains("@define-color omarchy_accent #e68e0d;"));
        assert!(css.contains("@define-color omarchy_red #d35f5f;"));
        assert!(css.contains("@define-color omarchy_selection #2a2a2a;"));
    }

    #[test]
    fn light_theme_css_uses_light_surfaces() {
        let css = Palette::parse(CATPPUCCIN_LATTE, None).expect("parse").css();
        assert!(css.contains("@define-color window_bg_color #eff1f5;"));
        assert!(css.contains("@define-color card_bg_color #dce0e8;"));
        assert!(css.contains("@define-color window_fg_color #4c4f69;"));
    }

    #[test]
    fn missing_required_keys_are_errors() {
        let err = Palette::parse("mode = \"dark\"\naccent = \"#ffffff\"\n", None).unwrap_err();
        assert!(err.contains("background"), "{err}");
        let err = Palette::parse(
            "mode = \"dark\"\nbackground = \"#000000\"\nforeground = \"#ffffff\"\naccent = \"#ff0000\"\nmuted = \"#333333\"\n",
            None,
        )
        .unwrap_err();
        assert!(err.contains("red"), "{err}");
    }

    #[test]
    fn invalid_colours_and_modes_are_errors() {
        let mut text = MATTE_BLACK.replace("#e68e0d", "orange");
        assert!(Palette::parse(&text, None).is_err());
        text = MATTE_BLACK.replace("mode = \"dark\"", "mode = \"sepia\"");
        assert!(Palette::parse(&text, None).is_err());
    }

    #[test]
    fn short_hex_is_expanded() {
        let palette = Palette::parse(
            "mode = \"dark\"\nbackground = \"#000\"\nforeground = \"#fff\"\naccent = \"#0f0\"\nmuted = \"#333\"\nred = \"#f00\"\n",
            None,
        )
        .expect("parse");
        assert_eq!(palette.background, "#000000");
        assert_eq!(palette.foreground, "#ffffff");
        assert_eq!(palette.accent, "#00ff00");
        assert_eq!(palette.red, "#ff0000");
    }

    #[test]
    fn badge_colours_follow_the_theme_when_readable() {
        let palette = Palette::parse(MATTE_BLACK, None).expect("parse");
        assert_eq!(palette.live_colour(), "#e68e0d");
        assert_eq!(palette.muted_colour(), "#d35f5f");
    }

    #[test]
    fn unreadable_badge_colours_fall_back_to_brand() {
        let low_contrast = MATTE_BLACK
            .replace("accent = \"#e68e0d\"", "accent = \"#1a1a1a\"")
            .replace("red = \"#D35F5F\"", "red = \"#1c1c1c\"");
        let palette = Palette::parse(&low_contrast, None).expect("parse");
        assert_eq!(palette.live_colour(), BRAND_LIVE);
        assert_eq!(palette.muted_colour(), BRAND_MUTED);
    }

    #[test]
    fn dim_text_reaches_three_to_one_on_both_themes() {
        for source in [MATTE_BLACK, CATPPUCCIN_LATTE] {
            let palette = Palette::parse(source, None).expect("parse");
            let dim = palette.dim_colour();
            let ratio = contrast_ratio(&dim, &palette.background).expect("ratio");
            assert!(
                ratio >= MIN_CONTRAST,
                "dim {dim} on {} is only {ratio:.2}:1",
                palette.background
            );
            assert!(palette.css().contains(&format!("@define-color omarchy_dim {dim};")));
        }
    }

    #[test]
    fn blending_a_foreground_into_a_background() {
        assert_eq!(blend("#000000", "#ffffff", 0.18).as_deref(), Some("#2e2e2e"));
        assert_eq!(blend("#ffffff", "#000000", 0.18).as_deref(), Some("#d1d1d1"));
        assert_eq!(blend("#000000", "#ffffff", 0.0).as_deref(), Some("#000000"));
        assert_eq!(blend("#000000", "#ffffff", 1.0).as_deref(), Some("#ffffff"));
        assert_eq!(blend("nope", "#ffffff", 0.2), None);
    }

    #[test]
    fn contrast_ratio_matches_wcag() {
        let ratio = contrast_ratio("#ffffff", "#000000").expect("ratio");
        assert!((ratio - 21.0).abs() < 0.01, "{ratio}");
        assert_eq!(contrast_ratio("#000000", "#000000"), Some(1.0));
        assert_eq!(contrast_ratio("nope", "#000000"), None);
    }

    #[test]
    fn rgb_parses_hex() {
        assert_eq!(rgb("#ff0000"), Some((1.0, 0.0, 0.0)));
        assert_eq!(rgb("#000"), Some((0.0, 0.0, 0.0)));
        assert_eq!(rgb("zzz"), None);
    }
}
