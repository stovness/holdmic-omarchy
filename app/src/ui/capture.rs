//! "Record a shortcut" dialog, in the same flat panel style as the window.
//!
//! Keys are captured from evdev (through the engine), not from GTK, so mouse
//! side buttons and keys pressed while another window is focused are seen too.
//! The capture locks after the first accepted key; left/right click and the
//! keys that drive the dialog are never captured.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use adw::prelude::*;
use gtk::gdk;
use gtk::glib;
use gtk::glib::Propagation;

use crate::audio::SourceEntry;
use crate::config::{Bind, MicSelection};
use crate::engine::{now_ms, CaptureSink, CapturedKey, Msg};
use crate::keys;
use crate::windowmode::WindowMode;

const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const KEY_ESC: u16 = 1;
const KEY_ENTER: u16 = 28;
const KEY_KPENTER: u16 = 96;

/// Presses this soon after arming are the click that armed the dialog.
pub const ARM_GRACE_MS: u64 = 150;

const BLOCKED_CLICK_HINT: &str = "Left and right click can't be used as the shortcut";
const WAITING: &str = "Press a key or mouse button";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    Ignored,
    Captured,
}

/// Pure capture logic, kept away from GTK so it can be tested.
#[derive(Debug, Default)]
pub struct CaptureState {
    captured: Option<CapturedKey>,
    armed: bool,
    armed_at: u64,
}

impl CaptureState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prefill(&mut self, key: CapturedKey) {
        self.captured = Some(key);
        self.armed = false;
    }

    pub fn captured(&self) -> Option<&CapturedKey> {
        self.captured.as_ref()
    }

    pub fn is_armed(&self) -> bool {
        self.armed
    }

    pub fn is_locked(&self) -> bool {
        self.captured.is_some()
    }

    pub fn arm(&mut self, now_ms: u64) {
        self.captured = None;
        self.armed = true;
        self.armed_at = now_ms;
    }

    pub fn disarm(&mut self) {
        self.armed = false;
    }

    pub fn feed(&mut self, now_ms: u64, code: u16, label: String, modifiers: Vec<String>) -> Feed {
        if !self.armed || self.captured.is_some() {
            return Feed::Ignored;
        }
        if now_ms.saturating_sub(self.armed_at) < ARM_GRACE_MS {
            return Feed::Ignored;
        }
        if keys::is_modifier(code) || is_dialog_key(code) || is_pointer_click(code) {
            return Feed::Ignored;
        }
        self.captured = Some(CapturedKey {
            code,
            label,
            modifiers,
        });
        self.armed = false;
        Feed::Captured
    }
}

fn is_pointer_click(code: u16) -> bool {
    matches!(code, BTN_LEFT | BTN_RIGHT)
}

fn is_dialog_key(code: u16) -> bool {
    matches!(code, KEY_ESC | KEY_ENTER | KEY_KPENTER)
}

/// What the dialog is opened for.
pub struct Request {
    /// Carries the id, and for an existing shortcut the key and microphone
    /// selection.
    pub template: Bind,
    /// Nothing is recorded yet (new shortcut).
    pub is_new: bool,
    pub sources: Vec<SourceEntry>,
    /// Show the remove button (more than one shortcut exists).
    pub removable: bool,
    /// Floating sessions get a title bar with a close button.
    pub mode: WindowMode,
}

