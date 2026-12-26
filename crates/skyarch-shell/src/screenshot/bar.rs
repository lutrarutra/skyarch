//! The bar to choose with: the whole screen, a window or an area, a timer, and the button that takes it.

use std::cell::Cell;
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{Align, Label, Orientation};
use skyarch_ui::{Variant, button_with_icon, icon, icon_button, separator, speak};

/// What is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Screen,
    Window,
    Area,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Screen, Kind::Window, Kind::Area];

    /// As the setting has it.
    pub fn id(self) -> &'static str {
        match self {
            Kind::Screen => "screen",
            Kind::Window => "window",
            Kind::Area => "area",
        }
    }

    pub fn parse(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.id() == id)
    }

    fn words(self) -> (&'static str, &'static str) {
        match self {
            Kind::Screen => ("Whole screen", "lucide-monitor-symbolic"),
            Kind::Window => ("Window", "lucide-app-window-symbolic"),
            Kind::Area => ("Area", "lucide-square-dashed-symbolic"),
        }
    }

    /// What to do now, `at_once` where letting go of the button takes it.
    pub fn hint(self, at_once: bool) -> &'static str {
        match (self, at_once) {
            (Kind::Screen, _) => "Click the screen, or press Enter · Esc to leave",
            (Kind::Window, _) => "Click a window · Space for an area · Esc to leave",
            (Kind::Area, true) => "Drag over an area · Space for windows · Esc to leave",
            (Kind::Area, false) => "Drag to draw, move or resize · Enter to take it · Esc to leave",
        }
    }
}

/// How long it waits before it takes it, in seconds.
pub const TIMERS: [u32; 3] = [0, 5, 10];

/// What was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Leave,
    Kind(Kind),
    Timer(u32),
    Take,
}

#[derive(Debug)]
pub struct Bar {
    root: gtk::Box,
    kinds: Vec<(Kind, gtk::ToggleButton)>,
    timers: Vec<(u32, gtk::ToggleButton)>,
    hint: Label,
    /// Its buttons are set, not pressed.
    setting: Rc<Cell<bool>>,
}

impl Bar {
    pub fn new(pressed: impl Fn(Press) + 'static) -> Bar {
        let pressed = Rc::new(pressed);
        let setting: Rc<Cell<bool>> = Rc::default();
        let root: gtk::Box = gtk::Box::builder()
            .orientation(Orientation::Vertical)
            .spacing(8)
            .accessible_role(gtk::AccessibleRole::Toolbar)
            .halign(Align::Center)
            .valign(Align::End)
            .css_classes(["screenshot-bar"])
            .build();
        root.update_property(&[Property::Label("Screenshot")]);
        root.set_cursor_from_name(Some("default"));
        let row = gtk::Box::new(Orientation::Horizontal, 10);
        root.append(&row);

        let does = |press: Press| {
            let pressed = pressed.clone();
            move || pressed(press)
        };
        let leave = icon_button("lucide-x-symbolic", "Leave without a screenshot");
        let act = does(Press::Leave);
        leave.connect_clicked(move |_| act());
        row.append(&leave);
        row.append(&separator(Orientation::Vertical));

        let choice = |spoken: &str| {
            let choice = gtk::Box::builder()
                .accessible_role(gtk::AccessibleRole::RadioGroup)
                .css_classes(["ui-tabs"])
                .valign(Align::Center)
                .build();
            choice.update_property(&[Property::Label(spoken)]);
            row.append(&choice);
            choice
        };
        let one_of = |group: &gtk::Box, first: Option<&gtk::ToggleButton>, press: Press| {
            let button: gtk::ToggleButton = gtk::glib::Object::builder()
                .property("accessible-role", gtk::AccessibleRole::Radio)
                .build();
            button.set_group(first);
            button.set_focus_on_click(false);
            let (act, setting) = (does(press), setting.clone());
            button.connect_toggled(move |button| {
                if button.is_active() && !setting.get() {
                    act();
                }
            });
            group.append(&button);
            button
        };
        let group = choice("What to take");
        let mut kinds: Vec<(Kind, gtk::ToggleButton)> = Vec::new();
        for (number, kind) in Kind::ALL.into_iter().enumerate() {
            let first = kinds.first().map(|(_, button)| button.clone());
            let button = one_of(&group, first.as_ref(), Press::Kind(kind));
            let (words, picture) = kind.words();
            let inside = gtk::Box::new(Orientation::Horizontal, 7);
            inside.append(&icon(picture));
            inside.append(&Label::new(Some(words)));
            button.set_child(Some(&inside));
            button.set_tooltip_text(Some(&format!("{words} · {}", number + 1)));
            speak(&button, words);
            kinds.push((kind, button));
        }
        row.append(&separator(Orientation::Vertical));
        let clock = icon("lucide-clock-symbolic");
        clock.add_css_class("clock");
        row.append(&clock);
        let group = choice("Timer");
        let mut timers: Vec<(u32, gtk::ToggleButton)> = Vec::new();
        for seconds in TIMERS {
            let first = timers.first().map(|(_, button)| button.clone());
            let button = one_of(&group, first.as_ref(), Press::Timer(seconds));
            let (words, spoken) = match seconds {
                0 => ("Now".to_owned(), "No timer".to_owned()),
                seconds => (format!("{seconds} s"), format!("{seconds} seconds")),
            };
            button.set_label(&words);
            button.set_tooltip_text(Some(&format!("{spoken} · T for the next")));
            speak(&button, &spoken);
            timers.push((seconds, button));
        }
        row.append(&separator(Orientation::Vertical));
        let take = button_with_icon("lucide-camera-symbolic", "Take", Variant::Solid);
        speak(&take, "Take the screenshot");
        take.set_focus_on_click(false);
        take.set_valign(Align::Center);
        let act = does(Press::Take);
        take.connect_clicked(move |_| act());
        row.append(&take);

        let hint = Label::new(None);
        hint.add_css_class("hint");
        hint.set_wrap(true);
        hint.set_justify(gtk::Justification::Center);
        root.append(&hint);
        Bar {
            root,
            kinds,
            timers,
            hint,
            setting,
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub fn show(&self, kind: Kind, timer: u32, at_once: bool) {
        self.setting.set(true);
        for (its, button) in &self.kinds {
            button.set_active(*its == kind);
        }
        for (its, button) in &self.timers {
            button.set_active(*its == timer);
        }
        self.setting.set(false);
        self.hint.remove_css_class("refused");
        self.hint.set_text(kind.hint(at_once));
    }

    /// Says why nothing was taken, until something else is shown.
    pub fn refuse(&self, why: &str) {
        self.hint.add_css_class("refused");
        self.hint.set_text(why);
    }

    /// It is out of the way while an area is drawn.
    pub fn stand_aside(&self, aside: bool) {
        self.root.set_opacity(if aside { 0.0 } else { 1.0 });
        self.root.set_can_target(!aside);
    }

    /// Whether one of its buttons has the keyboard.
    pub fn has_focus(&self) -> bool {
        let focus = self.root.root().and_then(|window| window.focus());
        focus.is_some_and(|focus| focus.is_ancestor(&self.root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_is_kept_by_its_name() {
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.id()), Some(kind));
        }
        assert_eq!(Kind::parse(""), None);
    }
}
