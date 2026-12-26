//! What the person attaches to a message: pictures, PDFs and text, pasted or dropped on the field to ask in, as
//! small tiles over it. The daemon has the copies and says what each is (skyarchd's `attachments.rs`); a tile
//! shows that, or why it can't be sent. Text longer than [`LONG_LINES`] lines becomes a tile of its own.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, gio, glib};
use serde_json::Value;

use crate::watch::{self, Agent, Choice, Source};
use skyarch_ui::icon;

/// Pasted text of more lines, or of more bytes where they are long, is attached rather than typed.
const LONG_LINES: usize = 20;
const LONG: usize = 2000;
/// The longest text that goes back into the field: the daemon takes no longer request.
const FIELD: usize = 4000;
/// The most of a message, as the daemon has it.
const MOST: usize = 6;
/// The largest picture read off the clipboard, one byte over what the daemon takes.
const MOST_BYTES: usize = 30_000_001;
/// How much of a text shows, in bytes.
const SHOWN: usize = 200_000;
/// The types of picture taken, the best first.
const PICTURES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];
/// A picture in a tile, in layout pixels.
const THUMB: i32 = 36;

/// Whether pasted `text` is attached rather than typed.
pub fn is_long(text: &str) -> bool {
    text.lines().count() > LONG_LINES || text.len() > LONG
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Pdf,
    Text,
}

/// Something the daemon has, to be sent with a message.
#[derive(Debug, Clone)]
pub struct Attached {
    pub number: u32,
    pub kind: Kind,
    pub name: String,
    /// Its size, in words.
    detail: String,
    thumb: Option<gdk::Texture>,
    text: Option<Rc<str>>,
}

impl Attached {
    /// What the daemon says of it. The small picture is the daemon's own, whatever the file was.
    pub fn read(number: u32, about: &Value, thumb: Vec<u8>, text: Option<String>) -> Attached {
        let amount = |name: &str| about[name].as_u64().unwrap_or_default();
        let (kind, detail) = match about["kind"].as_str() {
            Some("picture") => {
                let size = format!("{} × {}", amount("width"), amount("height"));
                (Kind::Picture, size)
            }
            Some("pdf") => (
                Kind::Pdf,
                format!("PDF · {}", glib::format_size(amount("bytes"))),
            ),
            _ => {
                let lines = match amount("lines") {
                    1 => "1 line".to_owned(),
                    lines => format!("{lines} lines"),
                };
                (Kind::Text, lines)
            }
        };
        let thumb = (kind == Kind::Picture)
            .then(|| gdk::Texture::from_bytes(&glib::Bytes::from_owned(thumb)).ok())
            .flatten();
        Attached {
            number,
            kind,
            name: about["name"].as_str().unwrap_or("Attachment").to_owned(),
            detail,
            thumb,
            text: text.filter(|_| kind == Kind::Text).map(Rc::from),
        }
    }

    fn spoken(&self) -> String {
        let kind = match self.kind {
            Kind::Picture => "Picture",
            Kind::Pdf => "Document",
            Kind::Text => "Text",
        };
        format!("{kind}: {}, {}", self.name, self.detail)
    }
}

/// Why whoever answers, as `choice` says, can't be sent `kinds`; None where nothing speaks against it.
pub fn cannot(agent: &Agent, choice: &Choice, kinds: &[Kind]) -> Option<String> {
    let option = agent.agents.iter().find(|a| a.id == choice.agent)?;
    let own = || match option.is_harness() {
        true => option.default_model.clone(),
        false => Some(agent.active_model.clone()).filter(|m| !m.is_empty()),
    };
    let chosen = choice.model.clone().or_else(own);
    let model = option.models.iter().find(|m| match &chosen {
        Some(id) => m.id == *id,
        None => m.default,
    });
    let who = match model.filter(|m| !m.name.is_empty()) {
        Some(model) => format!("{} with {}", option.name, model.name),
        None => option.name.clone(),
    };
    let what = if kinds.contains(&Kind::Picture) && model.and_then(|m| m.pictures) == Some(false) {
        "see pictures"
    } else if kinds.contains(&Kind::Pdf) && model.is_some_and(|m| !m.pdf) {
        "read PDFs"
    } else {
        return None;
    };
    Some(format!(
        "{who} can't {what}. Choose another agent or model, or take it out."
    ))
}

