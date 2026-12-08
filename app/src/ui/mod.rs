//! GTK4 front end: a superwhisper-style settings panel.

pub mod capture;
pub mod style;
pub mod theme;
pub mod window;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::audio::SourceEntry;
use crate::autostart;
use crate::config::{Bind, Config, MicSelection, APP_ID, APP_NAME};
use crate::engine::{self, EngineHandle, Msg, Status, UiEvent, APP_VERSION};
use crate::input::DeviceEntry;
use crate::ipc;
use crate::tray::{Tray, UiAction};
use window::{Row, Selector, Slider, Switch, View};

/// Run the GUI. `start_hidden` skips presenting the window on first activate.
pub fn run(cfg: Config, start_hidden: bool) -> i32 {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::empty())
        .build();
    glib::set_application_name(APP_NAME);
    glib::set_prgname(Some("holdmic"));

    let slot: Rc<RefCell<Option<Rc<Ui>>>> = Rc::new(RefCell::new(None));
    let autostart_error = RefCell::new(autostart::apply(cfg.start_at_login));

    app.connect_startup({
        let slot = slot.clone();
        let cfg = cfg.clone();
        move |app| {
            let style = style::Style::install(None);
            let ui = Ui::startup(app, cfg.clone(), start_hidden, style);
            if let Some(problem) = autostart_error.borrow_mut().take() {
                eprintln!("{problem}");
            }
            *slot.borrow_mut() = Some(ui);
        }
    });

    app.connect_activate({
        let slot = slot.clone();
        move |_| {
            if let Some(ui) = slot.borrow().as_ref().cloned() {
                ui.first_activate();
            }
        }
    });

    app.connect_shutdown({
        let slot = slot.clone();
        move |_| {
            if let Some(ui) = slot.borrow().as_ref().cloned() {
                ui.shutdown();
            }
        }
    });

    // Our own arguments were handled in main; keep them away from GApplication,
    // which would reject unknown options before it can forward an activation.
    i32::from(app.run_with_args::<&str>(&[]))
}

struct Controls {
    ptt: Switch,
    mic: Selector,
    delay: Selector,
    cues: Switch,
    cue_slider: Slider,
    cue_value: gtk::Label,
    login: Switch,
    hidden: Switch,

    diag_input: gtk::Label,
    diag_audio: gtk::Label,
    devices_counts: gtk::Label,
    devices_list: gtk::Box,
    devices_signature: RefCell<String>,
}

struct Ui {
    app: adw::Application,
    cfg: RefCell<Config>,
    status: RefCell<Status>,
    engine: EngineHandle,
    view: Rc<View>,
    style: style::Style,
    tray: RefCell<Option<Tray>>,
    ipc_server: RefCell<Option<ipc::Server>>,
    start_hidden: Cell<bool>,
    first_activate: Cell<bool>,
    tray_actions: async_channel::Sender<UiAction>,
    tray_visible: Cell<bool>,
    /// Kept alive so theme switches keep being watched.
    theme_guard: RefCell<Option<theme::Theme>>,
    controls: RefCell<Option<Controls>>,
    push_rows: RefCell<Vec<Row>>,
    shortcut_rows: RefCell<Vec<Row>>,
    sound_rows: RefCell<Vec<Row>>,
    app_rows: RefCell<Vec<Row>>,
    diag_rows: RefCell<Vec<Row>>,
    /// Focus order for the keyboard navigation.
    rows: RefCell<Vec<Row>>,
    shortcuts_signature: RefCell<String>,
}

