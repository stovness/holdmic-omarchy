//! The main window: a superwhisper-style settings panel.
//!
//! Two-column form, no cards: labels in a fixed left column, values aligned at
//! one x. Colours come from the Omarchy theme through CSS classes; the pixel
//! mic mark and the level meter are drawn with Cairo.

use std::cell::{Cell, RefCell};
use std::rc::Rc;


use adw::prelude::*;
use gtk::cairo;

use crate::config::{Config, APP_NAME};
use crate::engine::Status;
use crate::windowmode::WindowMode;

/// What the pixel mark shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Live,
    Muted,
    Off,
}

impl State {
    pub fn of(status: &Status) -> Self {
        if !status.enabled {
            State::Off
        } else if status.live {
            State::Live
        } else {
            State::Muted
        }
    }
}

/// Width of the label column.
const LABEL_WIDTH: i32 = 200;
/// Sprite grid: 16 columns, 14 rows.
const MIC: [&str; 14] = [
    "......XXXX......",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    ".....XXXXXX.....",
    "..X..XXXXXX..X..",
    "..X..XXXXXX..X..",
    "..XX..XXXX..XX..",
    "...XX......XX...",
    "....XXXXXXXX....",
    ".......XX.......",
    ".......XX.......",
    ".....XXXXXX.....",
];

/// A row of the form: label on the left, value starting at the same x.
#[derive(Clone)]
pub struct Row {
    pub root: gtk::Box,
    pub change: Option<Rc<dyn Fn(i32)>>,
    pub activate: Option<Rc<dyn Fn()>>,
}

pub struct View {
    pub window: adw::ApplicationWindow,
    pub banner: gtk::Label,
    pub status_block: StatusBlock,
    pub push_section: gtk::Box,
    pub shortcuts_section: gtk::Box,
    pub sound_section: gtk::Box,
    pub app_section: gtk::Box,
    pub diag_section: gtk::Box,
    pub body: gtk::Box,
    pub body_scroll: gtk::ScrolledWindow,
}

impl View {
    pub fn build(app: &adw::Application, _cfg: &Config, mode: WindowMode) -> Self {
        let mut builder = adw::ApplicationWindow::builder()
            .application(app)
            .title(APP_NAME);
        if mode == WindowMode::Floating {
            builder = builder.default_width(720).default_height(760);
        }
        let window = builder.build();
        // Tiling compositors want a bare toplevel and place it themselves;
        // floating desktops get a normal title bar to move and close it.
        window.set_decorated(mode == WindowMode::Floating);
        window.set_resizable(true);
        window.set_size_request(480, 420);
        window.add_css_class("terminal-window");
        gtk::Window::set_default_icon_name("uk.stov.HoldMic");

        // Wordmark at the top of the content; no title bar at all.
        let wordmark = gtk::Label::new(Some("holdmic"));
        wordmark.add_css_class("app-name");
        wordmark.add_css_class("wordmark");
        wordmark.set_xalign(0.0);

        // Status block.
        let banner = gtk::Label::new(None);
        banner.add_css_class("banner");
        banner.set_wrap(true);
        banner.set_max_width_chars(64);
        banner.set_xalign(0.0);
        banner.set_visible(false);

        let status_block = StatusBlock::new();

        let push_section = section("Push to talk");
        let shortcuts_section = section("Shortcuts");
        let sound_section = section("Sound");
        let app_section = section("Application");
        let diag_section = section("Diagnostics");

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.add_css_class("terminal-body");
        body.append(&wordmark);
        body.append(&banner);
        body.append(&status_block.widget);
        body.append(&push_section);
        body.append(&shortcuts_section);
        body.append(&sound_section);
        body.append(&app_section);
        body.append(&diag_section);

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&body)
            .build();
        scrolled.add_css_class("terminal-scroll");

        let footer = gtk::Label::new(Some(
            "↑↓ Select    ←/→ or Space Change    Enter Shortcut    Q Close",
        ));
        footer.add_css_class("app-footer");
        footer.set_xalign(1.0);
        footer.set_halign(gtk::Align::End);

        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.add_css_class("terminal");
        panel.set_vexpand(true);
        panel.append(&scrolled);
        panel.append(&footer);

