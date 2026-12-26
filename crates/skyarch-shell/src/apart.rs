//! Super with an app in the card's suggestions and in the Apps menu: it opens on the next free workspace, and
//! the person goes there. A quiet hint says so; while Super is held it is green and names the workspace.
//!
//! Whether Super is held is what the display says, not what keys came: the card opens with Super+Space, so
//! that press went to Hyprland, and a release can go elsewhere. Hyprland tells the state anew whenever a
//! surface gets the keyboard.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, glib};
use skyarch_hypr::{Instance, next_free};
use skyarch_system::super_key;

/// For so long after it opened, Super from the shortcut that opened it says nothing: the hint would light up
/// at each Super+Space for as long as the key takes to come up.
const SHORTCUT: Duration = Duration::from_millis(400);

/// What the hint says at rest.
const REST: &str = "Open in a new workspace";
/// What screen readers say of an app it is for.
pub fn spoken() -> String {
    format!("{} Enter opens it in a new workspace", super_key::word())
}

/// The keys, for a line that names them.
pub fn keys() -> String {
    format!("{} Enter", super_key::cap())
}

/// Whether Super is held now.
pub fn is_held() -> bool {
    let keyboard = gdk::Display::default()
        .and_then(|display| display.default_seat())
        .and_then(|seat| seat.keyboard());
    keyboard.is_some_and(|keys| {
        keys.modifier_state()
            .contains(gdk::ModifierType::SUPER_MASK)
    })
}

/// Whether `key`, pressed with `state` held, opens an app apart: Super+Enter and no other modifier.
pub fn is_apart(key: gdk::Key, state: gdk::ModifierType) -> bool {
    let others = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SHIFT_MASK;
    matches!(
        key,
        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
    ) && state.contains(gdk::ModifierType::SUPER_MASK)
        && !state.intersects(others)
}

/// The workspace for it now.
pub fn next() -> Option<i64> {
    next_beside(&[])
}

/// The workspace for it now, if those in `taken` aren't free either.
pub fn next_beside(taken: &[i64]) -> Option<i64> {
    let hyprland = Instance::find().ok()?;
    let (monitors, windows) = (hyprland.monitors().ok()?, hyprland.windows().ok()?);
    Some(next_free(&monitors, &windows, taken))
}

/// Super, for the surface that it is held on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Super {
    #[default]
    Up,
    /// Since before the surface opened: from the shortcut that did.
    Kept,
    /// Pressed since.
    Pressed,
}

/// Super as a surface has it, from its opening on.
#[derive(Debug, Default)]
struct Held {
    opened: Cell<Option<Instant>>,
    /// Super was up since it opened: from there on each press is for it.
    up: Cell<bool>,
    now: Cell<Super>,
}

impl Held {
    fn opens(&self, now: Instant) {
        self.opened.set(Some(now));
        self.up.set(false);
    }

    /// Super is `held` or not: what that means, if it is new.
    fn is(&self, held: bool, now: Instant) -> Option<Super> {
        if !held {
            self.up.set(true);
        }
        let opened = self.opened.get();
        let long = opened.is_some_and(|at| now.duration_since(at) >= SHORTCUT);
        let means = match held && opened.is_some() {
            true if self.up.get() => Super::Pressed,
            true if long => Super::Kept,
            _ => Super::Up,
        };
        (self.now.replace(means) != means).then_some(means)
    }
}

