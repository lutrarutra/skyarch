//! The small pieces of a page: words, cards, badges, notices, progress.

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{AccessibleRole, Align, Label, Orientation};

use crate::icon;

/// What a colour says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Plain,
    /// In use, chosen.
    Accent,
    /// Ready, done.
    Good,
    /// Needs the person, or costs something.
    Warning,
    /// Failed.
    Bad,
}

impl Tone {
    pub const ALL: [Tone; 5] = [
        Tone::Plain,
        Tone::Accent,
        Tone::Good,
        Tone::Warning,
        Tone::Bad,
    ];

    pub(crate) fn dress(self, widget: &impl IsA<gtk::Widget>) {
        for class in ["accent", "good", "warning", "bad"] {
            widget.remove_css_class(class);
        }
        match self {
            Tone::Plain => {}
            Tone::Accent => widget.add_css_class("accent"),
            Tone::Good => widget.add_css_class("good"),
            Tone::Warning => widget.add_css_class("warning"),
            Tone::Bad => widget.add_css_class("bad"),
        }
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Tone::Plain | Tone::Accent => "lucide-info-symbolic",
            Tone::Good => "lucide-circle-check-symbolic",
            Tone::Warning => "lucide-triangle-alert-symbolic",
            Tone::Bad => "lucide-circle-alert-symbolic",
        }
    }
}

/// A window of its own: glass, a header bar (`window.titlebar()`), and this size at first.
pub fn window(
    app: &gtk::Application,
    title: &str,
    (width, height): (i32, i32),
) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::new(app);
    window.set_title(Some(title));
    window.add_css_class("ui-window");
    window.set_default_size(width, height);
    window.set_titlebar(Some(&gtk::HeaderBar::new()));
    window
}

/// The pages a bar of tabs or a sidebar switches between.
pub fn pages() -> gtk::Stack {
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_vexpand(true);
    stack
}

/// What a page holds, one under the other.
pub fn column() -> gtk::Box {
    let column = gtk::Box::new(Orientation::Vertical, 12);
    column.add_css_class("ui-column");
    column
}

/// `child` as wide as the window, and scrolled sideways only where it can't be that narrow.
pub fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_child(Some(child));
    scrolled
}