        // A big tile keeps the form at a readable width, left aligned.
        let clamp = adw::Clamp::builder()
            .maximum_size(760)
            .vexpand(true)
            .child(&panel)
            .build();
        if mode == WindowMode::Floating {
            // Floating needs a visible title bar with the system window
            // controls; tiling stays a bare panel.
            let header = adw::HeaderBar::new();
            header.add_css_class("app-titlebar");
            header.add_css_class("flat");
            header.set_title_widget(Some(&adw::WindowTitle::new(APP_NAME, "")));
            let toolbar = adw::ToolbarView::new();
            toolbar.add_top_bar(&header);
            toolbar.set_content(Some(&clamp));
            window.set_content(Some(&toolbar));
        } else {
            window.set_content(Some(&clamp));
        }

        Self {
            window,
            banner,
            status_block,
            push_section,
            shortcuts_section,
            sound_section,
            app_section,
            diag_section,
            body,
            body_scroll: scrolled,
        }
    }

    /// Add a row to a section. Returns the row so it can join the focus order.
    pub fn add_row(
        &self,
        section: &gtk::Box,
        label: &str,
        value: &impl IsA<gtk::Widget>,
        owns_clicks: bool,
        change: Option<Rc<dyn Fn(i32)>>,
        activate: Option<Rc<dyn Fn()>>,
    ) -> Row {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("setting-row");
        root.set_focusable(true);
        let name = gtk::Label::new(Some(label));
        name.add_css_class("row-label");
        name.set_xalign(0.0);
        name.set_size_request(LABEL_WIDTH, -1);
        let value_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        value_box.add_css_class("row-value");
        value_box.set_hexpand(true);
        value_box.append(value);
        root.append(&name);
        root.append(&value_box);

        let click = gtk::GestureClick::new();
        {
            let root = root.clone();
            let value_widget = value.clone().upcast::<gtk::Widget>();
            let change = change.clone();
            let activate = activate.clone();
            click.connect_released(move |_, _, x, y| {
                root.grab_focus();
                if owns_clicks {
                    if let Some(bounds) = value_widget.compute_bounds(&root) {
                        let point = gtk::graphene::Point::new(x as f32, y as f32);
                        if bounds.contains_point(&point) {
                            return;
                        }
                    }
                }
                if let Some(change) = &change {
                    change(1);
                } else if let Some(activate) = &activate {
                    activate();
                }
            });
        }
        root.add_controller(click);

        section.append(&root);
        Row {
            root,
            change,
            activate,
        }
    }

    pub fn set_meter(&self, level: f32, peak: f32) {
        self.status_block.set_meter(level, peak);
    }

    pub fn show_status(&self, status: &Status) {
        self.status_block.show(status);
    }
}

/// The status block. Every slot keeps its size in all three states: the state
/// word is a homogeneous stack of all variants, the hint is one ellipsised
/// line and the sprite and meter have fixed sizes.
pub struct StatusBlock {
    pub widget: gtk::Box,
    pub sprite: Sprite,
    pub word: gtk::Stack,
    pub hint: gtk::Label,
    pub meter: Meter,
}

impl StatusBlock {
    pub fn new() -> Self {
        let sprite = Sprite::new(4);
        sprite.set_state(State::Muted);

        let word = gtk::Stack::new();
        word.set_hhomogeneous(true);
        word.set_vhomogeneous(true);
        word.set_halign(gtk::Align::Start);
        word.set_valign(gtk::Align::Start);
        for (name, text, class) in [
            ("muted", "Muted", "state-muted"),
            ("live", "Live", "state-live"),
            ("off", "Off", "state-off"),
        ] {
            let label = gtk::Label::new(Some(text));
            label.add_css_class("state-word");
            label.add_css_class(class);
            label.set_xalign(0.0);
            label.set_hexpand(true);
            word.add_named(&label, Some(name));
        }
        word.set_visible_child_name("muted");

        let hint = gtk::Label::new(None);
        hint.add_css_class("term-hint");
        hint.set_xalign(0.0);
        hint.set_hexpand(true);
        hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
        hint.set_single_line_mode(true);
        hint.set_wrap(false);

        let meter = Meter::new();

        let info = gtk::Box::new(gtk::Orientation::Vertical, 1);
        info.set_valign(gtk::Align::Center);
        info.set_hexpand(true);
        info.append(&word);
        info.append(&hint);
        info.append(&meter.widget);

        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        widget.add_css_class("status-block");
        widget.append(&sprite.widget);
        widget.append(&info);

        Self {
            widget,
            sprite,
            word,
            hint,
            meter,
        }
    }