/// How far a tile is.
#[derive(Debug, Clone)]
enum State {
    /// The daemon copies it.
    Reading,
    Ready(Attached),
    /// It can't be sent, and why.
    Refused(String),
}

#[derive(Debug, Clone)]
struct Tile {
    key: u64,
    name: String,
    state: State,
    /// What it was made of, for an agent that isn't the daemon's.
    source: Source,
}

/// What a tray tells its view.
pub struct Told {
    /// Its tiles changed.
    pub changed: Box<dyn Fn()>,
    /// This text goes back into the field.
    pub put_back: Box<dyn Fn(&str)>,
}

/// The tiles over a field to ask in.
pub struct Tray {
    pub root: gtk::Box,
    flow: gtk::FlowBox,
    /// What speaks against sending them.
    note: Label,
    /// The text that is looked at.
    look: gtk::Box,
    looked: Cell<Option<u64>>,
    tiles: RefCell<Vec<Tile>>,
    next: Cell<u64>,
    /// Why whoever answers can't have them.
    cannot: RefCell<Option<String>>,
    /// They are for the person's developer agent, which opens the files itself: whatever the daemon says of them, they
    /// can be given.
    by_path: Cell<bool>,
    /// More came than a message takes.
    full: Cell<bool>,
    /// Those that came with the last paste, which undoing takes out.
    pasted: RefCell<Vec<u64>>,
    told: RefCell<Option<Told>>,
    /// The keyboard was on something that is gone: the field gets it.
    lost: Cell<bool>,
}

