//! Application CSS: the terminal look.
//!
//! Colours come from the `omarchy_*` named colours: the theme module overrides
//! them at user priority when an Omarchy theme is active, and the fallbacks
//! here keep the panel readable on plain libadwaita.

use gtk::gdk;

pub const DEFAULT_MONO: &str = "JetBrains Mono";

pub struct Style {
    provider: gtk::CssProvider,
}

impl Style {
    /// Load the stylesheet for the current display.
    pub fn install(font_family: Option<&str>) -> Self {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(&css(font_family));
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        Self { provider }
    }

    /// Swap the mono font, e.g. when the Omarchy theme names one.
    pub fn set_font_family(&self, font_family: Option<&str>) {
        self.provider.load_from_string(&css(font_family));
    }
}

fn css(font_family: Option<&str>) -> String {
    let mono = match font_family {
        Some(family) if !family.trim().is_empty() => format!("\"{}\", monospace", family.trim()),
        _ => format!("\"{DEFAULT_MONO}\", monospace"),
    };
    format!(
        "
@define-color omarchy_bg @theme_bg_color;
@define-color omarchy_bg_dark shade(@theme_bg_color, 0.92);
@define-color omarchy_bg_light shade(@theme_bg_color, 1.08);
@define-color omarchy_fg @theme_fg_color;
@define-color omarchy_dim alpha(@theme_fg_color, 0.72);
@define-color omarchy_muted alpha(@theme_fg_color, 0.30);
@define-color omarchy_selection alpha(@theme_fg_color, 0.12);
@define-color omarchy_accent @accent_color;
@define-color omarchy_red @destructive_color;

* {{
    border-radius: 0;
    font-family: {mono};
}}

window.terminal-window {{
    background-color: @omarchy_bg_dark;
    color: @omarchy_fg;
}}

/* The panel sits on the dark background; the right/bottom padding reads as a
   hard offset shadow. */
.terminal {{
    background-color: @omarchy_bg;
    border: 2px solid @omarchy_muted;
}}
.terminal-titlebar {{
    background-color: @omarchy_bg_light;
    border-bottom: 2px solid @omarchy_muted;
    padding: 4px 8px;
}}
.terminal-titlebar label.title {{
    font-family: \"Silkscreen\", monospace;
    font-size: 12px;
    color: @omarchy_fg;
}}
.terminal-titlebar label.sub {{
    font-size: 11px;
    color: @omarchy_dim;
}}
windowcontrols button {{
    min-width: 14px;
    min-height: 14px;
    padding: 0;
    margin: 0 2px;
    border: 2px solid @omarchy_muted;
    background-color: @omarchy_bg;
}}
windowcontrols button.close {{
    background-color: @omarchy_red;
}}
.terminal-body {{
    padding: 16px;
}}
.terminal-scroll {{
    border: none;
    background: transparent;
}}
.app-titlebar {{
    background-color: @omarchy_bg_light;
    border-bottom: 2px solid @omarchy_muted;
}}
.dialog-titlebar {{
    background-color: @omarchy_bg;
    border-bottom: 2px solid @omarchy_muted;
}}
.app-name {{
    color: @omarchy_accent;
    font-weight: 800;
    font-size: 14px;
}}
.wordmark {{
    padding: 10px 12px 6px;
}}
.app-footer {{
    color: @omarchy_dim;
    font-size: 11px;
    padding: 6px 12px 8px;
}}
.section-title {{
    color: @omarchy_dim;
    font-size: 12px;
    margin-top: 4px;
    margin-bottom: 2px;
}}
.setting-row {{
    border-left: 2px solid transparent;
    padding: 6px 8px;
    min-height: 0;
}}
.setting-row:hover {{ background-color: @omarchy_selection; }}
.setting-row:focus {{
    background-color: @omarchy_selection;
    border-left-color: @omarchy_accent;
}}
.row-label {{ color: @omarchy_fg; }}
.row-value-text {{ color: @omarchy_dim; }}
.row-suffix {{ color: @omarchy_dim; }}
.selector-arrow {{
    color: @omarchy_dim;
    padding: 0 4px;
}}
.selector-value {{ color: @omarchy_fg; }}
.add-row {{ color: @omarchy_dim; }}
.check-row {{
    padding: 2px 6px;
    min-height: 0;
}}
.dialog-panel {{ border: 2px solid @omarchy_accent; }}
.dialog-title {{
    font-weight: 700;
    color: @omarchy_fg;
    margin-bottom: 2px;
}}
.dialog-footer {{ margin-top: 8px; }}
.status-block {{
    background-color: @omarchy_bg_dark;
    border: 2px solid @omarchy_muted;
    padding: 12px;
}}
.state-word {{
    font-family: \"Silkscreen\", monospace;
    font-size: 26px;
    font-weight: 700;
}}
.state-live {{ color: @omarchy_accent; }}
.state-muted {{ color: @omarchy_red; }}
.state-off {{ color: @omarchy_fg; }}
.term-hint {{ color: @omarchy_dim; font-size: 12px; }}
.term-section {{ margin-top: 16px; }}
.term-header {{
    font-family: \"Silkscreen\", monospace;
    font-size: 11px;
    color: @omarchy_accent;
    margin-bottom: 4px;
}}
.term-header-dim {{ color: @omarchy_dim; }}
.term-line {{
    background: none;
    border: none;
    padding: 6px 8px;
    min-height: 0;
    min-width: 0;
    transition: background-color 120ms ease;
}}
.term-line:hover {{ background-color: @omarchy_selection; }}
.term-line:active {{ background-color: @omarchy_selection; }}
.term-line:focus-visible {{
    outline: 2px solid @omarchy_accent;
    outline-offset: -2px;
}}
.term-key {{ color: @omarchy_fg; }}
.term-dim {{ color: @omarchy_dim; }}
.term-accent {{ color: @omarchy_accent; }}
.term-red {{ color: @omarchy_red; }}
.term-tog-on {{ color: @omarchy_accent; font-weight: 800; }}
.term-tog-off {{ color: @omarchy_dim; font-weight: 800; }}
.term-arrow {{
    background: none;
    border: none;
    padding: 0 4px;
    min-height: 0;
    min-width: 0;
    color: @omarchy_fg;
}}
.term-arrow:hover {{ color: @omarchy_accent; }}
.term-arrow:focus-visible {{ outline: 2px solid @omarchy_accent; }}
.device-row {{ padding: 1px 0; }}
.device-name {{ color: @omarchy_dim; font-size: 12px; }}
.device-status {{ color: @omarchy_dim; font-size: 12px; }}
.banner {{ color: @omarchy_red; font-size: 12px; }}

/* Dialog bits. */
.term-action {{
    background: none;
    border: 2px solid @omarchy_muted;
    padding: 5px 14px;
    color: @omarchy_fg;
    min-height: 0;
}}
.term-action:hover {{ border-color: @omarchy_accent; color: @omarchy_accent; }}
.term-action:focus-visible {{ outline: 2px solid @omarchy_accent; outline-offset: 2px; }}
.term-action.pri {{ border-color: @omarchy_accent; color: @omarchy_accent; }}
.term-action:disabled {{ color: @omarchy_dim; border-color: @omarchy_muted; }}
.capture-box {{
    background-color: @omarchy_bg_dark;
    border: 2px solid @omarchy_muted;
    padding: 12px;
    color: @omarchy_fg;
}}
.capture-box.arm {{ border-color: @omarchy_accent; }}
.tile {{
    background: none;
    border: 2px solid @omarchy_muted;
    padding: 8px 10px;
    color: @omarchy_dim;
    min-height: 0;
    transition: border-color 120ms ease, color 120ms ease, background-color 120ms ease;
}}
.tile:hover {{ border-color: @omarchy_accent; }}
.tile.sel {{ border-color: @omarchy_accent; background-color: @omarchy_bg_light; color: @omarchy_fg; }}
.tile:disabled {{ color: @omarchy_muted; border-color: @omarchy_muted; }}
.tile:focus-visible {{ outline: 2px solid @omarchy_accent; outline-offset: 2px; }}
"
    )
}
