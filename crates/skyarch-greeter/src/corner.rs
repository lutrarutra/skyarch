//! The corner of the screen before somebody has logged in: the keyboard's layout, accessibility and power. And how
//! the screen looks, which the choices there change.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, glib};

use crate::keyboard::{self, Keys};
use crate::people::Look;
use crate::power::Power;

/// What is chosen under Accessibility.
const LARGE: f64 = 1.5;
const READER: &str = "orca";

/// The choices under Accessibility. They are kept for the next time: whoever needs them can't look for them each time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Help {
    large: bool,
    contrast: bool,
    reader: bool,
}

impl Help {
    fn read(text: &str) -> Help {
        let has = |word: &str| text.lines().any(|line| line.trim() == word);
        Help {
            large: has("large"),
            contrast: has("contrast"),
            reader: has("reader"),
        }
    }

    fn write(self) -> String {
        let all = [
            (self.large, "large"),
            (self.contrast, "contrast"),
            (self.reader, "reader"),
        ];
        let on = all.iter().filter(|(on, _)| *on);
        on.map(|(_, word)| format!("{word}\n")).collect()
    }
}

/// What the window hears from it.
#[derive(Debug)]
pub enum Heard {
    /// A menu was closed, and the keyboard is to go back to where it was.
    Closed,
    /// The picture has to be drawn anew.
    Look,
    /// Another layout, or Caps Lock.
    Keys,
    /// The computer doesn't sleep, restart or shut down, and why.
    Failed(String),
}

type Hears = RefCell<Option<Box<dyn Fn(Heard)>>>;

pub struct Corner {
    root: gtk::Box,
    layout: gtk::MenuButton,
    layout_name: Label,
    power: gtk::MenuButton,
    theme: skyarch_ui::Theme,
    /// Where the choices are kept.
    file: Option<PathBuf>,
    windows: RefCell<Vec<glib::WeakRef<gtk::ApplicationWindow>>>,
    look: Cell<Look>,
    help: Cell<Help>,
    reader: RefCell<Option<Child>>,
    keys: RefCell<Keys>,
    hears: Hears,
}

impl Corner {
    /// `state` is the login screen's own folder.
    pub fn new(state: Option<&Path>, theme: skyarch_ui::Theme) -> Rc<Corner> {
        let root = gtk::Box::new(Orientation::Horizontal, 8);
        let chip = |icon: &str, spoken: &str| {
            let content = gtk::Box::new(Orientation::Horizontal, 8);
            content.append(&skyarch_ui::icon(icon));
            let button = gtk::MenuButton::new();
            button.set_child(Some(&content));
            button.set_direction(gtk::ArrowType::Up);
            button.add_css_class("chip");
            button.update_property(&[Property::Label(spoken)]);
            root.append(&button);
            (button, content)
        };
        let (layout, layout_content) = chip("lucide-keyboard-symbolic", "Keyboard layout");
        let layout_name = Label::new(None);
        layout_content.append(&layout_name);
        layout.set_visible(false);
        let (access, _) = chip("lucide-accessibility-symbolic", "Accessibility");
        let (power, _) = chip("lucide-power-symbolic", "Power and more");

        let file = state.map(|folder| folder.join("accessibility"));
        let help = file
            .as_ref()
            .and_then(|file| std::fs::read_to_string(file).ok());
        let corner = Rc::new(Corner {
            root,
            layout,
            layout_name,
            power,
            theme,
            file,
            windows: RefCell::default(),
            look: Cell::default(),
            help: Cell::new(Help::read(&help.unwrap_or_default())),
            reader: RefCell::default(),
            keys: RefCell::default(),
            hears: RefCell::default(),
        });
        corner.access_menu(&access);
        if let Some(display) = gdk::Display::default() {
            let weak = Rc::downgrade(&corner);
            keyboard::follow(&display, move |keys| {
                if let Some(corner) = weak.upgrade() {
                    corner.show_keys(keys);
                }
            });
        }
        corner
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Hears what happens in it from now on.
    pub fn connect(&self, hears: impl Fn(Heard) + 'static) {
        *self.hears.borrow_mut() = Some(Box::new(hears));
    }

    fn tell(&self, heard: Heard) {
        if let Some(hears) = &*self.hears.borrow() {
            hears(heard);
        }
    }

    pub fn has_caps(&self) -> bool {
        self.keys.borrow().caps
    }

    pub fn is_dark(&self) -> bool {
        self.look.get().dark
    }

    /// Has a window look as was chosen, from now on.
    pub fn dress(&self, window: &gtk::ApplicationWindow) {
        self.windows.borrow_mut().push(window.downgrade());
        self.show_look();
        if self.help.get().contrast {
            window.add_css_class("contrast");
        }
    }

    pub fn set_look(&self, look: Look) {
        self.look.set(look);
        self.show_look();
        self.tell(Heard::Look);
    }

    /// The first picture is there: now the screen reader, which can wait, if it was chosen.
    pub fn settled(&self) {
        self.read_out(self.help.get().reader);
    }

    fn show_keys(self: &Rc<Self>, keys: &Keys) {
        let old = self.keys.replace(keys.clone());
        self.tell(Heard::Keys);
        self.layout.set_visible(!keys.layouts.is_empty());
        let name = keys.layouts.get(keys.active).map_or("", String::as_str);
        self.layout_name.set_text(name);
        self.layout
            .update_property(&[Property::Label(&format!("Keyboard layout: {name}"))]);
        if old.layouts != keys.layouts || self.layout.popover().is_none() {
            let menu = Menu::new();
            for (index, name) in keys.layouts.iter().enumerate() {
                menu.item(None, name, move || keyboard::switch(index));
            }
            self.attach(&self.layout, &menu);
        }
    }

    fn show_look(&self) {
        let look = self.look.get();
        self.theme.scheme(if look.dark { "dark" } else { "light" });
        let help = self.help.get();
        let larger = if help.large {
            look.text.max(LARGE)
        } else {
            look.text
        };
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_xft_dpi((96.0 * 1024.0 * larger) as i32);
        }
        for window in self
            .windows
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
        {
            if help.contrast {
                window.add_css_class("contrast");
            } else {
                window.remove_css_class("contrast");
            }
        }
    }