    pub fn show(&self, status: &Status) {
        let state = State::of(status);
        self.sprite.set_state(state);
        self.word.set_visible_child_name(match state {
            State::Live => "live",
            State::Muted => "muted",
            State::Off => "off",
        });
        self.hint.set_label(&hint_text(status));
        // Off (push-to-talk disabled) still has an open microphone, so the
        // meter keeps moving; muted shows it unlit.
        self.meter.set_live(!status.enabled || status.live);
    }

    pub fn set_meter(&self, level: f32, peak: f32) {
        self.meter.set_frame(level, peak);
    }

    pub fn set_meter_colours(
        &self,
        green: (f64, f64, f64),
        yellow: (f64, f64, f64),
        red: (f64, f64, f64),
        muted: Option<(f64, f64, f64)>,
    ) {
        self.meter.set_colours(green, yellow, red, muted);
    }
}

fn section(title: &str) -> gtk::Box {
    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    container.add_css_class("term-section");
    let header = gtk::Label::new(Some(title));
    header.add_css_class("section-title");
    header.set_xalign(0.0);
    container.append(&header);
    container
}

/// Hint under the state word.
pub fn hint_text(status: &Status) -> String {
    if !status.enabled {
        return "Microphones are open".to_string();
    }
    if status.live {
        return "Release to mute".to_string();
    }
    let shortcuts: Vec<&str> = status
        .binds
        .iter()
        .map(|bind| bind.shortcut.as_str())
        .collect();
    if shortcuts.is_empty() {
        "No shortcut yet".to_string()
    } else {
        format!("Hold {} to talk", shortcuts.join(" or "))
    }
}

/// Number of meter segments.
pub const METER_SEGMENTS: usize = 24;
/// Gap between meter segments.
const METER_GAP: f64 = 2.0;

/// Colour at `t` along the green -> yellow -> red gradient. Yellow starts at
/// -18 dBFS and red at -9 dBFS on the -54..-6 dBFS scale.
fn gradient(
    green: (f64, f64, f64),
    yellow: (f64, f64, f64),
    red: (f64, f64, f64),
    t: f64,
) -> (f64, f64, f64) {
    let t = t.clamp(0.0, 1.0);
    let yellow_at = f64::from(crate::meter::yellow_position());
    let red_at = f64::from(crate::meter::red_position());
    let (from, to, local) = if t <= yellow_at {
        (green, yellow, t / yellow_at.max(0.001))
    } else if t <= red_at {
        (yellow, red, (t - yellow_at) / (red_at - yellow_at).max(0.001))
    } else {
        (red, red, 0.0)
    };
    (
        from.0 + (to.0 - from.0) * local,
        from.1 + (to.1 - from.1) * local,
        from.2 + (to.2 - from.2) * local,
    )
}

fn brighten(colour: (f64, f64, f64), amount: f64) -> (f64, f64, f64) {
    (
        colour.0 + (1.0 - colour.0) * amount,
        colour.1 + (1.0 - colour.1) * amount,
        colour.2 + (1.0 - colour.2) * amount,
    )
}

/// Drawn level meter: 24 square segments, green -> yellow -> red, with a
/// brighter peak-hold segment.
pub struct Meter {
    pub widget: gtk::DrawingArea,
    inner: Rc<RefCell<MeterInner>>,
}

struct MeterInner {
    level: f32,
    peak: f32,
    live: bool,
    green: (f64, f64, f64),
    yellow: (f64, f64, f64),
    red: (f64, f64, f64),
    unlit: Option<(f64, f64, f64)>,
}

