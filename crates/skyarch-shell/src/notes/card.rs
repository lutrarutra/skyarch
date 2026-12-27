//! One notification, as a card in the corner or as a line of the list.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, gio, glib, pango};
use skyarch_notify::{Kept, Note, Urgency};
use skyarch_settings::app_icon::AppIcon;
use skyarch_ui::{self as ui, Size, Variant};

use super::Notes;

/// The size of what stands beside the words, and of the program's icon over its corner, in layout pixels.
const FACE: i32 = 36;
const BADGE: i32 = 16;
/// How many lines of its text show.
const LINES: [i32; 2] = [3, 8];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the corner. So many of the same program are behind it.
    Corner { behind: usize },
    /// In the list, under the name of its program.
    List,
}

/// Made of `kept`. `write` is told when its field for an answer opens (true) or closes.
pub fn card(
    notes: &Rc<Notes>,
    kept: &Kept,
    place: Place,
    write: impl Fn(bool) + 'static,
) -> gtk::Box {
    let note = &kept.note;
    let (app, icon) = notes.who(&note.from);
    let role = match place {
        Place::Corner { .. } => gtk::AccessibleRole::Alert,
        Place::List => gtk::AccessibleRole::Group,
    };
    let card: gtk::Box = glib::Object::builder()
        .property("orientation", Orientation::Vertical)
        .property("spacing", 10)
        .property("accessible-role", role)
        .build();
    card.add_css_class("notice");
    if note.urgency == Urgency::Critical {
        card.add_css_class("urgent");
    }
    let title = match note.title.is_empty() {
        true => &app,
        false => &note.title,
    };
    card.update_property(&[Property::Label(&format!("{app}: {title}"))]);

    let top = gtk::Box::new(Orientation::Horizontal, 12);
    if let Some(face) = face(note, &icon, place) {
        top.append(&face);
    }
    let words = gtk::Box::new(Orientation::Vertical, 2);
    words.set_hexpand(true);
    let close = ui::icon_button("lucide-x-symbolic", &format!("Remove: {title}"));
    close.add_css_class("notice-close");
    close.set_valign(Align::Start);
    close.set_focus_on_click(false);
    let (id, of) = (note.id, Rc::downgrade(notes));
    close.connect_clicked(move |_| {
        if let Some(notes) = of.upgrade() {
            match place {
                Place::Corner { .. } => notes.close(id),
                Place::List => notes.dismiss(&[id]),
            }
        }
    });
    let heading = line(title, "notice-title");
    heading.set_hexpand(true);
    let time = line(&ago(kept.came.elapsed()), "notice-time");
    time.set_ellipsize(pango::EllipsizeMode::None);
    let head = gtk::Box::new(Orientation::Horizontal, 6);
    match place {
        Place::Corner { behind } => {
            let who = line(&app, "notice-app");
            head.append(&who);
            head.append(&line("·", "notice-time"));
            head.append(&time);
            if behind > 0 {
                let more = line(&format!("+{behind}"), "notice-more");
                more.set_tooltip_text(Some(&match behind {
                    1 => "1 more, behind the bell".to_owned(),
                    behind => format!("{behind} more, behind the bell"),
                }));
                head.append(&more);
            }
            words.append(&head);
            words.append(&heading);
        }
        Place::List => {
            head.append(&heading);
            head.append(&time);
            words.append(&head);
        }
    }
    if !note.body.is_empty() {
        words.append(&text(note, place));
    }
    if let Some(value) = note.value {
        let bar = ui::progress(title);
        bar.set_fraction(f64::from(value) / 100.0);
        bar.set_margin_top(6);
        words.append(&bar);
    }
    top.append(&words);
    top.append(&close);
    card.append(&top);
    if !note.buttons.is_empty() || note.reply.is_some() {
        card.append(&answers(notes, note, title, write));
    }

    // Its buttons and links take their presses themselves.
    let press = gtk::GestureClick::new();
    let of = Rc::downgrade(notes);
    press.connect_released(move |gesture, _, x, y| {
        let inside = gesture.widget().is_some_and(|card| card.contains(x, y));
        if let Some(notes) = of.upgrade().filter(|_| inside) {
            notes.open(id);
        }
    });
    card.add_controller(press);
    card.set_cursor_from_name(Some("pointer"));
    card
}

/// The picture that came with it, with the program's icon at its corner; or that alone, which the list has in its heading.
fn face(note: &Note, app: &AppIcon, place: Place) -> Option<gtk::Overlay> {
    let named = note.icon.as_deref().filter(|name| {
        gdk::Display::default()
            .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(name))
    });
    let image = ui::icon("");
    image.set_pixel_size(FACE);
    let pile = gtk::Overlay::new();
    pile.set_valign(Align::Start);
    pile.set_child(Some(&image));
    let Some(picture) = &note.picture else {
        if place == Place::List {
            return None;
        }
        match named {
            // A program that isn't installed as an app may still say what it looks like.
            Some(name) if *app == AppIcon::default() => image.set_icon_name(Some(name)),
            _ => app.show(&image),
        }
        return Some(pile);
    };
    let row = picture.width as usize * 4;
    let texture = gdk::MemoryTexture::new(
        picture.width as i32,
        picture.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from(&picture.rgba),
        row,
    );
    image.set_paintable(Some(&texture));
    image.add_css_class("notice-face");
    image.set_overflow(gtk::Overflow::Hidden);
    if place != Place::List {
        let badge = ui::icon("");
        badge.set_pixel_size(BADGE);
        badge.set_halign(Align::End);
        badge.set_valign(Align::End);
        badge.add_css_class("notice-badge");
        app.show(&badge);
        pile.add_overlay(&badge);
    }
    Some(pile)
}

