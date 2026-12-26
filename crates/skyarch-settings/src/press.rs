//! Keys that are chosen by pressing them: what is pressed in a window, as [`Keys`]. While it listens Hyprland
//! leaves its own shortcuts alone, so that those can be pressed too.
//!
//! For a shortcut, what goes about in a window goes on as ever: Escape, Tab, Enter and Space alone, and clicks without a
//! key held. None of them can be one. For the keys to talk and to dictate with
//! ([`crate::talk_key`]) all of it is heard.
//!
//! The daemon is told, too: what Hyprland does in spite of that, for the key to talk with, the kill switch and what shuts
//! the microphone, goes on to the window then (`skyarch_choosing` in config/hypr/skyarch.lua).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use gtk::prelude::*;
use gtk::{EventControllerScrollFlags, PropagationPhase, gdk, glib};
use skyarch_system::desktop::Desktop;
use skyarch_system::keys::Keys;

/// xkb's number of Caps Lock, whatever it was made to do.
const CAPS_LOCK: u32 = 66;

/// What keys are chosen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    Shortcut,
    Talking,
}

/// What was pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pressed {
    /// Hyprland's bits of what is held.
    held: u32,
    /// The key as xkb names it, `mouse:275` for a button, `mouse_up` for the wheel.
    name: String,
    /// xkb's number of the key; 0 for a button.
    code: u32,
    /// A modifier that was let go with nothing pressed after it.
    alone: bool,
}

impl Pressed {
    /// As a shortcut's; none for a key without a name.
    pub fn keys(&self) -> Option<Keys> {
        // Only Super can be tapped.
        if self.alone && ["Super_L", "Super_R"].contains(&self.name.as_str()) {
            return Some(Keys::tap());
        }
        // The digits' row goes by its places.
        if (10..20).contains(&self.code) {
            return Keys::of(self.held, &format!("code:{}", self.code));
        }
        Keys::of(self.held, &self.name)
    }

    /// As [`skyarch_system::talk_key`] reads it.
    pub fn talk_key(&self) -> String {
        let held = MODIFIERS.iter().filter(|(.., bit)| self.held & bit != 0);
        let held: String = held.map(|(_, name, _)| format!("{name} + ")).collect();
        held + &self.name
    }
}

/// GTK's, as Hyprland's config names them, and Hyprland's bit for each.
const MODIFIERS: [(gdk::ModifierType, &str, u32); 4] = [
    (gdk::ModifierType::SUPER_MASK, "SUPER", 64),
    (gdk::ModifierType::CONTROL_MASK, "CTRL", 4),
    (gdk::ModifierType::ALT_MASK, "ALT", 8),
    (gdk::ModifierType::SHIFT_MASK, "SHIFT", 1),
];

/// Tells the daemon whether keys are being chosen, away from the main loop and in order. One that isn't there leaves
/// everything as it is, and Hyprland ends it by itself.
fn choosing(on: bool) {
    static TELLS: OnceLock<Sender<bool>> = OnceLock::new();
    let tells = TELLS.get_or_init(|| {
        let (tells, told) = channel();
        thread::spawn(move || {
            for on in told {
                let _ = Desktop::session().and_then(|desktop| desktop.choosing(on));
            }
        });
        tells
    });
    let _ = tells.send(on);
}

/// Listens for as long as it's kept.
pub struct Press {
    window: gtk::Window,
    controllers: Vec<gtk::EventController>,
}

impl std::fmt::Debug for Press {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Press").finish_non_exhaustive()
    }
}