impl Ui {
    fn startup(
        app: &adw::Application,
        cfg: Config,
        start_hidden: bool,
        style: style::Style,
    ) -> Rc<Self> {
        let window_mode = crate::windowmode::detect();
        eprintln!("window mode: {}", window_mode.as_str());
        let (engine_events, engine_rx) = mpsc::channel::<UiEvent>();
        let engine = engine::spawn(cfg.clone(), window_mode, Some(engine_events));

        let view = Rc::new(View::build(app, &cfg, window_mode));
        let initial = engine.shared.latest().unwrap_or_default();
        let (action_tx, action_rx) = async_channel::unbounded::<UiAction>();

        let ui = Rc::new(Self {
            app: app.clone(),
            cfg: RefCell::new(cfg),
            status: RefCell::new(initial.clone()),
            engine,
            view: view.clone(),
            style,
            tray: RefCell::new(None),
            ipc_server: RefCell::new(None),
            start_hidden: Cell::new(start_hidden),
            first_activate: Cell::new(true),
            tray_actions: action_tx.clone(),
            tray_visible: Cell::new(false),
            theme_guard: RefCell::new(None),
            controls: RefCell::new(None),
            push_rows: RefCell::new(Vec::new()),
            shortcut_rows: RefCell::new(Vec::new()),
            sound_rows: RefCell::new(Vec::new()),
            app_rows: RefCell::new(Vec::new()),
            diag_rows: RefCell::new(Vec::new()),
            rows: RefCell::new(Vec::new()),
            shortcuts_signature: RefCell::new(String::new()),
        });

        wire(&ui);
        ui.build_controls();
        ui.install_keys();
        ui.install_theme();
        ui.install_actions();
        ui.sync_shortcuts();
        ui.apply_status(&initial);

        // Engine events -> GTK main loop.
        let (event_tx, event_rx) = async_channel::unbounded::<UiEvent>();
        std::thread::Builder::new()
            .name("holdmic-ui-events".into())
            .spawn(move || {
                while let Ok(event) = engine_rx.recv() {
                    if event_tx.send_blocking(event).is_err() {
                        break;
                    }
                }
            })
            .ok();
        glib::MainContext::default().spawn_local({
            let ui = ui.clone();
            async move {
                while let Ok(event) = event_rx.recv().await {
                    match event {
                        UiEvent::Status(status) => ui.apply_status(&status),
                        UiEvent::Level(frame) => ui.view.set_meter(frame.level, frame.peak),
                        UiEvent::Show(section) => ui.present_section(section.as_deref()),
                        UiEvent::Quit => ui.finish_quit(),
                    }
                }
            }
        });

        // Tray. Missing status notifier support is not fatal; a bar client
        // can hide it.
        ui.sync_tray(initial.tray_visible);
        glib::MainContext::default().spawn_local({
            let ui = ui.clone();
            async move {
                while let Ok(action) = action_rx.recv().await {
                    match action {
                        UiAction::Show => ui.present(),
                        UiAction::Quit => ui.request_quit(),
                    }
                }
            }
        });

        // IPC socket.
        match ipc::serve(&ui.engine) {
            Ok(server) => *ui.ipc_server.borrow_mut() = Some(server),
            Err(err) => eprintln!("cannot open the control socket: {err}"),
        }

        ui
    }