impl Tray {
    pub fn new() -> Rc<Tray> {
        let root = gtk::Box::new(Orientation::Vertical, 8);
        root.add_css_class("tray");
        root.set_visible(false);
        let flow = flow();
        flow.update_property(&[gtk::accessible::Property::Label("Attached to this message")]);
        root.append(&flow);
        let look = gtk::Box::new(Orientation::Vertical, 6);
        look.add_css_class("look");
        look.set_visible(false);
        root.append(&look);
        let note: Label = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Alert)
            .property("wrap", true)
            .property("xalign", 0.0f32)
            .property("visible", false)
            .build();
        note.add_css_class("note");
        root.append(&note);
        Rc::new(Tray {
            root,
            flow,
            note,
            look,
            looked: Cell::default(),
            tiles: RefCell::default(),
            next: Cell::new(1),
            cannot: RefCell::default(),
            by_path: Cell::default(),
            full: Cell::default(),
            pasted: RefCell::default(),
            told: RefCell::default(),
            lost: Cell::default(),
        })
    }

    pub fn tell(&self, told: Told) {
        self.told.replace(Some(told));
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.borrow().is_empty()
    }

    /// Whether one is still being read.
    pub fn is_reading(&self) -> bool {
        if self.by_path.get() {
            return false;
        }
        let tiles = self.tiles.borrow();
        tiles.iter().any(|t| matches!(t.state, State::Reading))
    }

    /// Whether what is there can be sent.
    pub fn can_send(&self) -> bool {
        if self.by_path.get() {
            return true;
        }
        let tiles = self.tiles.borrow();
        let ready = tiles.iter().all(|t| matches!(t.state, State::Ready(_)));
        ready && self.cannot.borrow().is_none()
    }

    /// Whether what had the keyboard here is gone since the last call.
    pub fn lost_focus(&self) -> bool {
        self.lost.take()
    }

    /// The kinds of those that are ready.
    pub fn kinds(&self) -> Vec<Kind> {
        let tiles = self.tiles.borrow();
        let kinds = tiles.iter().filter_map(|t| match &t.state {
            State::Ready(attached) => Some(attached.kind),
            _ => None,
        });
        kinds.collect()
    }

    /// Says why whoever answers can't have them, if so.
    pub fn set_cannot(self: &Rc<Self>, why: Option<String>) {
        if *self.cannot.borrow() != why {
            self.cannot.replace(why);
            self.show();
        }
    }

    /// Says again what speaks against sending, to who may not have seen it.
    pub fn insist(&self) {
        self.note.add_css_class("insists");
    }

    /// Empties it: they are sent.
    pub fn take(self: &Rc<Self>) -> Vec<Attached> {
        let tiles = self.tiles.take();
        self.pasted.take();
        self.full.set(false);
        self.shut_look();
        self.show();
        let ready = tiles.into_iter().filter_map(|t| match t.state {
            State::Ready(attached) => Some(attached),
            _ => None,
        });
        ready.collect()
    }

    /// Whether they are for the person's developer agent from now on.
    pub fn set_by_path(self: &Rc<Self>, on: bool) {
        if self.by_path.replace(on) != on {
            self.show();
        }
    }

    /// All of them as the person attached them.
    pub fn sources(&self) -> Vec<Source> {
        let tiles = self.tiles.borrow();
        tiles.iter().map(|tile| tile.source.clone()).collect()
    }

    /// Empties it of what no agent of the daemon's is sent.
    pub fn drop_all(self: &Rc<Self>) {
        let numbers: Vec<u32> = self.take().iter().map(|a| a.number).collect();
        if !numbers.is_empty() {
            watch::detach(numbers);
        }
    }

    /// Attaches these, pasted or dropped, each by its name.
    pub fn add(self: &Rc<Self>, sources: Vec<(String, Source)>) {
        let room = MOST.saturating_sub(self.tiles.borrow().len());
        self.full.set(sources.len() > room);
        let mut added = Vec::new();
        for (name, source) in sources.into_iter().take(room) {
            let key = self.next.get();
            self.next.set(key + 1);
            added.push(key);
            self.tiles.borrow_mut().push(Tile {
                key,
                name: name.clone(),
                state: State::Reading,
                source: source.clone(),
            });
            let read = watch::attach(name, source);
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                let Ok(read) = read.recv().await else { return };
                let state = match read {
                    Ok(read) => State::Ready(Attached::read(
                        read.number,
                        &read.about,
                        read.thumb,
                        read.text,
                    )),
                    Err(why) => State::Refused(why),
                };
                match weak.upgrade() {
                    Some(tray) => tray.came(key, state),
                    None => detach(&state),
                }
            });
        }
        self.pasted.replace(added);
        self.changed();
    }

    /// The daemon has read the tile `key`, or refused it.
    fn came(self: &Rc<Self>, key: u64, state: State) {
        {
            let mut tiles = self.tiles.borrow_mut();
            let Some(tile) = tiles.iter_mut().find(|t| t.key == key) else {
                // Taken out meanwhile.
                return detach(&state);
            };
            if let State::Ready(attached) = &state {
                tile.name = attached.name.clone();
            }
            tile.state = state;
        }
        self.changed();
    }

    /// The person takes the tile `key` out.
    fn remove(self: &Rc<Self>, key: u64) {
        let removed = {
            let mut tiles = self.tiles.borrow_mut();
            let at = tiles.iter().position(|t| t.key == key);
            at.map(|at| tiles.remove(at))
        };
        let Some(removed) = removed else { return };
        detach(&removed.state);
        self.full.set(false);
        if self.looked.get() == Some(key) {
            self.shut_look();
        }
        self.changed();
    }

    /// Something was typed: undoing is about that from now on.
    pub fn typed(&self) {
        self.pasted.take();
    }

    /// Takes out what was pasted last, unless something was typed since.
    pub fn undo(self: &Rc<Self>) -> bool {
        let pasted = self.pasted.take();
        pasted.iter().for_each(|key| self.remove(*key));
        !pasted.is_empty()
    }

    fn changed(self: &Rc<Self>) {
        self.show();
        if let Some(told) = &*self.told.borrow() {
            (told.changed)();
        }
    }

    /// What speaks against sending them, in words.
    fn against(&self) -> Option<String> {
        let full = || {
            let full = self.full.get();
            full.then(|| format!("A message takes {MOST} attachments. The others were left out."))
        };
        if self.by_path.get() {
            return full();
        }
        let refused = self.tiles.borrow().iter().find_map(|t| match &t.state {
            State::Refused(why) => Some(format!("{} can't be sent: {why}.", t.name)),
            _ => None,
        });
        refused
            .or_else(|| self.cannot.borrow().clone())
            .or_else(full)
    }

    fn show(self: &Rc<Self>) {
        if self.flow.focus_child().is_some() {
            self.lost.set(true);
        }
        while let Some(child) = self.flow.first_child() {
            self.flow.remove(&child);
        }
        for tile in self.tiles.borrow().iter() {
            append(&self.flow, &self.tile(tile));
        }
        let against = self.against();
        self.note.remove_css_class("insists");
        self.note.set_text(against.as_deref().unwrap_or_default());
        self.note.set_visible(against.is_some());
        self.root.set_visible(!self.is_empty() || against.is_some());
    }

    /// The widget of `tile`: with the way to look at a text, and to take it out.
    fn tile(self: &Rc<Self>, tile: &Tile) -> gtk::Box {
        let key = tile.key;
        let row = match &tile.state {
            State::Reading => tile_box(None, &tile.name, "Reading…"),
            State::Ready(attached) => {
                let weak = Rc::downgrade(self);
                let look = move |text: &Rc<str>| {
                    if let Some(tray) = weak.upgrade() {
                        tray.look_at(key, text);
                    }
                };
                tile_of(attached, look)
            }
            State::Refused(_) if self.by_path.get() => {
                tile_box(Some(icon("lucide-file-text-symbolic")), &tile.name, "File")
            }
            State::Refused(_) => {
                let mark = icon("lucide-triangle-alert-symbolic");
                let row = tile_box(Some(mark), &tile.name, "Can't be sent");
                row.add_css_class("refused");
                row
            }
        };
        let out = gtk::Button::new();
        out.set_child(Some(&icon("lucide-x-symbolic")));
        out.add_css_class("out");
        out.set_valign(Align::Center);
        out.set_tooltip_text(Some("Take out"));
        let spoken = format!("Take out {}", tile.name);
        out.update_property(&[gtk::accessible::Property::Label(&spoken)]);
        let weak = Rc::downgrade(self);
        // Once GTK is done with the click: it takes away what got it.
        out.connect_clicked(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(tray) = weak.upgrade() {
                    tray.remove(key);
                }
            });
        });
        row.append(&out);
        row
    }

    /// Shows the `text` of the tile `key` under the tiles, or puts it away.
    fn look_at(self: &Rc<Self>, key: u64, text: &Rc<str>) {
        if self.looked.get() == Some(key) {
            self.shut_look();
            return self.resized();
        }
        self.shut_look();
        self.looked.set(Some(key));
        self.look.append(&text_view(text));
        let buttons = gtk::Box::new(Orientation::Horizontal, 6);
        buttons.set_halign(Align::End);
        let back = gtk::Button::with_label("Put in the field");
        back.set_sensitive(text.len() <= FIELD);
        back.set_tooltip_text(match text.len() <= FIELD {
            true => Some("As if it was typed"),
            false => Some("It is too long for the field"),
        });
        let (weak, text) = (Rc::downgrade(self), text.clone());
        back.connect_clicked(move |_| {
            let (weak, text) = (weak.clone(), text.clone());
            glib::idle_add_local_once(move || {
                if let Some(tray) = weak.upgrade() {
                    tray.remove(key);
                    if let Some(told) = &*tray.told.borrow() {
                        (told.put_back)(&text);
                    }
                }
            });
        });
        let close = gtk::Button::with_label("Close");
        let weak = Rc::downgrade(self);
        close.connect_clicked(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(tray) = weak.upgrade() {
                    tray.shut_look();
                    tray.resized();
                }
            });
        });
        buttons.append(&back);
        buttons.append(&close);
        self.look.append(&buttons);
        self.look.set_visible(true);
        close.grab_focus();
        self.resized();
    }

    fn shut_look(&self) {
        if self.look.focus_child().is_some() {
            self.lost.set(true);
        }
        self.looked.set(None);
        while let Some(child) = self.look.first_child() {
            self.look.remove(&child);
        }
        self.look.set_visible(false);
    }

    /// The same tiles, and another height.
    fn resized(&self) {
        if let Some(told) = &*self.told.borrow() {
            (told.changed)();
        }
    }
}