/// Show the dialog. `on_save` receives the edited bind.
pub fn open(
    parent: &adw::ApplicationWindow,
    engine: Sender<Msg>,
    request: Request,
    on_save: Box<dyn Fn(Bind) + 'static>,
    on_remove: Option<Box<dyn Fn() + 'static>>,
) {
    let Request {
        template,
        is_new,
        sources,
        removable,
        mode,
    } = request;
    let dialog = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(if is_new { "New shortcut" } else { "Shortcut" })
        .default_width(500)
        .default_height(640)
        .build();
    dialog.set_decorated(false);
    dialog.add_css_class("terminal-window");

    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.add_css_class("terminal");
    panel.add_css_class("dialog-panel");

    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.add_css_class("terminal-body");

    // No title bar: the title is the first line of the content.
    let title = gtk::Label::new(Some(if is_new { "New shortcut" } else { "Edit shortcut" }));
    title.add_css_class("dialog-title");
    title.set_xalign(0.0);
    body.append(&title);

    let capture_box = gtk::Label::new(Some(""));
    capture_box.add_css_class("capture-box");
    capture_box.set_wrap(true);
    capture_box.set_xalign(0.0);
    capture_box.set_label(&if is_new {
        "No shortcut yet".to_string()
    } else {
        format!("Current: {}", shortcut_text_of(&template))
    });

    let record_button = gtk::Button::with_label("Record");
    record_button.add_css_class("term-action");
    record_button.add_css_class("pri");
    record_button.set_halign(gtk::Align::Center);

    body.append(&capture_box);
    body.append(&record_button);

    // Microphones.
    let mic_title = gtk::Label::new(Some("Microphones"));
    mic_title.add_css_class("section-title");
    mic_title.set_xalign(0.0);
    mic_title.set_margin_top(8);
    body.append(&mic_title);

    let mic_tiles = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let all_tile = tile("All microphones");
    let choose_tile = tile("Choose microphones");
    mic_tiles.append(&all_tile);
    mic_tiles.append(&choose_tile);
    body.append(&mic_tiles);

    let checklist = gtk::Box::new(gtk::Orientation::Vertical, 0);
    checklist.add_css_class("checklist");
    let mut checks: Vec<(gtk::Button, String, Rc<Cell<bool>>, String)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for source in sources.iter().filter(|source| !source.is_monitor) {
        let mut label = source.description.clone();
        if source.is_virtual {
            label.push_str(" (virtual)");
        }
        let active = Rc::new(Cell::new(template.mics.covers(&source.name)));
        let button = check_row(&label, active.get());
        checklist.append(&button);
        checks.push((button, source.name.clone(), active, label));
        seen.push(source.name.clone());
    }
    if let MicSelection::List(names) = &template.mics {
        for name in names {
            if !seen.iter().any(|known| known == name) {
                let active = Rc::new(Cell::new(true));
                let label = format!("{name} (not found)");
                let button = check_row(&label, true);
                checklist.append(&button);
                checks.push((button, name.clone(), active, label));
            }
        }
    }
    body.append(&checklist);
    let needs_mic = gtk::Label::new(Some("Pick at least one microphone"));
    needs_mic.add_css_class("term-hint");
    needs_mic.set_xalign(0.0);
    needs_mic.set_visible(false);
    body.append(&needs_mic);

    let hint = gtk::Label::new(Some(BLOCKED_CLICK_HINT));
    hint.add_css_class("term-hint");
    hint.set_xalign(0.0);
    body.append(&hint);

    // Footer.
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    footer.add_css_class("dialog-footer");
    let remove_button = gtk::Button::with_label("Remove");
    remove_button.add_css_class("term-action");
    remove_button.set_visible(removable);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let cancel_button = gtk::Button::with_label("Cancel");
    cancel_button.add_css_class("term-action");
    let save_button = gtk::Button::with_label("Save");
    save_button.add_css_class("term-action");
    save_button.add_css_class("pri");
    save_button.set_sensitive(false);
    footer.append(&remove_button);
    footer.append(&spacer);
    footer.append(&cancel_button);
    footer.append(&save_button);
    body.append(&footer);

    panel.append(&body);

    if mode == WindowMode::Floating {
        // The dialog has no title bar of its own; floating sessions need a
        // visible close button.
        let header = adw::HeaderBar::new();
        header.add_css_class("dialog-titlebar");
        header.add_css_class("flat");
        header.set_title_widget(Some(&adw::WindowTitle::new(
            if is_new { "New shortcut" } else { "Edit shortcut" },
            "",
        )));
        let close_button = gtk::Button::from_icon_name("window-close-symbolic");
        close_button.add_css_class("flat");
        close_button.set_tooltip_text(Some("Cancel"));
        {
            let dialog = dialog.clone();
            close_button.connect_clicked(move |_| dialog.close());
        }
        header.pack_end(&close_button);
        header.set_show_start_title_buttons(false);
        header.set_show_end_title_buttons(false);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&panel));
        dialog.set_child(Some(&toolbar));
    } else {
        dialog.set_child(Some(&panel));
    }

    let state = Rc::new(RefCell::new(CaptureState::new()));
    let alive = Rc::new(Cell::new(true));
    let (channel, receiver) = async_channel::unbounded::<CapturedKey>();

    // Microphone choice.
    let mic_choice = Rc::new(Cell::new(if template.mics.is_all() {
        MicChoice::All
    } else {
        MicChoice::Choose
    }));

    if !is_new {
        state.borrow_mut().prefill(CapturedKey {
            code: template.bind_code(),
            label: template.bind_label(),
            modifiers: template.modifiers.clone(),
        });
        record_button.set_label("Record again");
    }

    // Ends the dialog's life: stop the listener and wake the event task.
    let cleanup: Rc<dyn Fn()> = {
        let engine = engine.clone();
        let alive = alive.clone();
        let channel = channel.clone();
        let state = state.clone();
        Rc::new(move || {
            if alive.replace(false) {
                channel.close();
                let mut state = state.borrow_mut();
                if state.is_armed() {
                    let _ = engine.send(Msg::StopCapture);
                }
                state.disarm();
            }
        })
    };
    let close: Rc<dyn Fn()> = {
        let cleanup = cleanup.clone();
        let dialog = dialog.clone();
        Rc::new(move || {
            cleanup();
            dialog.close();
        })
    };

    let refresh: Rc<dyn Fn()> = {
        let state = state.clone();
        let save_button = save_button.clone();
        let mic_choice = mic_choice.clone();
        let checks = checks.clone();
        let needs_mic = needs_mic.clone();
        let all_tile = all_tile.clone();
        let choose_tile = choose_tile.clone();
        let checklist = checklist.clone();
        Rc::new(move || {
            set_tile(&all_tile, mic_choice.get() == MicChoice::All);
            set_tile(&choose_tile, mic_choice.get() == MicChoice::Choose);
            checklist.set_visible(mic_choice.get() == MicChoice::Choose);
            let captured = state.borrow().is_locked();
            let chosen = checks.iter().filter(|(_, _, active, _)| active.get()).count();
            let choose = mic_choice.get() == MicChoice::Choose;
            needs_mic.set_visible(choose && chosen == 0);
            save_button.set_sensitive(captured && (!choose || chosen > 0));
        })
    };

    // Record arms the capture.
    {
        let state = state.clone();
        let channel = channel.clone();
        let engine = engine.clone();
        let capture_box = capture_box.clone();
        let record_button = record_button.clone();
        let refresh = refresh.clone();
        record_button.connect_clicked(move |button| {
            state.borrow_mut().arm(now_ms());
            let sink: CaptureSink = {
                let channel = channel.clone();
                Box::new(move |key| {
                    let _ = channel.try_send(key);
                })
            };
            if engine.send(Msg::StartCapture(sink)).is_err() {
                return;
            }
            capture_box.set_label(&format!("{WAITING} _"));
            capture_box.add_css_class("arm");
            button.set_label("Listening...");
            button.set_sensitive(false);
            refresh();
        });
    }

    // Microphone and device tiles.
    {
        let mic_choice = mic_choice.clone();
        let refresh = refresh.clone();
        all_tile.connect_clicked(move |_| {
            mic_choice.set(MicChoice::All);
            refresh();
        });
    }
    {
        let mic_choice = mic_choice.clone();
        let refresh = refresh.clone();
        choose_tile.connect_clicked(move |_| {
            mic_choice.set(MicChoice::Choose);
            refresh();
        });
    }
    for (button, _, active, label) in checks.iter() {
        let active = active.clone();
        let label = label.clone();
        let refresh = refresh.clone();
        button.connect_clicked(move |button| {
            active.set(!active.get());
            button.set_label(&format!(
                "[{}] {label}",
                if active.get() { "x" } else { " " }
            ));
            refresh();
        });
    }
    // Save builds the bind from the current choices.
    let save_action: Rc<dyn Fn()> = {
        let state = state.clone();
        let template = template.clone();
        let mic_choice = mic_choice.clone();
        let checks = checks.clone();
        let close = close.clone();
        let on_save = on_save;
        Rc::new(move || {
            let Some(key) = state.borrow().captured().cloned() else {
                return;
            };
            let mics = match mic_choice.get() {
                MicChoice::All => MicSelection::All,
                MicChoice::Choose => {
                    let names: Vec<String> = checks
                        .iter()
                        .filter(|(_, _, active, _)| active.get())
                        .map(|(_, name, _, _)| name.clone())
                        .collect();
                    if names.is_empty() {
                        return;
                    }
                    MicSelection::List(names)
                }
            };
            let mut bind = template.clone();
            bind.bind = keys::code_name(key.code);
            bind.modifiers = key.modifiers.clone();
            bind.mics = mics;
            on_save(bind);
            close();
        })
    };

    // Esc cancels, Enter saves once something is captured.
    let key_controller = gtk::EventControllerKey::new();
    key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let close = close.clone();
        let state = state.clone();
        let save_action = save_action.clone();
        key_controller.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                close();
                Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                if state.borrow().is_locked() {
                    save_action();
                    Propagation::Stop
                } else {
                    Propagation::Proceed
                }
            }
            _ => Propagation::Proceed,
        });
    }
    dialog.add_controller(key_controller);

    // Blinking underscore while listening.
    {
        let blink = Rc::new(Cell::new(true));
        let alive = alive.clone();
        let state = state.clone();
        let capture_box = capture_box.clone();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if !alive.get() {
                return glib::ControlFlow::Break;
            }
            blink.set(!blink.get());
            if state.borrow().is_armed() {
                capture_box.set_label(&format!(
                    "{WAITING}{}",
                    if blink.get() { " _" } else { " " }
                ));
            }
            glib::ControlFlow::Continue
        });
    }

    // Live capture updates.
    {
        let state = state.clone();
        let alive = alive.clone();
        let capture_box = capture_box.clone();
        let record_button = record_button.clone();
        let engine = engine.clone();
        let refresh = refresh.clone();
        let close = close.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Ok(key) = receiver.recv().await {
                if !alive.get() {
                    break;
                }
                if key.code == KEY_ESC {
                    close();
                    break;
                }
                let feed = state.borrow_mut().feed(
                    now_ms(),
                    key.code,
                    key.label.clone(),
                    key.modifiers.clone(),
                );
                if feed != Feed::Captured {
                    continue;
                }
                // Nothing else may reach the dialog after the shortcut is locked.
                let _ = engine.send(Msg::StopCapture);
                let captured = state.borrow();
                let Some(shortcut) = captured.captured() else {
                    continue;
                };
                capture_box.set_label(&shortcut_text(shortcut));
                capture_box.remove_css_class("arm");
                record_button.set_label("Record again");
                record_button.set_sensitive(true);
                drop(captured);
                refresh();
            }
        });
    }

    {
        let save_action = save_action.clone();
        save_button.connect_clicked(move |_| save_action());
    }
    {
        let close = close.clone();
        cancel_button.connect_clicked(move |_| close());
    }
    {
        let cleanup = cleanup.clone();
        dialog.connect_close_request(move |_| {
            cleanup();
            Propagation::Proceed
        });
    }
    if let Some(on_remove) = on_remove {
        let close = close.clone();
        remove_button.connect_clicked(move |_| {
            on_remove();
            close();
        });
    }

    // Initial state of the tiles.
    set_tile(&all_tile, mic_choice.get() == MicChoice::All);
    set_tile(&choose_tile, mic_choice.get() == MicChoice::Choose);
    checklist.set_visible(mic_choice.get() == MicChoice::Choose);
    refresh();
    dialog.present();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MicChoice {
    All,
    Choose,
}