    /// Build the form rows and keep the widgets that change with the status.
    fn build_controls(self: &Rc<Self>) {
        let view = &self.view;

        // Push to talk.
        let ptt = Switch::new();
        {
            let ui = self.clone();
            ptt.connect_toggled(move |on| {
                if ui.cfg.borrow().enabled == on {
                    return;
                }
                ui.cfg.borrow_mut().enabled = on;
                let _ = ui.engine.tx.send(Msg::Enable(on));
            });
        }
        let ptt_toggle = {
            let ptt = ptt.clone();
            Rc::new(move |_| ptt.toggle()) as Rc<dyn Fn(i32)>
        };
        let ptt_row = view.add_row(&view.push_section, "Enabled", &ptt.widget, false, Some(ptt_toggle), None);
        self.push_rows.borrow_mut().push(ptt_row);

        let mic = Selector::new("System default");
        {
            let ui = self.clone();
            mic.connect_step(move |step| ui.cycle_meter_source(step));
        }
        let mic_change = {
            let ui = self.clone();
            Rc::new(move |step| ui.cycle_meter_source(step)) as Rc<dyn Fn(i32)>
        };
        let mic_row = view.add_row(&view.push_section, "Microphone", &mic.widget, true, Some(mic_change), None);
        self.push_rows.borrow_mut().push(mic_row);

        let delay = Selector::new("150 ms");
        {
            let ui = self.clone();
            delay.connect_step(move |step| ui.cycle_delay(step));
        }
        let delay_change = {
            let ui = self.clone();
            Rc::new(move |step| ui.cycle_delay(step)) as Rc<dyn Fn(i32)>
        };
        let delay_row = view.add_row(&view.push_section, "Release delay", &delay.widget, true, Some(delay_change), None);
        self.push_rows.borrow_mut().push(delay_row);

        // Sound.
        let cues = Switch::new();
        {
            let ui = self.clone();
            cues.connect_toggled(move |on| {
                if ui.cfg.borrow().sound_cues == on {
                    return;
                }
                ui.commit(|cfg| cfg.sound_cues = on);
            });
        }
        let cues_toggle = {
            let cues = cues.clone();
            Rc::new(move |_| cues.toggle()) as Rc<dyn Fn(i32)>
        };
        let cues_row = view.add_row(&view.sound_section, "Sound cues", &cues.widget, false, Some(cues_toggle), None);
        self.sound_rows.borrow_mut().push(cues_row);

        let cue_slider = Slider::new();
        let cue_value = gtk::Label::new(Some("94%"));
        cue_value.add_css_class("row-suffix");
        cue_value.set_margin_start(10);
        let cue_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        cue_box.append(&cue_slider.widget);
        cue_box.append(&cue_value);
        {
            let ui = self.clone();
            cue_slider.connect_changed(move |value| {
                ui.controls_value_label(value);
                if ui.cfg.borrow().cue_volume == value {
                    return;
                }
                ui.commit(|cfg| cfg.cue_volume = value);
            });
        }
        let cue_change = {
            let cue_slider = cue_slider.clone();
            Rc::new(move |step| cue_slider.nudge(step)) as Rc<dyn Fn(i32)>
        };
        let cue_row = view.add_row(&view.sound_section, "Cue volume", &cue_box, true, Some(cue_change), None);
        self.sound_rows.borrow_mut().push(cue_row);

        // Application.
        let login = Switch::new();
        {
            let ui = self.clone();
            login.connect_toggled(move |on| {
                if ui.cfg.borrow().start_at_login == on {
                    return;
                }
                ui.commit(|cfg| cfg.start_at_login = on);
                if let Some(problem) = autostart::apply(on) {
                    eprintln!("{problem}");
                }
            });
        }
        let login_toggle = {
            let login = login.clone();
            Rc::new(move |_| login.toggle()) as Rc<dyn Fn(i32)>
        };
        let login_row = view.add_row(&view.app_section, "Start at login", &login.widget, false, Some(login_toggle), None);
        self.app_rows.borrow_mut().push(login_row);

        let hidden = Switch::new();
        {
            let ui = self.clone();
            hidden.connect_toggled(move |on| {
                if ui.cfg.borrow().start_hidden == on {
                    return;
                }
                ui.commit(|cfg| cfg.start_hidden = on);
            });
        }
        let hidden_toggle = {
            let hidden = hidden.clone();
            Rc::new(move |_| hidden.toggle()) as Rc<dyn Fn(i32)>
        };
        let hidden_row = view.add_row(&view.app_section, "Start hidden", &hidden.widget, false, Some(hidden_toggle), None);
        self.app_rows.borrow_mut().push(hidden_row);

        // Diagnostics.
        let diag_input = gtk::Label::new(Some("unknown"));
        diag_input.add_css_class("row-value-text");
        diag_input.set_xalign(0.0);
        diag_input.set_wrap(true);
        diag_input.set_max_width_chars(56);
        let input_row = view.add_row(&view.diag_section, "Input access", &diag_input, false, None, None);
        self.diag_rows.borrow_mut().push(input_row);

        let devices_counts = gtk::Label::new(Some("0 readable · 0 blocked"));
        devices_counts.add_css_class("row-value-text");
        devices_counts.set_xalign(0.0);
        devices_counts.set_wrap(true);
        devices_counts.set_max_width_chars(56);
        let devices_row = view.add_row(&view.diag_section, "Devices", &devices_counts, false, None, None);
        self.diag_rows.borrow_mut().push(devices_row);

        let devices_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        devices_list.set_margin_start(8);
        devices_list.set_margin_top(6);
        devices_list.set_margin_bottom(4);
        view.diag_section.append(&devices_list);

        let recheck = gtk::Label::new(Some("Recheck devices"));
        recheck.add_css_class("add-row");
        recheck.set_xalign(0.0);
        {
            let ui = self.clone();
            let activate: Rc<dyn Fn()> = Rc::new(move || {
                let _ = ui.engine.tx.send(Msg::Rescan);
            });
            let row = view.add_row(&view.diag_section, "Recheck devices", &gtk::Box::new(gtk::Orientation::Horizontal, 0), false, None, Some(activate));
            if let Some(label) = row.root.first_child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                label.add_css_class("dim-label");
            }
            self.diag_rows.borrow_mut().push(row);
        }