/// A closed chat's field takes along what wasn't sent.
impl Drop for Tray {
    fn drop(&mut self) {
        self.tiles.take().iter().for_each(|t| detach(&t.state));
    }
}

/// Has the daemon delete what a tile had there.
fn detach(state: &State) {
    if let State::Ready(attached) = state {
        watch::detach(vec![attached.number]);
    }
}

fn flow() -> gtk::FlowBox {
    let flow = gtk::FlowBox::new();
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_column_spacing(6);
    flow.set_row_spacing(6);
    flow.set_max_children_per_line(3);
    flow.set_homogeneous(false);
    flow.set_halign(Align::Start);
    flow
}

/// The tile itself takes no focus: what is in it does.
fn append(flow: &gtk::FlowBox, tile: &gtk::Box) {
    let child = gtk::FlowBoxChild::new();
    child.set_focusable(false);
    child.set_halign(Align::Start);
    child.set_child(Some(tile));
    flow.append(&child);
}

/// A tile with `mark`, a name and what there is to say of it.
fn tile_box(mark: Option<gtk::Image>, name: &str, detail: &str) -> gtk::Box {
    let tile: gtk::Box = glib::Object::builder()
        .property("orientation", Orientation::Horizontal)
        .property("spacing", 8)
        .property("accessible-role", gtk::AccessibleRole::Group)
        .build();
    tile.add_css_class("tile");
    let spoken = format!("{name}, {detail}");
    tile.update_property(&[gtk::accessible::Property::Label(&spoken)]);
    if let Some(mark) = mark {
        tile.append(&mark);
    }
    tile.append(&words(name, detail));
    tile
}

