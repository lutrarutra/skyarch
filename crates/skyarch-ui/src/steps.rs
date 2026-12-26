//! Where the person is in something with several pages, one after the other: a line in as many
//! pieces, and under it the page's name and number.

use std::cell::RefCell;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{AccessibleRole, Label, Orientation};

/// The line of steps, for the top of a window.
#[derive(Debug)]
pub struct Steps {
    root: gtk::Box,
    line: gtk::Box,
    words: Label,
    /// The names it was made of, to make the pieces again only when they change.
    names: RefCell<Vec<String>>,
}

impl Steps {
    pub fn new() -> Steps {
        // The pieces say nothing that the words don't.
        let line = gtk::Box::builder()
            .orientation(Orientation::Horizontal)
            .spacing(4)
            .homogeneous(true)
            .accessible_role(AccessibleRole::Presentation)
            .css_classes(["line"])
            .build();
        let words = Label::new(None);
        words.add_css_class("ui-detail");
        words.set_xalign(0.0);
        words.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let root = gtk::Box::builder()
            .orientation(Orientation::Vertical)
            .spacing(8)
            .accessible_role(AccessibleRole::Status)
            .css_classes(["ui-steps"])
            .build();
        root.append(&line);
        root.append(&words);
        Steps {
            root,
            line,
            words,
            names: RefCell::default(),
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows `steps`, each a name and whether it is done, and that the person is at the one with
    /// the index `at`.
    pub fn show(&self, steps: &[(&str, bool)], at: usize) {
        let names: Vec<String> = steps.iter().map(|(name, _)| (*name).to_owned()).collect();
        if *self.names.borrow() != names {
            crate::clear(&self.line);
            for name in &names {
                let piece = gtk::Box::builder()
                    .hexpand(true)
                    .accessible_role(AccessibleRole::Presentation)
                    .build();
                piece.set_tooltip_text(Some(name));
                self.line.append(&piece);
            }
            *self.names.borrow_mut() = names;
        }
        let mut piece = self.line.first_child();
        for (index, (_, done)) in steps.iter().enumerate() {
            let Some(shown) = piece else { break };
            for (class, on) in [("now", index == at), ("done", *done && index != at)] {
                if on {
                    shown.add_css_class(class);
                } else {
                    shown.remove_css_class(class);
                }
            }
            piece = shown.next_sibling();
        }
        let words = words(steps, at);
        self.words.set_text(&words);
        self.root.update_property(&[Property::Label(&words)]);
        // One step is none.
        self.root.set_visible(steps.len() > 1);
    }
}

impl Default for Steps {
    fn default() -> Steps {
        Steps::new()
    }
}

/// `Disk · 4 of 9`.
fn words(steps: &[(&str, bool)], at: usize) -> String {
    steps.get(at).map_or_else(String::new, |(name, _)| {
        format!("{name} · {} of {}", at + 1, steps.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_say_where() {
        let steps = [("Language", true), ("Disk", false)];
        assert_eq!(words(&steps, 1), "Disk · 2 of 2");
        assert_eq!(words(&steps, 5), "");
    }
}