fn words(text: &str, class: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

fn heading_words(text: &str, class: &str, level: i32) -> Label {
    let label = Label::builder()
        .label(text)
        .accessible_role(AccessibleRole::Heading)
        .css_classes([class])
        .xalign(0.0)
        .wrap(true)
        .build();
    label.update_property(&[Property::Level(level)]);
    label
}

/// What the page is about, at its top.
pub fn page_title(text: &str) -> Label {
    heading_words(text, "ui-page-title", 1)
}

/// The title of a card or a dialog.
pub fn title(text: &str) -> Label {
    heading_words(text, "ui-title", 2)
}

/// Over a list or a group of controls: small and quiet.
pub fn heading(text: &str) -> Label {
    heading_words(text, "ui-heading", 3)
}

/// Quiet running text.
pub fn muted(text: &str) -> Label {
    words(text, "ui-muted")
}

/// A smaller quiet line about something.
pub fn detail(text: &str) -> Label {
    words(text, "ui-detail")
}

/// Code, an address, a key to compare: in the terminal's type.
pub fn code(text: &str) -> Label {
    let label = words(text, "ui-code");
    label.set_selectable(true);
    label
}

/// A name over a quieter line about it, or alone without one.
pub fn texts(name: &str, about: &str) -> gtk::Box {
    let text = gtk::Box::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    let title = Label::new(Some(name));
    title.add_css_class("ui-name");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    text.append(&title);
    if !about.is_empty() {
        text.append(&detail(about));
    }
    text
}

/// A card, for a form or anything that belongs together.
pub fn card() -> gtk::Box {
    let card = gtk::Box::new(Orientation::Vertical, 12);
    card.add_css_class("ui-row");
    card.add_css_class("ui-card");
    card
}

/// A card of rows, a line between them.
pub fn list() -> gtk::Box {
    gtk::Box::builder()
        .orientation(Orientation::Vertical)
        .accessible_role(AccessibleRole::Group)
        .css_classes(["ui-list"])
        .build()
}

/// Takes everything out of a box.
pub fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

/// A word on its colour.
pub fn badge(text: &str, tone: Tone) -> Label {
    let badge = Label::new(Some(text));
    badge.add_css_class("ui-badge");
    badge.set_valign(Align::Center);
    badge.set_halign(Align::Start);
    tone.dress(&badge);
    badge
}

/// A key's cap, for a shortcut.
pub fn key(name: &str) -> Label {
    let key = Label::new(Some(name));
    key.add_css_class("ui-key");
    key.set_valign(Align::Center);
    key.set_halign(Align::Start);
    key
}

/// Something true for as long as it shows: an icon and a sentence. A button appended to it stands
/// beside them.
pub fn notice(text: &str, tone: Tone) -> gtk::Box {
    let (notice, words) = notice_with_words(tone);
    words.set_text(text);
    notice
}

/// A [`notice`], and its words to change.
pub fn notice_with_words(tone: Tone) -> (gtk::Box, Label) {
    let notice = gtk::Box::new(Orientation::Horizontal, 10);
    notice.add_css_class("ui-notice");
    tone.dress(&notice);
    let image = icon(tone.icon());
    image.set_pixel_size(16);
    image.set_valign(Align::Start);
    let words = Label::new(None);
    words.set_xalign(0.0);
    words.set_wrap(true);
    words.set_hexpand(true);
    // The icon stays at the first line, also where a button makes the notice taller than the words.
    let said = gtk::Box::new(Orientation::Horizontal, 10);
    said.add_css_class("said");
    said.set_valign(Align::Center);
    said.append(&image);
    said.append(&words);
    notice.append(&said);
    (notice, words)
}

/// What a page says when it has nothing to show, or can't: an icon and a line, in its middle.
pub fn nothing(icon_name: &str, text: &str) -> gtk::Box {
    let nothing = gtk::Box::new(Orientation::Vertical, 10);
    nothing.add_css_class("ui-nothing");
    nothing.set_valign(Align::Center);
    nothing.append(&icon(icon_name));
    let words = muted(text);
    words.set_xalign(0.5);
    words.set_justify(gtk::Justification::Center);
    words.set_max_width_chars(48);
    nothing.append(&words);
    nothing
}

/// The buttons at the bottom of a window, a dialog or a card, together at its right edge: append them in
/// the order they stand in, the one that goes on last.
pub fn actions() -> gtk::Box {
    let actions = gtk::Box::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    actions
}

/// How far something is, named `spoken`. For one of unknown length, `pulse` it.
pub fn progress(spoken: &str) -> gtk::ProgressBar {
    let bar = gtk::ProgressBar::new();
    bar.add_css_class("ui-progress");
    bar.set_valign(Align::Center);
    bar.set_hexpand(true);
    bar.update_property(&[Property::Label(spoken)]);
    bar
}

/// How loud a microphone is, from 0 to 1, named `spoken`.
pub fn meter(spoken: &str) -> gtk::LevelBar {
    let meter = gtk::LevelBar::for_interval(0.0, 1.0);
    // One colour: no part of it is a warning.
    for offset in ["low", "high", "full"] {
        meter.remove_offset_value(Some(offset));
    }
    meter.add_css_class("ui-meter");
    meter.set_valign(Align::Center);
    meter.set_hexpand(true);
    meter.update_property(&[Property::Label(spoken)]);
    meter
}

pub fn spinner() -> gtk::Spinner {
    gtk::Spinner::builder()
        .spinning(true)
        .valign(Align::Center)
        .build()
}

/// The place of what is still loading, of about its size; -1 to fill the width. Nothing to the
/// accessibility tree: say "Loading" once, beside.
pub fn skeleton(width: i32, height: i32) -> gtk::Box {
    let skeleton = gtk::Box::builder()
        .accessible_role(AccessibleRole::Presentation)
        .css_classes(["ui-skeleton"])
        .width_request(width)
        .height_request(height)
        .hexpand(width < 0)
        .build();
    if width < 0 {
        skeleton.set_halign(Align::Fill);
    } else {
        skeleton.set_halign(Align::Start);
        skeleton.set_valign(Align::Center);
    }
    if width == height {
        skeleton.add_css_class("round");
    }
    skeleton
}

pub fn separator(orientation: Orientation) -> gtk::Separator {
    let separator = gtk::Separator::new(orientation);
    separator.add_css_class("ui-separator");
    separator
}