fn words(name: &str, detail: &str) -> gtk::Box {
    let words = gtk::Box::new(Orientation::Vertical, 0);
    words.set_valign(Align::Center);
    for (text, class) in [(name, "name"), (detail, "detail")] {
        let label = Label::new(Some(text));
        label.add_css_class(class);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_max_width_chars(18);
        words.append(&label);
    }
    words
}

/// The tile of something the daemon has. A text is a button that `look`s at it.
fn tile_of(attached: &Attached, look: impl Fn(&Rc<str>) + 'static) -> gtk::Box {
    let mark = match (&attached.thumb, attached.kind) {
        (Some(thumb), _) => {
            let picture = gtk::Image::from_paintable(Some(thumb));
            picture.set_pixel_size(THUMB);
            picture.add_css_class("thumb");
            picture
        }
        (None, Kind::Picture) => icon("lucide-image-symbolic"),
        (None, _) => icon("lucide-file-text-symbolic"),
    };
    let Some(text) = attached.text.clone() else {
        let tile = tile_box(Some(mark), &attached.name, &attached.detail);
        tile.update_property(&[gtk::accessible::Property::Label(&attached.spoken())]);
        return tile;
    };
    let tile = gtk::Box::new(Orientation::Horizontal, 8);
    tile.add_css_class("tile");
    let inside = gtk::Box::new(Orientation::Horizontal, 8);
    inside.append(&mark);
    inside.append(&words(&attached.name, &attached.detail));
    let button = gtk::Button::new();
    button.set_child(Some(&inside));
    button.add_css_class("open");
    button.set_tooltip_text(Some("Show the text"));
    let spoken = format!("{}. Show it", attached.spoken());
    button.update_property(&[gtk::accessible::Property::Label(&spoken)]);
    button.connect_clicked(move |_| look(&text));
    tile.append(&button);
    tile
}