    fn attach(self: &Rc<Self>, button: &gtk::MenuButton, menu: &Menu) {
        button.set_popover(Some(&menu.popover));
        let weak = Rc::downgrade(self);
        menu.popover.connect_closed(move |_| {
            // After GTK, which gives it back to the menu's button.
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(corner) = weak.upgrade() {
                    corner.tell(Heard::Closed);
                }
            });
        });
    }

    fn access_menu(self: &Rc<Self>, button: &gtk::MenuButton) {
        let menu = Menu::new();
        let has_reader = glib::find_program_in_path(READER).is_some();
        type Field = fn(&mut Help) -> &mut bool;
        let choices: [(&str, bool, Field); 3] = [
            ("Large text", true, |help| &mut help.large),
            ("High contrast", true, |help| &mut help.contrast),
            ("Screen reader", has_reader, |help| &mut help.reader),
        ];
        for (words, there, of) in choices {
            if !there {
                continue;
            }
            let check = gtk::Image::from_icon_name("lucide-check-symbolic");
            let on = *of(&mut self.help.get());
            check.set_opacity(f64::from(u8::from(on)));
            let weak = Rc::downgrade(self);
            let mark = check.clone();
            menu.item(Some(check), words, move || {
                let Some(corner) = weak.upgrade() else { return };
                let mut help = corner.help.get();
                let on = of(&mut help);
                *on = !*on;
                mark.set_opacity(f64::from(u8::from(*on)));
                corner.set_help(help);
            });
        }
        self.attach(button, &menu);
    }

    fn set_help(&self, help: Help) {
        let before = self.help.replace(help);
        if let Some(file) = &self.file
            && let Err(e) = std::fs::write(file, help.write())
        {
            eprintln!("skyarch-greeter: the choice isn't kept: {e}");
        }
        self.show_look();
        self.tell(Heard::Look);
        if before.reader != help.reader {
            self.read_out(help.reader);
        }
    }

    /// Starts or ends the screen reader.
    fn read_out(&self, on: bool) {
        if let Some(mut child) = self.reader.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if on {
            // Its output isn't ours: skyarch-login listens to that.
            let quiet = Command::new(READER)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn();
            *self.reader.borrow_mut() = quiet.ok();
        }
    }

    /// The menu of the power button, with what the computer can do. What else is in it is the window's.
    pub fn set_power_menu(self: &Rc<Self>, more: impl FnOnce(&Menu)) {
        let menu = Menu::new();
        for power in Power::ALL {
            let weak = Rc::downgrade(self);
            let icon = gtk::Image::from_icon_name(power.icon());
            let item = menu.item(Some(icon), power.words(), move || {
                let weak = weak.clone();
                glib::spawn_future_local(async move {
                    if let (Err(e), Some(corner)) = (power.go().await, weak.upgrade()) {
                        let words = format!("{}: {}", power.words(), e.message());
                        corner.tell(Heard::Failed(words));
                    }
                });
            });
            item.set_visible(false);
            glib::spawn_future_local(async move { item.set_visible(power.can().await) });
        }
        menu.line();
        more(&menu);
        self.attach(&self.power, &menu);
    }
}

/// A menu of the corner.
pub struct Menu {
    popover: gtk::Popover,
    items: gtk::Box,
}

impl Menu {
    fn new() -> Menu {
        let items = gtk::Box::new(Orientation::Vertical, 0);
        let popover = gtk::Popover::builder()
            .child(&items)
            .has_arrow(false)
            .build();
        popover.set_offset(0, -6);
        // It stands at the screen's edge.
        popover.set_halign(Align::End);
        // The arrows go through it, as in every menu.
        let keys = gtk::EventControllerKey::new();
        let list = items.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            let way = match key {
                gdk::Key::Down => gtk::DirectionType::TabForward,
                gdk::Key::Up => gtk::DirectionType::TabBackward,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(list) = list.upgrade() {
                list.child_focus(way);
            }
            glib::Propagation::Stop
        });
        popover.add_controller(keys);
        Menu { popover, items }
    }

    pub fn item(
        &self,
        icon: Option<gtk::Image>,
        words: &str,
        act: impl Fn() + 'static,
    ) -> gtk::Button {
        let content = gtk::Box::new(Orientation::Horizontal, 8);
        if let Some(icon) = icon {
            icon.set_pixel_size(16);
            content.append(&icon);
        }
        content.append(&Label::new(Some(words)));
        let button = gtk::Button::builder().child(&content).build();
        button.add_css_class("item");
        button.update_property(&[Property::Label(words)]);
        let popover = self.popover.downgrade();
        button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            act();
        });
        self.items.append(&button);
        button
    }

    pub fn line(&self) {
        self.items
            .append(&gtk::Separator::new(Orientation::Horizontal));
    }

    pub fn about(&self, words: &str) {
        let label = Label::new(Some(words));
        label.add_css_class("about");
        label.set_xalign(0.0);
        self.items.append(&label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choices_are_kept() {
        for help in [
            Help::default(),
            Help {
                large: true,
                contrast: false,
                reader: true,
            },
            Help {
                large: false,
                contrast: true,
                reader: false,
            },
        ] {
            assert_eq!(Help::read(&help.write()), help);
        }
        assert_eq!(Help::read("nonsense\n\n"), Help::default());
    }
}