impl Meter {
    pub fn new() -> Self {
        let inner = Rc::new(RefCell::new(MeterInner {
            level: 0.0,
            peak: 0.0,
            live: false,
            green: (0x2e as f64 / 255.0, 0xe5 as f64 / 255.0, 0x9d as f64 / 255.0),
            yellow: (0xe5 as f64 / 255.0, 0xc0 as f64 / 255.0, 0x7b as f64 / 255.0),
            red: (0xff as f64 / 255.0, 0x5a as f64 / 255.0, 0x6e as f64 / 255.0),
            unlit: None,
        }));
        let area = gtk::DrawingArea::new();
        area.set_content_width(238);
        area.set_content_height(12);
        area.set_halign(gtk::Align::Start);
        area.set_valign(gtk::Align::Center);
        {
            let inner = inner.clone();
            area.set_draw_func(move |widget, cr, width, height| {
                let fg = widget.color();
                let fg = (f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()));
                draw_meter(cr, width, height, &inner.borrow(), fg);
            });
        }
        Self { widget: area, inner }
    }

    /// One frame, already mapped and smoothed by the engine.
    pub fn set_frame(&self, level: f32, peak: f32) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.level = level.clamp(0.0, 1.0);
            inner.peak = peak.clamp(0.0, 1.0);
        }
        self.widget.queue_draw();
    }

    pub fn set_live(&self, live: bool) {
        if self.inner.borrow().live != live {
            self.inner.borrow_mut().live = live;
            self.widget.queue_draw();
        }
    }

    pub fn set_colours(
        &self,
        green: (f64, f64, f64),
        yellow: (f64, f64, f64),
        red: (f64, f64, f64),
        unlit: Option<(f64, f64, f64)>,
    ) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.green = green;
            inner.yellow = yellow;
            inner.red = red;
            inner.unlit = unlit;
        }
        self.widget.queue_draw();
    }
}

fn draw_meter(cr: &cairo::Context, width: i32, height: i32, inner: &MeterInner, fg: (f64, f64, f64)) {
    if width <= 0 || height <= 0 {
        return;
    }
    let segments = METER_SEGMENTS;
    let seg_width = (f64::from(width) - METER_GAP * (segments as f64 - 1.0)) / segments as f64;
    let lit = (inner.level * segments as f32).round() as usize;
    let peak_index = if inner.peak > 0.0 {
        ((inner.peak * segments as f32).ceil() as usize).saturating_sub(1)
    } else {
        usize::MAX
    };
    for index in 0..segments {
        let t = index as f64 / (segments - 1) as f64;
        let x = index as f64 * (seg_width + METER_GAP);
        let y = 0.0;
        let h = f64::from(height);
        if inner.live && index < lit {
            let colour = gradient(inner.green, inner.yellow, inner.red, t);
            let colour = if index == peak_index {
                brighten(colour, 0.45)
            } else {
                colour
            };
            cr.set_source_rgb(colour.0, colour.1, colour.2);
        } else {
            let base = inner.unlit.unwrap_or(fg);
            let tint = if inner.live {
                base
            } else {
                // Muted: a subtle red wash over the unlit segments.
                (
                    base.0 + (inner.red.0 - base.0) * 0.35,
                    base.1 + (inner.red.1 - base.1) * 0.35,
                    base.2 + (inner.red.2 - base.2) * 0.35,
                )
            };
            // The theme provides an opaque blend of fg into bg; without one,
            // fall back to a translucent foreground.
            let alpha = if inner.unlit.is_some() { 1.0 } else { 0.22 };
            cr.set_source_rgba(tint.0, tint.1, tint.2, alpha);
        }
        cr.rectangle(x, y, seg_width.max(1.0), h);
        let _ = cr.fill();
    }
}

/// 16x14 pixel microphone, drawn as hard squares.
pub struct Sprite {
    pub widget: gtk::DrawingArea,
    inner: Rc<RefCell<SpriteInner>>,
}

struct SpriteInner {
    state: State,
    live: (f64, f64, f64),
    muted: (f64, f64, f64),
}