/// A long text to look at: its beginning, where it is very long.
fn text_view(text: &str) -> gtk::ScrolledWindow {
    let mut end = text.len().min(SHOWN);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let shown = &text[..end];
    let view = gtk::TextView::new();
    view.set_editable(false);
    view.set_cursor_visible(false);
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_accepts_tab(false);
    view.buffer().set_text(shown);
    if shown.len() < text.len() {
        let mut end = view.buffer().end_iter();
        view.buffer()
            .insert(&mut end, "\n… (the rest isn't shown here)");
    }
    view.update_property(&[gtk::accessible::Property::Label("The attached text")]);
    let scroller = gtk::ScrolledWindow::new();
    scroller.add_css_class("text");
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroller.set_min_content_height(120);
    scroller.set_max_content_height(160);
    scroller.set_child(Some(&view));
    scroller
}

/// What was sent with a message, over its words. A text opens under them.
pub fn sent(attached: &[Attached]) -> gtk::Box {
    let root = gtk::Box::new(Orientation::Vertical, 6);
    root.add_css_class("sent-with");
    root.set_halign(Align::End);
    let tiles = gtk::Box::new(Orientation::Vertical, 4);
    tiles.set_halign(Align::End);
    let look = gtk::Box::new(Orientation::Vertical, 0);
    look.add_css_class("look");
    look.set_visible(false);
    let looked = Rc::new(Cell::new(None));
    let mut row = gtk::Box::default();
    for (at, one) in attached.iter().enumerate() {
        let (shown, looked, number) = (look.clone(), looked.clone(), one.number);
        let tile = tile_of(one, move |text| {
            while let Some(child) = shown.first_child() {
                shown.remove(&child);
            }
            let open = looked.get() != Some(number);
            looked.set(open.then_some(number));
            if open {
                shown.append(&text_view(text));
            }
            shown.set_visible(open);
        });
        if at % 2 == 0 {
            row = gtk::Box::new(Orientation::Horizontal, 4);
            row.set_halign(Align::End);
            tiles.append(&row);
        }
        row.append(&tile);
    }
    root.append(&tiles);
    root.append(&look);
    root
}

/// What a clipboard, or something dragged, has for a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Has {
    Files,
    /// A picture of this type.
    Picture(&'static str),
    Text,
    Nothing,
}

/// What `formats` offer, of another program's or our own. A picture that comes with text, as cells of a
/// spreadsheet do, is that text.
pub fn has(formats: &gdk::ContentFormats) -> Has {
    // By their names too: GDK knows what becomes of them only once it has a display.
    let all = formats.clone().union_deserialize_types();
    let any = |names: &[&str]| names.iter().any(|name| formats.contain_mime_type(name));
    if all.contains_type(gdk::FileList::static_type()) || any(&["text/uri-list"]) {
        return Has::Files;
    }
    if all.contains_type(glib::Type::STRING) || any(&["text/plain", "text/plain;charset=utf-8"]) {
        return Has::Text;
    }
    let picture = PICTURES.iter().find(|kind| formats.contain_mime_type(kind));
    picture.map_or(Has::Nothing, |kind| Has::Picture(kind))
}

/// The files of `value`, by their names; empty where they are on no disk of this computer.
pub fn files(value: &glib::Value) -> Vec<(String, Source)> {
    let Ok(list) = value.get::<gdk::FileList>() else {
        return Vec::new();
    };
    let paths = list.files().into_iter().filter_map(|file| file.path());
    paths
        .map(|path| (named(&path), Source::File(path)))
        .collect()
}