impl Press {
    /// Hands `heard` whatever is pressed in `window`, which is shown already.
    pub fn listen(window: &gtk::Window, what: For, heard: impl Fn(Pressed) + 'static) -> Press {
        choosing(true);
        let heard = Rc::new(move |held, name: String, code, alone| {
            // For some seconds more.
            choosing(true);
            heard(Pressed {
                held,
                name,
                code,
                alone,
            });
        });
        // A modifier that went down, and nothing after it.
        let alone: Rc<RefCell<Option<String>>> = Rc::default();
        let keys = gtk::EventControllerKey::new();
        let (told, first) = (heard.clone(), alone.clone());
        keys.connect_key_pressed(move |_, key, code, held| {
            // What it is without Shift and the like, which are said beside it.
            let plain = gdk::Display::default()
                .and_then(|display| display.translate_key(code, gdk::ModifierType::empty(), 0))
                .map_or(key, |(plain, ..)| plain);
            let name = key_name(plain, code);
            let held = bits(held);
            if is_modifier(&name) {
                // It may be the first of several.
                first.replace((held == 0).then_some(name));
                return glib::Propagation::Stop;
            }
            first.take();
            if goes_about(&name, held) && what == For::Shortcut {
                return glib::Propagation::Proceed;
            }
            told(held, name, code, false);
            glib::Propagation::Stop
        });
        let (told, first) = (heard.clone(), alone.clone());
        keys.connect_key_released(move |_, _, _, _| {
            if let Some(name) = first.take() {
                told(0, name, 0, true);
            }
        });
        let buttons = gtk::GestureClick::new();
        buttons.set_button(0);
        let (told, first) = (heard.clone(), alone.clone());
        buttons.connect_pressed(move |gesture, _, _, _| {
            first.take();
            let held = bits(gesture.current_event_state());
            let button = kernels_button(gesture.current_button());
            if what == For::Shortcut && held == 0 && button < 274 {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            told(held, format!("mouse:{button}"), 0, false);
        });
        let wheel = gtk::EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        // A touchpad tells many small steps.
        let turned = Cell::new(false);
        let first = alone;
        wheel.connect_scroll(move |wheel, _, by| {
            let held = bits(wheel.current_event_state());
            if what == For::Talking || held == 0 || by == 0.0 {
                return glib::Propagation::Proceed;
            }
            first.take();
            if !turned.replace(true) {
                let way = if by < 0.0 { "mouse_up" } else { "mouse_down" };
                heard(held, way.into(), 0, false);
            }
            glib::Propagation::Stop
        });
        let controllers = vec![keys.upcast(), buttons.upcast(), wheel.upcast()];
        for controller in &controllers {
            let controller: &gtk::EventController = controller;
            controller.set_propagation_phase(PropagationPhase::Capture);
            window.add_controller(controller.clone());
        }
        // Else Hyprland does what a combination is for before the window hears of it.
        if let Some(surface) = window.surface().and_downcast::<gdk::Toplevel>() {
            surface.inhibit_system_shortcuts(None::<&gdk::ButtonEvent>);
        }
        Press {
            window: window.clone(),
            controllers,
        }
    }
}

impl Drop for Press {
    fn drop(&mut self) {
        // GTK goes through them as it tells one of them of the key or the click that ends this: taken away in
        // the middle of that, it crashes.
        for controller in &self.controllers {
            controller.set_propagation_phase(PropagationPhase::None);
        }
        let (window, controllers) = (self.window.clone(), std::mem::take(&mut self.controllers));
        glib::idle_add_local_once(move || {
            for controller in &controllers {
                window.remove_controller(controller);
            }
        });
        if let Some(surface) = self.window.surface().and_downcast::<gdk::Toplevel>() {
            surface.restore_system_shortcuts();
        }
        choosing(false);
    }
}

/// Whether the key moves about in the window, or closes it.
fn goes_about(name: &str, held: u32) -> bool {
    let shift = held & !1 == 0;
    match name {
        "Tab" | "ISO_Left_Tab" => shift,
        "Escape" | "Return" | "KP_Enter" | "space" => held == 0,
        _ => false,
    }
}

/// As xkb names it.
fn key_name(key: gdk::Key, code: u32) -> String {
    if code == CAPS_LOCK {
        return "Caps_Lock".into();
    }
    let name = key.name().map(String::from).unwrap_or_default();
    // GDK leaves this out of the names of those that aren't on every keyboard.
    let special = (0x1008_0000..0x1009_0000).contains(&glib::translate::IntoGlib::into_glib(key));
    match special && !name.starts_with("XF86") {
        true => format!("XF86{name}"),
        false => name,
    }
}

fn is_modifier(name: &str) -> bool {
    let sides = ["Shift", "Control", "Alt", "Super", "Meta", "Hyper"];
    let sided = name
        .strip_suffix("_L")
        .or_else(|| name.strip_suffix("_R"))
        .is_some_and(|name| sides.contains(&name));
    sided || name == "ISO_Level3_Shift"
}

/// Hyprland's bits for those that are held.
fn bits(held: gdk::ModifierType) -> u32 {
    let held = MODIFIERS.iter().filter(|(mask, ..)| held.contains(*mask));
    held.map(|(.., bit)| bit).sum()
}

/// The kernel's number of GTK's `button`: GTK counts them as X does, which has four for the wheel.
fn kernels_button(button: u32) -> u32 {
    match button {
        1 => 272,
        2 => 274,
        3 => 273,
        more => more + 267,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(held: u32, name: &str, code: u32, alone: bool) -> Pressed {
        Pressed {
            held,
            name: name.into(),
            code,
            alone,
        }
    }

    #[test]
    fn what_is_pressed_is_written_as_hyprland_does() {
        let held = gdk::ModifierType::SUPER_MASK | gdk::ModifierType::SHIFT_MASK;
        assert_eq!(bits(held), 65);
        assert_eq!(key_name(gdk::Key::t, 28), "t");
        assert_eq!(key_name(gdk::Key::F13, 191), "F13");
        // Also where it does nothing, or is another Ctrl.
        assert_eq!(key_name(gdk::Key::VoidSymbol, CAPS_LOCK), "Caps_Lock");
        assert_eq!(key_name(gdk::Key::Control_L, CAPS_LOCK), "Caps_Lock");
        // A French keyboard has & there.
        let first = pressed(65, "ampersand", 10, false);
        assert_eq!(first.keys(), Keys::parse("SUPER + SHIFT + 1"));
        assert_eq!(first.talk_key(), "SUPER + SHIFT + ampersand");
        assert_eq!(key_name(gdk::Key::Search, 225), "XF86Search");
        assert!(is_modifier("Alt_R") && is_modifier("ISO_Level3_Shift") && !is_modifier("F5"));
        assert_eq!(
            [1, 2, 3, 8, 9].map(kernels_button),
            [272, 274, 273, 275, 276]
        );
    }

    #[test]
    fn only_super_can_be_pressed_alone() {
        let super_key = pressed(0, "Super_R", 0, true);
        assert_eq!(super_key.keys(), Some(Keys::tap()));
        // To talk with, it is one of the right ones.
        assert_eq!(super_key.talk_key(), "Super_R");
        for other in ["Shift_L", "Control_R", "Alt_L", "ISO_Level3_Shift"] {
            let keys = pressed(0, other, 0, true).keys().unwrap();
            assert!(keys.refused().is_some(), "{other}");
        }
    }

    #[test]
    fn what_goes_about_in_the_window_still_does() {
        for name in ["Tab", "Escape", "Return", "space"] {
            assert!(goes_about(name, 0) && !goes_about(name, 64), "{name}");
            // As nothing of it can be a shortcut, nothing is missed.
            assert!(Keys::of(0, name).unwrap().refused().is_some());
        }
        assert!(goes_about("ISO_Left_Tab", 1) && !goes_about("F1", 0));
    }
}