/// Calls `told` when Super starts to count and when it no longer does, while `window` is there.
pub fn follow(window: &impl IsA<gtk::Widget>, told: impl Fn(Super) + 'static) {
    let held = Rc::new(Held::default());
    let told = Rc::new(told);
    let window: &gtk::Widget = window.as_ref();
    let look = {
        let (held, told, window) = (held.clone(), told.clone(), window.downgrade());
        Rc::new(move || {
            let there = window.upgrade().is_some_and(|w| w.is_mapped());
            if let Some(now) = held.is(there && is_held(), Instant::now()) {
                told(now);
            }
        })
    };
    let (opens, looks) = (held.clone(), look.clone());
    window.connect_map(move |_| {
        opens.opens(Instant::now());
        let look = looks.clone();
        glib::timeout_add_local_once(SHORTCUT, move || look());
    });
    let (closes, dark) = (held.clone(), told.clone());
    window.connect_unmap(move |_| {
        closes.opened.set(None);
        if let Some(now) = closes.is(false, Instant::now()) {
            dark(now);
        }
    });
    // The keyboard went elsewhere: what happens to the key isn't told here any more.
    let focus = gtk::EventControllerFocus::new();
    let (leaves, dark) = (held, told);
    focus.connect_leave(move |_| {
        if let Some(now) = leaves.is(false, Instant::now()) {
            dark(now);
        }
    });
    window.add_controller(focus);
    let keyboard = gdk::Display::default()
        .and_then(|display| display.default_seat())
        .and_then(|seat| seat.keyboard());
    let Some(keyboard) = keyboard else { return };
    let heard = keyboard.connect_modifier_state_notify(move |_| look());
    let heard = RefCell::new(Some(heard));
    window.connect_destroy(move |_| {
        if let Some(heard) = heard.take() {
            keyboard.disconnect(heard);
        }
    });
}

/// The hint: the key, and what it does.
#[derive(Debug, Clone)]
pub struct Hint {
    root: gtk::Box,
    words: gtk::Stack,
    goes: Label,
}

impl Hint {
    pub fn new() -> Hint {
        let root = gtk::Box::new(Orientation::Horizontal, 6);
        root.add_css_class("apart");
        root.set_valign(Align::Center);
        let key = Label::new(Some(super_key::cap()));
        key.add_css_class("key");
        key.set_valign(Align::Center);
        root.append(&key);
        let label = |text: &str| {
            let label = Label::new(Some(text));
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label
        };
        let (rest, goes) = (label(REST), label(""));
        // As wide for both, so that nothing beside it moves.
        let words = gtk::Stack::new();
        words.set_hhomogeneous(true);
        words.add_named(&rest, Some("rest"));
        words.add_named(&goes, Some("goes"));
        root.append(&words);
        Hint { root, words, goes }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Lit, with the workspace that the app would open on, or at rest.
    pub fn light(&self, workspace: Option<i64>) {
        match workspace {
            Some(number) => {
                self.goes.set_label(&goes(number));
                self.words.set_visible_child_name("goes");
                self.root.add_css_class("lit");
            }
            None => {
                self.words.set_visible_child_name("rest");
                self.root.remove_css_class("lit");
            }
        }
    }
}

/// What the lit hint says, and a screen reader.
pub fn goes(workspace: i64) -> String {
    format!("Opens on workspace {workspace}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn super_from_the_shortcut_that_opened_it_doesnt_flicker() {
        let (held, start) = (Held::default(), Instant::now());
        let after = |ms| start + Duration::from_millis(ms);
        held.opens(start);
        // Super+Space, let go at once: nothing lights up. Pressed again it does.
        assert_eq!(held.is(true, after(5)), None);
        assert_eq!(held.is(false, after(120)), None);
        assert_eq!(held.is(true, after(200)), Some(Super::Pressed));
        assert_eq!(held.is(true, after(210)), None);
        assert_eq!(held.is(false, after(300)), Some(Super::Up));
        // Opened anew, and held on: then it is meant, but for no more than what the person chose.
        held.opens(start);
        assert_eq!(held.is(true, after(5)), None);
        assert_eq!(held.is(true, after(400)), Some(Super::Kept));
        // It closed: no key counts.
        held.opened.set(None);
        assert_eq!(held.is(false, after(500)), Some(Super::Up));
        assert_eq!(held.is(true, after(900)), None);
    }

    #[test]
    fn super_and_enter_and_nothing_else() {
        use gdk::{Key, ModifierType as M};
        assert!(is_apart(Key::Return, M::SUPER_MASK));
        assert!(is_apart(Key::KP_Enter, M::SUPER_MASK | M::LOCK_MASK));
        assert!(!is_apart(Key::Return, M::empty()));
        assert!(!is_apart(Key::Return, M::SUPER_MASK | M::CONTROL_MASK));
        assert!(!is_apart(Key::space, M::SUPER_MASK));
    }
}