fn named(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The bytes of a picture that another program hands over, unread: only the daemon looks into it.
pub async fn bytes(stream: gio::InputStream) -> Result<Vec<u8>, glib::Error> {
    let mut all = Vec::new();
    loop {
        let read = stream
            .read_bytes_future(256 * 1024, glib::Priority::DEFAULT)
            .await?;
        if read.is_empty() || all.len() >= MOST_BYTES {
            return Ok(all);
        }
        all.extend_from_slice(&read);
    }
}

/// The formats that something dragged here may have.
pub fn dropped_formats() -> gdk::ContentFormats {
    let mut formats = gdk::ContentFormatsBuilder::new().add_type(gdk::FileList::static_type());
    for kind in PICTURES {
        formats = formats.add_mime_type(kind);
    }
    formats.build()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::watch::{AgentModel, AgentOption};

    #[test]
    fn a_long_text_is_attached_and_a_short_one_typed() {
        assert!(!is_long("open firefox"));
        assert!(!is_long(&"line\n".repeat(LONG_LINES)));
        assert!(is_long(&"line\n".repeat(LONG_LINES + 1)));
        assert!(!is_long(&"a".repeat(LONG)) && is_long(&"a".repeat(LONG + 1)));
    }

    #[test]
    fn a_clipboard_has_files_before_text_and_text_before_pictures() {
        let of = |kinds: &[&str]| has(&gdk::ContentFormats::new(kinds));
        assert_eq!(of(&["text/uri-list", "text/plain"]), Has::Files);
        assert_eq!(of(&["text/plain;charset=utf-8", "image/png"]), Has::Text);
        assert_eq!(
            of(&["text/html", "image/jpeg", "image/png"]),
            Has::Picture("image/png")
        );
        assert_eq!(of(&["image/webp"]), Has::Picture("image/webp"));
        assert_eq!(of(&["application/x-something"]), Has::Nothing);
    }

    #[test]
    fn what_is_attached_is_said_in_words() {
        let read = |about: Value, text: Option<&str>| {
            Attached::read(7, &about, Vec::new(), text.map(str::to_owned))
        };
        let text = read(
            json!({ "kind": "text", "name": "Pasted text", "lines": 143 }),
            Some("x"),
        );
        assert_eq!(text.spoken(), "Text: Pasted text, 143 lines");
        assert!(text.text.is_some());
        let picture = json!({ "kind": "picture", "name": "a.png", "width": 8, "height": 6 });
        let picture = read(picture, Some("not text"));
        assert_eq!((picture.kind, &*picture.detail), (Kind::Picture, "8 × 6"));
        assert!(picture.text.is_none() && picture.thumb.is_none());
        let pdf = read(
            json!({ "kind": "pdf", "name": "a.pdf", "bytes": 2_000_000 }),
            None,
        );
        assert!(pdf.detail.starts_with("PDF · "));
    }

    #[test]
    fn who_cant_have_something_is_said_before_it_is_sent() {
        let model = |id: &str, pictures, pdf| AgentModel {
            id: id.into(),
            name: id.to_uppercase(),
            pictures,
            pdf,
            default: id == "sees",
            ..AgentModel::default()
        };
        let option = |id: &str, name: &str| AgentOption {
            id: id.into(),
            name: name.into(),
            installed: true,
            models: vec![
                model("sees", Some(true), true),
                model("blind", Some(false), false),
            ],
            ..AgentOption::default()
        };
        let agent = Agent {
            agents: vec![option("pi", "Pi"), option("skyarch", "skyarch")],
            active_model: "blind".into(),
            ..Agent::default()
        };
        let choice = |agent: &str, model: Option<&str>| Choice {
            agent: agent.into(),
            model: model.map(str::to_owned),
            effort: None,
        };
        let all = [Kind::Picture, Kind::Pdf, Kind::Text];
        assert_eq!(cannot(&agent, &choice("pi", None), &all), None);
        let why = cannot(&agent, &choice("pi", Some("blind")), &all).unwrap();
        assert!(
            why.starts_with("Pi with BLIND can't see pictures."),
            "{why}"
        );
        let why = cannot(&agent, &choice("pi", Some("blind")), &[Kind::Pdf]).unwrap();
        assert!(why.contains("read PDFs"));
        assert_eq!(
            cannot(&agent, &choice("pi", Some("blind")), &[Kind::Text]),
            None
        );
        // skyarch's own by the model that is active.
        assert!(cannot(&agent, &choice("skyarch", None), &all).is_some());
        // Nobody says.
        assert_eq!(cannot(&agent, &choice("pi", Some("other")), &all), None);
    }
}
