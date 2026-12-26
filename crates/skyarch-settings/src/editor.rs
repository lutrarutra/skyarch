//! A text that the person changes on a page, in the page's place while they do: plain, with Save and Cancel, and the way
//! back to the original where there is one.

use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Label, Orientation, glib};
use skyarch_ui::{self as ui, Tone, Variant};

use crate::pieces::away;

/// Saves it, in a thread; the error says why not.
pub type Save = Arc<dyn Fn(String) -> Result<(), String> + Send + Sync>;

/// What is changed.
#[derive(Debug, Clone, Default)]
pub struct Text {
    pub title: String,
    /// What it is, and from when on a change counts.
    pub about: String,
    pub text: String,
    /// The original, if `text` is the person's version of one.
    pub original: Option<String>,
    /// What is new in the original since they made theirs, and what is gone from it, line by line.
    pub new: Vec<String>,
    pub gone: Vec<String>,
}

/// About how many tokens `text` is: a little over four letters each, in English.
fn tokens(text: &str) -> usize {
    let letters = text.chars().count();
    (letters * 10 / 44).next_multiple_of(10)
}

fn size(text: &str) -> String {
    match text.trim() {
        "" => "Empty".into(),
        text => format!("About {} tokens", tokens(text)),
    }
}

/// The editor of `of`. `done` is called once it is saved or given up.
pub fn editor(of: &Text, save: Save, done: impl Fn() + 'static) -> gtk::Box {
    let root = gtk::Box::new(Orientation::Vertical, 12);
    root.add_css_class("ui-field");
    let heading = Label::new(Some(&of.title));
    heading.add_css_class("heading");
    heading.set_xalign(0.0);
    heading.set_wrap(true);
    root.append(&heading);
    root.append(&ui::muted(&of.about));
    if !(of.new.is_empty() && of.gone.is_empty()) {
        root.append(&ui::notice(
            "The original has changed since you made your version. Take over what you like:",
            Tone::Warning,
        ));
        let lines = gtk::Box::new(Orientation::Vertical, 4);
        for (what, all) in [("New in it", &of.new), ("Gone from it", &of.gone)] {
            for line in all {
                let line = ui::detail(&format!("{what}: {line}"));
                line.set_selectable(true);
                lines.append(&line);
            }
        }
        root.append(&lines);
    }

    let view = gtk::TextView::new();
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    // Tab goes on to the buttons.
    view.set_accepts_tab(false);
    view.set_top_margin(10);
    view.set_bottom_margin(10);
    view.set_left_margin(12);
    view.set_right_margin(12);
    let buffer = view.buffer();
    buffer.set_text(&of.text);
    buffer.place_cursor(&buffer.start_iter());
    view.update_property(&[gtk::accessible::Property::Label(&of.title)]);
    let scroller = gtk::ScrolledWindow::new();
    scroller.add_css_class("ui-text");
    scroller.set_overflow(gtk::Overflow::Hidden);
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroller.set_min_content_height(400);
    scroller.set_vexpand(true);
    scroller.set_child(Some(&view));
    root.append(&scroller);
    view.connect_map(|view| {
        view.grab_focus();
    });

    let long = ui::muted(&size(&of.text));
    root.append(&long);
    let wrong: Label = glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Alert)
        .property("wrap", true)
        .property("xalign", 0.0f32)
        .property("visible", false)
        .build();
    wrong.add_css_class("ui-error");
    root.append(&wrong);

    let buttons = gtk::Box::new(Orientation::Horizontal, 8);
    let saves = ui::button("Save", Variant::Solid);
    saves.set_sensitive(false);
    let cancel = ui::button("Cancel", Variant::Outline);
    buttons.append(&saves);
    buttons.append(&cancel);
    if let Some(original) = of.original.clone() {
        let back = ui::button("Back to the original", Variant::Ghost);
        back.set_tooltip_text(Some("Puts its text here. Nothing changes until you save."));
        let into = buffer.clone();
        back.connect_clicked(move |_| into.set_text(&original));
        buttons.append(&back);
    }
    root.append(&buttons);

    let written = |buffer: &gtk::TextBuffer| {
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, false).to_string()
    };
    {
        let (saves, wrong, before) = (saves.clone(), wrong.clone(), of.text.clone());
        buffer.connect_changed(move |buffer| {
            let text = written(buffer);
            long.set_text(&size(&text));
            saves.set_sensitive(text != before);
            wrong.set_visible(false);
        });
    }
    let done = Rc::new(done);
    {
        let done = done.clone();
        cancel.connect_clicked(move |_| done());
    }
    saves.connect_clicked(move |saves| {
        let (save, text) = (save.clone(), written(&buffer));
        let (done, saves, wrong) = (done.clone(), saves.clone(), wrong.clone());
        saves.set_sensitive(false);
        glib::spawn_future_local(async move {
            let saved = away(move || save(text)).await;
            match saved.unwrap_or_else(|| Err("It wasn't saved.".into())) {
                Ok(()) => done(),
                Err(why) => {
                    wrong.set_text(&why);
                    wrong.set_visible(true);
                    saves.set_sensitive(true);
                }
            }
        });
    });
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_says_about_how_long_it_is() {
        assert_eq!(size(" \n"), "Empty");
        assert_eq!(size("a word"), "About 10 tokens");
        assert_eq!(size(&"word ".repeat(880)), "About 1000 tokens");
    }
}