        let diag_audio = gtk::Label::new(Some("unknown"));
        diag_audio.add_css_class("row-value-text");
        diag_audio.set_xalign(0.0);
        diag_audio.set_wrap(true);
        diag_audio.set_max_width_chars(56);
        let audio_row = view.add_row(&view.diag_section, "Audio", &diag_audio, false, None, None);
        self.diag_rows.borrow_mut().push(audio_row);

        *self.controls.borrow_mut() = Some(Controls {
            ptt,
            mic,
            delay,
            cues,
            cue_slider,
            cue_value,
            login,
            hidden,
            diag_input,
            diag_audio,
            devices_counts,
            devices_list,
            devices_signature: RefCell::new(String::new()),
        });
    }

    fn controls_value_label(&self, value: u8) {
        if let Some(controls) = self.controls.borrow().as_ref() {
            controls.cue_value.set_label(&format!("{value}%"));
        }
    }

    fn install_theme(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let theme = theme::Theme::install(Rc::new(move |palette| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let (live, muted) = match palette {
                Some(palette) => (palette.live_colour(), palette.muted_colour()),
                None => (theme::BRAND_LIVE.to_string(), theme::BRAND_MUTED.to_string()),
            };
            if let (Some(live), Some(muted)) = (theme::rgb(&live), theme::rgb(&muted)) {
                ui.view.status_block.sprite.set_colours(live, muted);
                if let Some(controls) = ui.controls.borrow().as_ref() {
                    controls.ptt.set_accent(live);
                    controls.cues.set_accent(live);
                    controls.login.set_accent(live);
                    controls.hidden.set_accent(live);
                    controls.cue_slider.set_accent(live);
                    // Off track and unlit meter segments: fg mixed into bg so
                    // they read on both light and dark themes.
                    let unlit = palette
                        .and_then(|palette| {
                            theme::blend(&palette.background, &palette.foreground, 0.18)
                        })
                        .and_then(|hex| theme::rgb(&hex));
                    let track = unlit;
                    controls.ptt.set_track(track);
                    controls.cues.set_track(track);
                    controls.login.set_track(track);
                    controls.hidden.set_track(track);
                }
            }
            // The meter's own gradient: theme green -> yellow -> red.
            if let Some(palette) = palette {
                if let (Some(green), Some(yellow), Some(red)) = (
                    theme::rgb(&palette.green),
                    theme::rgb(&palette.yellow),
                    theme::rgb(&palette.red),
                ) {
                    let unlit = theme::blend(&palette.background, &palette.foreground, 0.18)
                        .and_then(|hex| theme::rgb(&hex));
                    ui.view
                        .status_block
                        .set_meter_colours(green, yellow, red, unlit);
                }
            }
            let font = palette.and_then(|palette| palette.font_family.clone());
            ui.style.set_font_family(font.as_deref());
        }));
        // Keep the watcher alive for the life of the UI.
        *self.theme_guard.borrow_mut() = Some(theme);
    }

    fn install_keys(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        let ui = self.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let rows = ui.rows.borrow();
            if rows.is_empty() {
                return glib::Propagation::Proceed;
            }
            let focus = gtk::prelude::RootExt::focus(&ui.view.window);
            let index = rows
                .iter()
                .position(|row| Some(row.root.clone().upcast::<gtk::Widget>()) == focus);
            match key {
                gdk::Key::Up => {
                    let next = match index {
                        Some(0) | None => rows.len() - 1,
                        Some(index) => index - 1,
                    };
                    rows[next].root.grab_focus();
                    glib::Propagation::Stop
                }
                gdk::Key::Down => {
                    let next = match index {
                        Some(index) if index + 1 < rows.len() => index + 1,
                        _ => 0,
                    };
                    rows[next].root.grab_focus();
                    glib::Propagation::Stop
                }
                gdk::Key::Left => {
                    if let Some(index) = index {
                        if let Some(change) = &rows[index].change {
                            change(-1);
                        }
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::Right | gdk::Key::space => {
                    if let Some(index) = index {
                        if let Some(change) = &rows[index].change {
                            change(1);
                        }
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    if let Some(index) = index {
                        if let Some(activate) = &rows[index].activate {
                            activate();
                        }
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::q | gdk::Key::Q | gdk::Key::Escape => {
                    ui.view.window.set_visible(false);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.view.window.add_controller(keys);
    }

    fn install_actions(self: &Rc<Self>) {
        let quit = gio::SimpleAction::new("quit", None);
        {
            let ui = self.clone();
            quit.connect_activate(move |_, _| ui.request_quit());
        }
        self.app.add_action(&quit);

        let about = gio::SimpleAction::new("about", None);
        {
            let ui = self.clone();
            about.connect_activate(move |_, _| ui.show_about());
        }
        self.app.add_action(&about);

        self.app.set_accels_for_action("app.quit", &["<Control>q"]);
    }

    fn first_activate(self: &Rc<Self>) {
        let first = self.first_activate.replace(false);
        if first && self.start_hidden.get() {
            return;
        }
        self.present();
    }

    fn present(self: &Rc<Self>) {
        self.present_section(None);
    }

    /// Show the window and focus a named section (used by the bar widget).
    fn present_section(self: &Rc<Self>, section: Option<&str>) {
        self.view.window.present();
        let ui = self.clone();
        let section = section.map(str::to_string);
        glib::idle_add_local_once(move || match section.as_deref() {
            Some(name) => {
                if let Some(row) = ui.row_for_section(name) {
                    ui.focus_row(&row);
                }
            }
            None => {
                // Focus the first row but keep the status block in view.
                if let Some(row) = ui.rows.borrow().first().cloned() {
                    row.root.grab_focus();
                    ui.view.body_scroll.vadjustment().set_value(0.0);
                }
            }
        });
    }

    fn row_for_section(&self, section: &str) -> Option<Row> {
        match section {
            "push-to-talk" | "enabled" => self.push_rows.borrow().first().cloned(),
            "microphones" | "microphone" => self.push_rows.borrow().get(1).cloned(),
            "release-delay" | "delay" => self.push_rows.borrow().get(2).cloned(),
            "shortcuts" | "shortcut" => self.shortcut_rows.borrow().first().cloned(),
            "sound" | "sound-cues" => self.sound_rows.borrow().first().cloned(),
            "cue-volume" => self.sound_rows.borrow().get(1).cloned(),
            "application" => self.app_rows.borrow().first().cloned(),
            "diagnostics" | "devices" => self.diag_rows.borrow().first().cloned(),
            _ => None,
        }
    }

    fn focus_row(&self, row: &Row) {
        row.root.grab_focus();
        if let Some(bounds) = row.root.compute_bounds(&self.view.body) {
            let adjustment = self.view.body_scroll.vadjustment();
            let max = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
            adjustment.set_value((f64::from(bounds.y()) - 16.0).clamp(adjustment.lower(), max));
        }
    }

    fn sync_tray(&self, visible: bool) {
        if self.tray_visible.replace(visible) == visible {
            return;
        }
        if visible {
            if self.tray.borrow().is_none() {
                let status = self.status.borrow().clone();
                *self.tray.borrow_mut() =
                    Tray::spawn(self.engine.tx.clone(), self.tray_actions.clone(), &status);
            }
        } else if let Some(tray) = self.tray.borrow_mut().take() {
            tray.shutdown();
        }
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name(APP_NAME)
            .application_icon("uk.stov.HoldMic")
            .version(APP_VERSION)
            .developer_name("HoldMic contributors")
            .comments("Keep the microphone muted, live only while a shortcut is held.")
            .license_type(gtk::License::MitX11)
            .build();
        about.present(Some(&self.view.window));
    }

    /// Ask the engine to unmute and stop; the engine confirms with UiEvent::Quit.
    fn request_quit(&self) {
        let _ = self.engine.tx.send(Msg::Quit);
        let app = self.app.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || app.quit());
    }

    fn finish_quit(&self) {
        self.app.quit();
    }

    fn shutdown(&self) {
        if let Some(tray) = self.tray.borrow_mut().take() {
            tray.shutdown();
        }
        let _ = self.ipc_server.borrow_mut().take();
    }

    fn apply_status(self: &Rc<Self>, status: &Status) {
        {
            let mut cfg = self.cfg.borrow_mut();
            if cfg.enabled != status.enabled {
                cfg.enabled = status.enabled;
            }
            if cfg.release_delay_ms != status.release_delay_ms {
                cfg.release_delay_ms = status.release_delay_ms;
            }
        }

        self.view.show_status(status);

        if let Some(controls) = self.controls.borrow().as_ref() {
            let cfg = self.cfg.borrow();
            controls.ptt.set_active(status.enabled);
            controls.mic.set_text(&meter_source_label(&cfg, &status.sources));
            controls.delay.set_text(&format!("{} ms", status.release_delay_ms));
            controls.cues.set_active(cfg.sound_cues);
            controls.cue_slider.set_value(cfg.cue_volume);
            controls.cue_value.set_label(&format!("{}%", cfg.cue_volume));
            controls.login.set_active(cfg.start_at_login);
            controls.hidden.set_active(cfg.start_hidden);
            let input_text = match (
                &status.input_error,
                status.input_ok,
                status.unreadable.is_empty(),
            ) {
                (_, true, true) => "ok".to_string(),
                (_, true, false) => "some devices are unreadable".to_string(),
                (Some(error), false, _) => error.clone(),
                (None, false, _) => "no readable devices".to_string(),
            };
            controls.diag_input.set_label(&input_text);
            controls.diag_input.set_tooltip_text(Some(&input_text));
            controls.devices_counts.set_label(&format!(
                "{} readable · {} blocked",
                status.input_devices,
                status.unreadable.len()
            ));
            sync_device_list(controls, &status.devices);
            let audio_text = match (&status.audio_error, &status.audio_server) {
                (Some(error), _) => error.clone(),
                (None, Some(server)) => format!("ok ({server})"),
                (None, None) => "ok".to_string(),
            };
            controls.diag_audio.set_label(&audio_text);
            controls.diag_audio.set_tooltip_text(Some(&audio_text));
        }

        let banner_text = if !status.unreadable.is_empty() {
            crate::input::access_message(&status.unreadable)
        } else if status.input_known && !status.input_ok {
            match &status.input_error {
                Some(error) => format!("HoldMic can't read input devices: {error}"),
                None => "HoldMic can't read input devices.".to_string(),
            }
        } else {
            String::new()
        };
        self.view.banner.set_label(&banner_text);
        self.view.banner.set_visible(!banner_text.is_empty());

        self.status.replace(status.clone());

        if let Some(tray) = self.tray.borrow().as_ref() {
            tray.update(status);
        }
    }

    fn commit(&self, mutate: impl FnOnce(&mut Config)) {
        let cfg = {
            let mut current = self.cfg.borrow_mut();
            mutate(&mut current);
            current.clone()
        };
        let _ = self.engine.tx.send(Msg::Apply(Box::new(cfg)));
    }

    fn cycle_meter_source(self: &Rc<Self>, step: i32) {
        let mut options: Vec<Option<String>> = vec![None];
        options.extend(
            self.status
                .borrow()
                .sources
                .iter()
                .filter(|source| !source.is_monitor)
                .map(|source| Some(source.name.clone())),
        );
        let current = self
            .cfg
            .borrow()
            .meter_source
            .clone();
        let index = options
            .iter()
            .position(|option| *option == current)
            .unwrap_or(0);
        let next = (index as i32 + step).rem_euclid(options.len() as i32) as usize;
        let selected = options[next].clone();
        if self.cfg.borrow().meter_source == selected {
            return;
        }
        self.commit(|cfg| cfg.meter_source = selected);
    }

    fn cycle_delay(self: &Rc<Self>, step: i32) {
        let current = self.cfg.borrow().release_delay_ms as i32;
        let next = (current + step * 50).clamp(0, 1000) as u32;
        if self.cfg.borrow().release_delay_ms == next {
            return;
        }
        self.commit(|cfg| cfg.release_delay_ms = next);
    }

    /// Rebuild the shortcut rows when the shortcuts or their microphones change.
    fn sync_shortcuts(self: &Rc<Self>) {
        let (signature, binds, sources) = {
            let cfg = self.cfg.borrow();
            let status = self.status.borrow();
            let signature = cfg
                .binds
                .iter()
                .map(|bind| {
                    format!(
                        "{}|{}|{}",
                        bind.id,
                        bind.shortcut(),
                        shortcut_value(bind, &status.sources)
                    )
                })
                .collect::<Vec<_>>()
                .join(";");
            (signature, cfg.binds.clone(), status.sources.clone())
        };
        if *self.shortcuts_signature.borrow() == signature {
            return;
        }
        *self.shortcuts_signature.borrow_mut() = signature;

        for row in self.shortcut_rows.borrow_mut().drain(..) {
            self.view.shortcuts_section.remove(&row.root);
        }

        for (index, bind) in binds.iter().enumerate() {
            let value = Selector::new(&shortcut_value(bind, &sources));
            let ui = self.clone();
            let id = bind.id.clone();
            let activate: Rc<dyn Fn()> = Rc::new(move || ui.edit_bind(&id));
            let label = if index == 0 {
                "Push to talk".to_string()
            } else {
                format!("Push to talk {}", index + 1)
            };
            let row = self.view.add_row(
                &self.view.shortcuts_section,
                &label,
                &value.widget,
                false,
                None,
                Some(activate),
            );
            self.shortcut_rows.borrow_mut().push(row);
        }

        {
            let ui = self.clone();
            let activate: Rc<dyn Fn()> = Rc::new(move || ui.add_bind());
            let row = self.view.add_row(
                &self.view.shortcuts_section,
                "Add shortcut",
                &gtk::Box::new(gtk::Orientation::Horizontal, 0),
                false,
                None,
                Some(activate),
            );
            if let Some(label) = row.root.first_child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                label.add_css_class("dim-label");
            }
            self.shortcut_rows.borrow_mut().push(row);
        }

        self.rebuild_rows();
    }

    fn rebuild_rows(&self) {
        let mut all: Vec<Row> = Vec::new();
        all.extend(self.push_rows.borrow().iter().cloned());
        all.extend(self.shortcut_rows.borrow().iter().cloned());
        all.extend(self.sound_rows.borrow().iter().cloned());
        all.extend(self.app_rows.borrow().iter().cloned());
        all.extend(self.diag_rows.borrow().iter().cloned());
        *self.rows.borrow_mut() = all;
    }

    fn window_mode(&self) -> crate::windowmode::WindowMode {
        crate::windowmode::detect()
    }

    fn edit_bind(self: &Rc<Self>, id: &str) {
        let template = self
            .cfg
            .borrow()
            .binds
            .iter()
            .find(|bind| bind.id == id)
            .cloned();
        let Some(template) = template else { return };
        let sources = self.status.borrow().sources.clone();
        let removable = self.cfg.borrow().binds.len() > 1;
        let ui = self.clone();
        let remove_ui = self.clone();
        let remove_id = id.to_string();
        capture::open(
            &self.view.window,
            self.engine.tx.clone(),
            capture::Request {
                template,
                is_new: false,
                sources,
                removable,
                mode: ui.window_mode(),
            },
            Box::new(move |updated| {
                ui.commit(|cfg| {
                    if let Some(slot) = cfg.binds.iter_mut().find(|bind| bind.id == updated.id) {
                        *slot = updated;
                    }
                });
            }),
            removable.then(|| {
                Box::new(move || remove_ui.remove_bind(&remove_id)) as Box<dyn Fn()>
            }),
        );
    }

    fn add_bind(self: &Rc<Self>) {
        let id = self.cfg.borrow().next_bind_id();
        let template = Bind::new(&id);
        let sources = self.status.borrow().sources.clone();
        let ui = self.clone();
        capture::open(
            &self.view.window,
            self.engine.tx.clone(),
            capture::Request {
                template,
                is_new: true,
                sources,
                removable: false,
                mode: ui.window_mode(),
            },
            Box::new(move |new_bind| {
                ui.commit(|cfg| cfg.binds.push(new_bind));
            }),
            None,
        );
    }

    fn remove_bind(self: &Rc<Self>, id: &str) {
        self.commit(|cfg| {
            if cfg.binds.len() > 1 {
                cfg.binds.retain(|bind| bind.id != id);
            }
        });
    }
}

fn wire(ui: &Rc<Ui>) {
    let view = &ui.view;

    // Closing the window hides it; HoldMic keeps running in the tray.
    view.window.connect_close_request({
        let window = view.window.clone();
        move |_| {
            window.set_visible(false);
            glib::Propagation::Stop
        }
    });

    // Keep the display in sync with dark/light preference changes.
    if let Some(settings) = gtk::Settings::default() {
        let window = view.window.clone();
        settings.connect_gtk_application_prefer_dark_theme_notify(move |_| {
            window.queue_draw();
        });
    }
    if let Some(display) = gdk::Display::default() {
        let manager = adw::StyleManager::for_display(&display);
        let window = view.window.clone();
        manager.connect_dark_notify(move |_| window.queue_draw());
    }
}

/// "Mouse 5 · All mics · Any device", short enough for one row.
fn shortcut_value(bind: &Bind, sources: &[SourceEntry]) -> String {
    let mics = match &bind.mics {
        MicSelection::All => "All mics".to_string(),
        MicSelection::List(names) => {
            if names.len() == 1 {
                let description = sources
                    .iter()
                    .find(|source| source.name == names[0])
                    .map(|source| source.description.clone())
                    .unwrap_or_else(|| names[0].clone());
                format!("{description} only")
            } else {
                format!("{} mics", names.len())
            }
        }
    };
    format!("{} · {}", short_shortcut(bind), mics)
}

/// Shortcut without the parenthesised alias ("Mouse 5", not "Mouse 5 (Forward)").
fn short_shortcut(bind: &Bind) -> String {
    let mut parts: Vec<String> = bind
        .modifiers
        .iter()
        .map(|name| {
            let mut chars = name.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect();
    let label = bind.bind_label();
    let label = match label.find(" (") {
        Some(index) => label[..index].to_string(),
        None => label,
    };
    parts.push(label);
    parts.join("+")
}

/// Label for the microphone selector.
fn meter_source_label(cfg: &Config, sources: &[SourceEntry]) -> String {
    match &cfg.meter_source {
        None => match sources
            .iter()
            .find(|source| !source.is_monitor)
            .map(|source| source.description.clone())
        {
            Some(description) => format!("System default ({description})"),
            None => "System default".to_string(),
        },
        Some(name) => sources
            .iter()
            .find(|source| &source.name == name)
            .map(|source| source.description.clone())
            .unwrap_or_else(|| name.clone()),
    }
}

/// Right-hand status of a readable device.
fn device_status(device: &DeviceEntry) -> String {
    match &device.group {
        Some(group) => format!("{group} · ok"),
        None => "ok".to_string(),
    }
}

/// Fill the diagnostics device list: name on the left, access status on the
/// right. Rebuilt only when the list changes.
fn sync_device_list(controls: &Controls, devices: &[DeviceEntry]) {
    let signature = devices
        .iter()
        .map(|device| {
            format!(
                "{}|{}",
                device.name,
                device.group.clone().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    if *controls.devices_signature.borrow() == signature {
        return;
    }
    *controls.devices_signature.borrow_mut() = signature;

    while let Some(child) = controls.devices_list.first_child() {
        controls.devices_list.remove(&child);
    }
    for device in devices {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("device-row");
        let name = gtk::Label::new(Some(&device.name));
        name.add_css_class("device-name");
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_selectable(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let status = gtk::Label::new(Some(&device_status(device)));
        status.add_css_class("device-status");
        status.set_xalign(1.0);
        status.set_selectable(true);
        row.append(&name);
        row.append(&status);
        controls.devices_list.append(&row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str, description: &str, monitor: bool) -> SourceEntry {
        SourceEntry {
            name: name.into(),
            description: description.into(),
            is_virtual: false,
            is_monitor: monitor,
            muted: false,
        }
    }

    #[test]
    fn shortcut_values_read_well() {
        let sources = vec![source("mic-a", "USB Microphone", false)];
        let bind = Bind::default();
        assert_eq!(shortcut_value(&bind, &sources), "Mouse 5 · All mics");
        let one = Bind {
            mics: MicSelection::List(vec!["mic-a".into()]),
            ..Bind::default()
        };
        assert_eq!(shortcut_value(&one, &sources), "Mouse 5 · USB Microphone only");
        let modified = Bind {
            modifiers: vec!["ctrl".into()],
            bind: "KEY_F13".into(),
            ..Bind::default()
        };
        assert_eq!(shortcut_value(&modified, &sources), "Ctrl+F13 · All mics");
    }

    #[test]
    fn meter_source_labels() {
        let sources = vec![source("mic-a", "USB Microphone", false)];
        let cfg = Config::default();
        assert_eq!(
            meter_source_label(&cfg, &sources),
            "System default (USB Microphone)"
        );
        let cfg = Config {
            meter_source: Some("mic-a".into()),
            ..Config::default()
        };
        assert_eq!(meter_source_label(&cfg, &sources), "USB Microphone");
    }

    #[test]
    fn device_status_reads_well() {
        let with_group = DeviceEntry {
            name: "Razer DeathAdder".into(),
            group: Some("openrazer".into()),
        };
        assert_eq!(device_status(&with_group), "openrazer · ok");
        let no_group = DeviceEntry {
            name: "Unknown".into(),
            group: None,
        };
        assert_eq!(device_status(&no_group), "ok");
    }
}