fn tile(label: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("tile");
    button
}

fn set_tile(button: &gtk::Button, selected: bool) {
    if selected {
        button.add_css_class("sel");
    } else {
        button.remove_css_class("sel");
    }
}

fn check_row(label: &str, active: bool) -> gtk::Button {
    let button = gtk::Button::with_label(&format!(
        "[{}] {label}",
        if active { "x" } else { " " }
    ));
    button.add_css_class("term-line");
    button.add_css_class("check-row");
    button.set_halign(gtk::Align::Start);
    button
}

fn shortcut_text_of(bind: &Bind) -> String {
    bind.keycaps().join(" + ")
}

fn shortcut_text(key: &CapturedKey) -> String {
    let mut parts: Vec<String> = key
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
    parts.push(key.label.clone());
    parts.join(" + ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev::KeyCode;

    fn feed_at(state: &mut CaptureState, at: u64, code: u16) -> Feed {
        state.feed(at, code, keys::label(code), Vec::new())
    }

    fn existing() -> CapturedKey {
        CapturedKey {
            code: KeyCode::BTN_EXTRA.code(),
            label: "Mouse 5 (Forward)".into(),
            modifiers: vec!["ctrl".into()],
        }
    }

    #[test]
    fn nothing_is_captured_before_arming() {
        let mut state = CaptureState::new();
        assert!(!state.is_armed());
        assert_eq!(feed_at(&mut state, 10_000, KeyCode::KEY_F13.code()), Feed::Ignored);
        assert!(!state.is_locked());
    }

    #[test]
    fn prefilled_shortcut_is_locked_but_not_listening() {
        let mut state = CaptureState::new();
        state.prefill(existing());
        assert!(state.is_locked());
        assert!(!state.is_armed());
        assert_eq!(
            state.captured().map(|key| key.code),
            Some(KeyCode::BTN_EXTRA.code())
        );
        state.arm(1_000);
        assert!(!state.is_locked());
        assert!(state.is_armed());
    }

    #[test]
    fn arm_then_capture_locks_and_disarms() {
        let mut state = CaptureState::new();
        state.arm(1_000);
        assert_eq!(
            feed_at(&mut state, 1_000 + ARM_GRACE_MS - 1, KeyCode::BTN_EXTRA.code()),
            Feed::Ignored
        );
        assert_eq!(
            feed_at(&mut state, 1_000 + ARM_GRACE_MS, KeyCode::BTN_EXTRA.code()),
            Feed::Captured
        );
        assert!(state.is_locked());
        assert!(!state.is_armed());
        assert_eq!(feed_at(&mut state, 2_000, KeyCode::KEY_A.code()), Feed::Ignored);
    }

    #[test]
    fn re_arming_starts_a_fresh_capture() {
        let mut state = CaptureState::new();
        state.arm(1_000);
        assert_eq!(feed_at(&mut state, 1_500, KeyCode::KEY_F13.code()), Feed::Captured);
        state.arm(5_000);
        assert!(!state.is_locked());
        assert_eq!(feed_at(&mut state, 5_500, KeyCode::KEY_A.code()), Feed::Captured);
    }

    #[test]
    fn left_and_right_click_are_never_captured() {
        let mut state = CaptureState::new();
        state.arm(1_000);
        assert_eq!(feed_at(&mut state, 2_000, BTN_LEFT), Feed::Ignored);
        assert_eq!(feed_at(&mut state, 2_001, BTN_RIGHT), Feed::Ignored);
        assert!(state.is_armed());
        assert_eq!(feed_at(&mut state, 2_002, KeyCode::BTN_EXTRA.code()), Feed::Captured);
    }

    #[test]
    fn modifiers_alone_do_not_lock() {
        let mut state = CaptureState::new();
        state.arm(1_000);
        for code in [
            KeyCode::KEY_LEFTCTRL.code(),
            KeyCode::KEY_RIGHTSHIFT.code(),
            KeyCode::KEY_LEFTALT.code(),
            KeyCode::KEY_LEFTMETA.code(),
        ] {
            assert_eq!(feed_at(&mut state, 2_000, code), Feed::Ignored);
            assert!(state.is_armed());
        }
    }

    #[test]
    fn dialog_keys_are_not_captured() {
        let mut state = CaptureState::new();
        state.arm(1_000);
        for code in [KEY_ESC, KEY_ENTER, KEY_KPENTER] {
            assert_eq!(feed_at(&mut state, 2_000, code), Feed::Ignored);
        }
        assert!(state.is_armed());
    }

    #[test]
    fn shortcut_text_is_sentence_case() {
        let key = existing();
        assert_eq!(shortcut_text(&key), "Ctrl + Mouse 5 (Forward)");
    }
}