impl Sprite {
    pub fn new(cell: i32) -> Self {
        let inner = Rc::new(RefCell::new(SpriteInner {
            state: State::Muted,
            live: (0x2e as f64 / 255.0, 0xe5 as f64 / 255.0, 0x9d as f64 / 255.0),
            muted: (0xff as f64 / 255.0, 0x5a as f64 / 255.0, 0x6e as f64 / 255.0),
        }));
        let area = gtk::DrawingArea::new();
        area.set_content_width(16 * cell);
        area.set_content_height(14 * cell);
        area.set_halign(gtk::Align::Start);
        area.set_valign(gtk::Align::Center);
        {
            let inner = inner.clone();
            area.set_draw_func(move |widget, cr, width, height| {
                let fg = widget.color();
                let fg = (f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()));
                let cell = (width as f64 / 16.0).min(height as f64 / 14.0);
                draw_sprite(cr, cell, &inner.borrow(), fg);
            });
        }
        Self { widget: area, inner }
    }

    pub fn set_state(&self, state: State) {
        self.inner.borrow_mut().state = state;
        self.widget.queue_draw();
    }

    pub fn set_colours(&self, live: (f64, f64, f64), muted: (f64, f64, f64)) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.live = live;
            inner.muted = muted;
        }
        self.widget.queue_draw();
    }
}

fn draw_sprite(cr: &cairo::Context, cell: f64, inner: &SpriteInner, fg: (f64, f64, f64)) {
    let body = match inner.state {
        State::Live => inner.live,
        State::Muted => inner.muted,
        State::Off => (fg.0, fg.1, fg.2),
    };
    let body_alpha = if inner.state == State::Off { 0.45 } else { 1.0 };
    for (row, line) in MIC.iter().enumerate() {
        for (column, symbol) in line.chars().enumerate() {
            if symbol == 'X' {
                cr.set_source_rgba(body.0, body.1, body.2, body_alpha);
                cr.rectangle(column as f64 * cell, row as f64 * cell, cell, cell);
                let _ = cr.fill();
            }
        }
    }
    if inner.state == State::Muted {
        // The diagonal slash, drawn over the mic in the foreground colour.
        for step in 0..14 {
            for offset in 0..2 {
                let column = step + 1 + offset;
                if column >= 16 {
                    continue;
                }
                cr.set_source_rgba(fg.0, fg.1, fg.2, 1.0);
                cr.rectangle(column as f64 * cell, step as f64 * cell, cell, cell);
                let _ = cr.fill();
            }
        }
    }
}

type BoolHandler = Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>;

type ByteHandler = Rc<RefCell<Option<Rc<dyn Fn(u8)>>>>;

/// Small square switch: muted track when off, accent when on.
#[derive(Clone)]
pub struct Switch {
    pub widget: gtk::DrawingArea,
    active: Rc<Cell<bool>>,
    accent: Rc<RefCell<(f64, f64, f64)>>,
    track: Rc<RefCell<Option<(f64, f64, f64)>>>,
    handler: BoolHandler,
}

impl Switch {
    pub fn new() -> Self {
        let active = Rc::new(Cell::new(false));
        let accent = Rc::new(RefCell::new((
            0x2e as f64 / 255.0,
            0xe5 as f64 / 255.0,
            0x9d as f64 / 255.0,
        )));
        let handler: BoolHandler = Rc::new(RefCell::new(None));
        let track: Rc<RefCell<Option<(f64, f64, f64)>>> = Rc::new(RefCell::new(None));
        let area = gtk::DrawingArea::new();
        area.set_content_width(34);
        area.set_content_height(18);
        area.set_valign(gtk::Align::Center);
        {
            let active = active.clone();
            let accent = accent.clone();
            let track = track.clone();
            area.set_draw_func(move |widget, cr, width, height| {
                let fg = widget.color();
                let fg = (f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()));
                draw_switch(cr, width, height, active.get(), *accent.borrow(), *track.borrow(), fg);
            });
        }
        Self {
            widget: area,
            active,
            accent,
            track,
            handler,
        }
    }

    pub fn set_active(&self, on: bool) {
        if self.active.replace(on) != on {
            self.widget.queue_draw();
        }
    }

    /// Flip the switch and notify, as a click on the row does.
    pub fn toggle(&self) {
        let next = !self.active.get();
        self.active.set(next);
        self.widget.queue_draw();
        if let Some(handler) = self.handler.borrow().as_ref() {
            handler(next);
        }
    }

    pub fn set_accent(&self, accent: (f64, f64, f64)) {
        *self.accent.borrow_mut() = accent;
        self.widget.queue_draw();
    }

    /// Off track colour, derived from the theme surface.
    pub fn set_track(&self, track: Option<(f64, f64, f64)>) {
        *self.track.borrow_mut() = track;
        self.widget.queue_draw();
    }

    pub fn connect_toggled(&self, handler: impl Fn(bool) + 'static) {
        *self.handler.borrow_mut() = Some(Rc::new(handler));
    }
}