fn text(note: &Note, place: Place) -> Label {
    let text = Label::new(None);
    text.set_markup(&note.body.markup);
    text.add_css_class("notice-text");
    text.set_wrap(true);
    text.set_wrap_mode(pango::WrapMode::WordChar);
    text.set_xalign(0.0);
    text.set_ellipsize(pango::EllipsizeMode::End);
    text.set_lines(LINES[usize::from(place == Place::List)]);
    // As wide as there is room, whatever it says.
    text.set_max_width_chars(1);
    text.set_hexpand(true);
    text.connect_activate_link(|_, address| {
        let context = gdk::Display::default().map(|display| display.app_launch_context());
        if let Err(e) = gio::AppInfo::launch_default_for_uri(address, context.as_ref()) {
            eprintln!("skyarch-shell: a link in a notification: {e}");
        }
        glib::Propagation::Stop
    });
    text
}

/// Its buttons, and the field for an answer in their place while one is written.
fn answers(
    notes: &Rc<Notes>,
    note: &Note,
    title: &str,
    write: impl Fn(bool) + 'static,
) -> gtk::Box {
    let all = gtk::Box::new(Orientation::Vertical, 0);
    let buttons = gtk::Box::new(Orientation::Horizontal, 6);
    buttons.add_css_class("notice-buttons");
    let id = note.id;
    let button = |label: &str| {
        let words = Label::new(Some(label));
        words.set_ellipsize(pango::EllipsizeMode::End);
        let button = gtk::Button::builder().child(&words).hexpand(true).build();
        ui::dress(&button, Variant::Outline, Size::Small);
        button.set_focus_on_click(false);
        ui::speak(&button, label);
        buttons.append(&button);
        button
    };
    if let Some(reply) = &note.reply {
        let open = button(&reply.label);
        let hint = match reply.hint.is_empty() {
            true => format!("Answer {title}"),
            false => reply.hint.clone(),
        };
        let field = ui::input(&hint);
        ui::speak(&field, &hint);
        field.set_hexpand(true);
        field.set_max_length(4000);
        let send = ui::icon_button("lucide-arrow-up-symbolic", "Send");
        ui::dress(&send, Variant::Solid, Size::Icon);
        let row = gtk::Box::new(Orientation::Horizontal, 6);
        row.add_css_class("notice-answer");
        row.append(&field);
        row.append(&send);
        row.set_visible(false);
        all.append(&row);

        let write = Rc::new(write);
        let writes = write.clone();
        let shows = {
            let (row, buttons, field) = (row.clone(), buttons.clone(), field.clone());
            Rc::new(move |writes: bool| {
                row.set_visible(writes);
                buttons.set_visible(!writes);
                write(writes);
                if writes {
                    field.grab_focus();
                    field.set_position(-1);
                }
            })
        };
        if let Some(draft) = notes.draft(id) {
            field.set_text(&draft);
            let shows = shows.clone();
            // Once it is on the screen.
            glib::idle_add_local_once(move || shows(true));
        }
        let of = Rc::downgrade(notes);
        field.connect_changed(move |field| {
            if let Some(notes) = of.upgrade() {
                notes.drafts.borrow_mut().insert(id, field.text().into());
            }
        });
        let shown = shows.clone();
        open.connect_clicked(move |_| shown(true));
        // The keyboard may have gone back to a window since.
        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        press.connect_pressed(move |_, _, _, _| writes(true));
        field.add_controller(press);
        let of = Rc::downgrade(notes);
        let sends = move |field: &gtk::Entry| {
            if let Some(notes) = of.upgrade() {
                notes.answer(id, &field.text());
            }
        };
        let from = field.clone();
        let click = sends.clone();
        send.connect_clicked(move |_| click(&from));
        field.connect_activate(sends);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let of = Rc::downgrade(notes);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(notes) = of.upgrade() {
                notes.drafts.borrow_mut().remove(&id);
            }
            shows(false);
            glib::Propagation::Stop
        });
        field.add_controller(keys);
    }
    for one in &note.buttons {
        let (of, key) = (Rc::downgrade(notes), one.key.clone());
        button(&one.label).connect_clicked(move |_| {
            if let Some(notes) = of.upgrade() {
                notes.press(id, &key);
            }
        });
    }
    all.append(&buttons);
    all
}

/// One line of plain words.
pub fn line(words: &str, class: &str) -> Label {
    let line = Label::new(Some(words));
    line.add_css_class(class);
    line.set_single_line_mode(true);
    line.set_ellipsize(pango::EllipsizeMode::End);
    line.set_xalign(0.0);
    line
}

fn ago(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

/// What a card shows, but for the time: one that shows the same stays.
pub fn shows(kept: &Kept) -> (Note, Instant) {
    (kept.note.clone(), kept.came)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_is_short() {
        let after = |minutes: u64| ago(Duration::from_secs(minutes * 60 + 5));
        assert_eq!(
            [after(0), after(4), after(61), after(3000)],
            ["now", "4 min", "1 h", "2 d"]
        );
    }
}