fn draw_switch(
    cr: &cairo::Context,
    width: i32,
    height: i32,
    on: bool,
    accent: (f64, f64, f64),
    track: Option<(f64, f64, f64)>,
    fg: (f64, f64, f64),
) {
    let track_h = 12.0;
    let track_w = (width as f64 - 4.0).min(30.0);
    let x = 2.0;
    let y = (height as f64 - track_h) / 2.0;
    if on {
        cr.set_source_rgb(accent.0, accent.1, accent.2);
    } else if let Some(track) = track {
        cr.set_source_rgb(track.0, track.1, track.2);
    } else {
        cr.set_source_rgba(fg.0, fg.1, fg.2, 0.20);
    }
    cr.rectangle(x, y, track_w, track_h);
    let _ = cr.fill();
    let thumb = 10.0;
    let thumb_x = if on { x + track_w - thumb - 1.0 } else { x + 1.0 };
    cr.set_source_rgba(fg.0, fg.1, fg.2, 0.95);
    cr.rectangle(thumb_x, y + (track_h - thumb) / 2.0, thumb, thumb);
    let _ = cr.fill();
}

/// Thin slider with an accent fill and a vertical bar thumb.
#[derive(Clone)]
pub struct Slider {
    pub widget: gtk::DrawingArea,
    value: Rc<Cell<u8>>,
    accent: Rc<RefCell<(f64, f64, f64)>>,
    handler: ByteHandler,
}

impl Slider {
    pub fn new() -> Self {
        let value = Rc::new(Cell::new(94u8));
        let accent = Rc::new(RefCell::new((
            0x2e as f64 / 255.0,
            0xe5 as f64 / 255.0,
            0x9d as f64 / 255.0,
        )));
        let handler: ByteHandler = Rc::new(RefCell::new(None));
        let area = gtk::DrawingArea::new();
        area.set_content_width(220);
        area.set_content_height(18);
        area.set_valign(gtk::Align::Center);
        {
            let value = value.clone();
            let accent = accent.clone();
            area.set_draw_func(move |widget, cr, width, height| {
                let fg = widget.color();
                let fg = (f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()));
                draw_slider(cr, width, height, value.get(), *accent.borrow(), fg);
            });
        }
        let click = gtk::GestureClick::new();
        {
            let area2 = area.clone();
            let value = value.clone();
            let handler = handler.clone();
            click.connect_pressed(move |_, _, x, _| {
                let width = f64::from(area2.width());
                let next = ((x / (width - 12.0).max(1.0)) * 100.0).round().clamp(0.0, 100.0) as u8;
                value.set(next);
                area2.queue_draw();
                if let Some(handler) = handler.borrow().as_ref() {
                    handler(next);
                }
            });
        }
        area.add_controller(click);
        Self {
            widget: area,
            value,
            accent,
            handler,
        }
    }

    pub fn set_value(&self, value: u8) {
        let value = value.min(100);
        if self.value.replace(value) != value {
            self.widget.queue_draw();
        }
    }

    /// Step the value for the keyboard, by five percent per step.
    pub fn nudge(&self, steps: i32) {
        let next = (i32::from(self.value.get()) + steps * 5).clamp(0, 100) as u8;
        self.set_value(next);
        if let Some(handler) = self.handler.borrow().as_ref() {
            handler(next);
        }
    }

    pub fn set_accent(&self, accent: (f64, f64, f64)) {
        *self.accent.borrow_mut() = accent;
        self.widget.queue_draw();
    }

    pub fn connect_changed(&self, handler: impl Fn(u8) + 'static) {
        *self.handler.borrow_mut() = Some(Rc::new(handler));
    }
}

fn draw_slider(
    cr: &cairo::Context,
    width: i32,
    height: i32,
    value: u8,
    accent: (f64, f64, f64),
    fg: (f64, f64, f64),
) {
    let track_w = width as f64 - 12.0;
    let x = 6.0;
    let y = height as f64 / 2.0;
    cr.set_source_rgba(fg.0, fg.1, fg.2, 0.30);
    cr.rectangle(x, y - 1.0, track_w, 2.0);
    let _ = cr.fill();
    let filled = track_w * f64::from(value) / 100.0;
    cr.set_source_rgb(accent.0, accent.1, accent.2);
    cr.rectangle(x, y - 1.0, filled, 2.0);
    let _ = cr.fill();
    cr.set_source_rgba(fg.0, fg.1, fg.2, 0.95);
    cr.rectangle(x + filled - 2.0, y - 6.0, 4.0, 12.0);
    let _ = cr.fill();
}

/// "‹  value  ›" selector. The row owns the actual cycling; the arrows call it.
pub struct Selector {
    pub widget: gtk::Box,
    pub label: gtk::Label,
}

impl Selector {
    pub fn new(text: &str) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let left = gtk::Label::new(Some("‹"));
        left.add_css_class("selector-arrow");
        let label = gtk::Label::new(Some(text));
        label.add_css_class("selector-value");
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_hexpand(true);
        widget.set_hexpand(true);
        let right = gtk::Label::new(Some("›"));
        right.add_css_class("selector-arrow");
        widget.append(&left);
        widget.append(&label);
        widget.append(&right);
        Self { widget, label }
    }

    pub fn set_text(&self, text: &str) {
        self.label.set_label(text);
    }

    /// Make the arrow glyphs clickable.
    pub fn connect_step(&self, handler: impl Fn(i32) + 'static) {
        let handler = Rc::new(handler);
        let mut child = self.widget.first_child();
        let mut index = 0;
        while let Some(widget) = child {
            if index != 1 {
                let click = gtk::GestureClick::new();
                let handler = handler.clone();
                let step = if index == 0 { -1 } else { 1 };
                click.connect_released(move |_, _, _, _| handler(step));
                widget.add_controller(click);
            }
            child = widget.next_sibling();
            index += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_hits_yellow_and_red_at_the_dbfs_stops() {
        let green = (0.0, 1.0, 0.0);
        let yellow = (1.0, 1.0, 0.0);
        let red = (1.0, 0.0, 0.0);
        assert_eq!(gradient(green, yellow, red, 0.0), green);
        assert_eq!(gradient(green, yellow, red, 0.75), yellow);
        assert_eq!(gradient(green, yellow, red, 0.9375), red);
        assert_eq!(gradient(green, yellow, red, 1.0), red);
    }

    #[test]
    fn meter_has_twenty_four_segments() {
        assert_eq!(METER_SEGMENTS, 24);
    }

    fn status_for(state: State) -> Status {
        match state {
            State::Muted => Status {
                enabled: true,
                live: false,
                ..Status::default()
            },
            State::Live => Status {
                enabled: true,
                live: true,
                ..Status::default()
            },
            State::Off => Status {
                enabled: false,
                live: true,
                ..Status::default()
            },
        }
    }

    /// Every slot keeps its allocation when the state changes. Needs a display;
    /// skipped where GTK cannot open one (the build container).
    #[test]
    fn status_slots_stay_put_across_states() {
        if gtk::init().is_err() {
            eprintln!("skipping status layout test: no display");
            return;
        }
        let block = StatusBlock::new();
        let window = gtk::Window::new();
        window.set_child(Some(&block.widget));
        window.set_default_size(640, 220);
        window.present();
        gtk::test_widget_wait_for_draw(&block.widget);

        let mut seen = Vec::new();
        for state in [State::Muted, State::Live, State::Off] {
            block.show(&status_for(state));
            gtk::test_widget_wait_for_draw(&block.widget);
            seen.push((
                block.word.compute_bounds(&block.widget),
                block.hint.compute_bounds(&block.widget),
                block.sprite.widget.compute_bounds(&block.widget),
                block.meter.widget.compute_bounds(&block.widget),
            ));
        }
        assert_eq!(seen[0], seen[1], "live must not move the status slots");
        assert_eq!(seen[1], seen[2], "off must not move the status slots");
    }
}
