//! The map as it is drawn: a tile for each workspace, and what is done with the mouse and the keys on them. What
//! follows from that is the caller's ([`Act`]). How it looks is in theme.css, under "The map of all workspaces".

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, glib, graphene};
use skyarch_hypr::Address;
use skyarch_ui::{Variant, button, clear, icon, scrolled, speak, text_scale};

use super::map::{Arrow, GAPS, Sheet, Shown, Space, State, Work, new_space, step};
use super::taker::Taken;
use crate::approval::label;
use crate::runs::Id;
use crate::shortcuts;
use crate::sign::{self, Badge};

/// How wide the tiles are together: this, or this share of a wide screen, with this much beside them.
const WIDTH: i32 = 1400;
const SHARE: f64 = 0.75;
const BESIDE: i32 = 48;
/// How far the pointer goes before a window goes along, in layout pixels.
const FAR: f64 = 8.0;
/// This near to the upper or lower edge, a window that is dragged scrolls the map, and how far each time.
const EDGE: f64 = 48.0;
const SCROLL: f64 = 14.0;
/// A window less wide or high than this on the map has only its icon.
const TITLED: [i32; 2] = [96, 72];

/// What the person does on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// To the workspace with this number.
    Go(i64),
    /// The window to that one, without the person.
    Bring(Address, i64),
    Stop(Id),
    /// To the workspace with this number, where the request's approval comes up.
    ShowCard(Id, i64),
    /// Back to where they were.
    Leave,
}

type Acts = Rc<dyn Fn(Act)>;

/// A window that is held with the mouse.
#[derive(Debug, Clone)]
struct Held {
    window: Address,
    app: String,
    /// The workspace it is on.
    from: i64,
    /// It goes along with the pointer.
    goes: bool,
    /// The workspace it is over.
    over: Option<i64>,
}

/// What came while a window was dragged: the workspaces, how many agents work, and how many wait.
type Late = (Vec<Space>, (usize, usize));

pub struct Map {
    root: gtk::Overlay,
    works: Label,
    waits: Label,
    scroller: gtk::ScrolledWindow,
    grid: gtk::Grid,
    tiles: RefCell<Vec<Rc<Tile>>>,
    /// The tile of a new workspace, the number of that, and the room of its picture.
    new: gtk::Button,
    new_id: Cell<i64>,
    /// What follows the pointer while a window is dragged.
    ghost: Label,
    /// How wide all of it is.
    width: i32,
    scale: f64,
    sheet: Cell<Option<Sheet>>,
    wallpaper: Option<gdk::Paintable>,
    pictures: RefCell<HashMap<Address, gdk::Texture>>,
    held: RefCell<Option<Held>>,
    late: RefCell<Option<Late>>,
    act: Acts,
}

impl Map {
    /// For a screen so wide in layout pixels, at this `scale`, with the `wallpaper` behind the windows. `act` does
    /// what the person asks for.
    pub fn new(
        screen: i32,
        scale: f64,
        wallpaper: Option<gdk::Paintable>,
        act: impl Fn(Act) + 'static,
    ) -> Rc<Map> {
        let act: Acts = Rc::new(act);
        let width = ((f64::from(screen) * SHARE) as i32)
            .max(WIDTH)
            .min(screen - 2 * BESIDE)
            .max(1);

        let head = gtk::Box::new(Orientation::Horizontal, 20);
        head.add_css_class("head");
        let title = label("All workspaces", &["title"]);
        title.set_hexpand(true);
        head.append(&title);
        let (works, waits) = (label("", &["works"]), label("", &["waits"]));
        head.append(&works);
        head.append(&waits);

        let grid = gtk::Grid::new();
        grid.set_column_spacing(GAPS[0] as u32);
        grid.set_row_spacing(GAPS[1] as u32);
        grid.set_halign(Align::Center);
        grid.set_valign(Align::Center);
        grid.add_css_class("tiles");
        let scroller = scrolled(&grid);
        scroller.set_vexpand(true);

        let foot = gtk::Box::new(Orientation::Horizontal, 20);
        foot.add_css_class("foot");
        let how = label(
            "Click a workspace to go there. Drag a window to move it.",
            &[],
        );
        how.set_hexpand(true);
        foot.append(&how);
        let back = label("", &[]);
        shortcuts::follow(&back, |back| {
            let keys = shortcuts::said("overview").map_or_else(String::new, |k| format!(", {k}"));
            back.set_text(&format!(
                "Escape{keys} or three fingers spread: back to where you were"
            ));
        });
        foot.append(&back);

        let body = gtk::Box::new(Orientation::Vertical, 0);
        body.add_css_class("body");
        for bar in [&head, &foot] {
            bar.set_halign(Align::Center);
            bar.set_size_request(width, -1);
        }
        body.append(&head);
        body.append(&scroller);
        body.append(&foot);

        let new = gtk::Button::new();
        new.add_css_class("new");
        new.set_valign(Align::Start);
        let words = gtk::Box::new(Orientation::Vertical, 8);
        words.set_valign(Align::Center);
        words.append(&icon("lucide-plus-symbolic"));
        words.append(&Label::new(Some("New workspace")));
        new.set_child(Some(&words));
        speak(&new, "New workspace");

        let ghost = Label::new(None);
        ghost.add_css_class("ghost");
        ghost.set_halign(Align::Start);
        ghost.set_valign(Align::Start);
        ghost.set_can_target(false);
        ghost.set_visible(false);

        let root = gtk::Overlay::new();
        root.add_css_class("overview");
        root.set_child(Some(&body));
        root.add_overlay(&ghost);

        let map = Rc::new(Map {
            root,
            works,
            waits,
            scroller,
            grid,
            tiles: RefCell::default(),
            new,
            new_id: Cell::new(1),
            ghost,
            width,
            scale,
            sheet: Cell::default(),
            wallpaper,
            pictures: RefCell::default(),
            held: RefCell::default(),
            late: RefCell::default(),
            act,
        });
        let weak = Rc::downgrade(&map);
        map.new.connect_clicked(move |_| {
            if let Some(map) = weak.upgrade() {
                (map.act)(Act::Go(map.new_id.get()));
            }
        });
        map.follow_drags();
        map
    }

    pub fn root(&self) -> &gtk::Overlay {
        &self.root
    }

    /// Shows the workspaces, and at the top how many agents work and how many wait. What stays as it is isn't
    /// made anew: it may have the keyboard, or be under a press.
    pub fn show(&self, spaces: Vec<Space>, counts: (usize, usize)) {
        if self.held.borrow().is_some() {
            *self.late.borrow_mut() = Some((spaces, counts));
            return;
        }
        self.works.set_text(&format!("● {} working", counts.0));
        let waits = match counts.1 {
            0 => "None waiting for you".to_owned(),
            count => format!("● {count} waiting for you"),
        };
        self.waits.set_text(&waits);
        set_class(&self.works, "some", counts.0 > 0);
        set_class(&self.waits, "some", counts.1 > 0);

        let sheet = Sheet::of(&spaces, self.width, text_scale());
        self.new_id.set(new_space(&spaces));
        let ids = |tiles: &[Rc<Tile>]| tiles.iter().map(|tile| tile.id).collect::<Vec<_>>();
        let before = ids(&self.tiles.borrow());
        let tiles: Vec<Rc<Tile>> = spaces
            .into_iter()
            .map(|space| {
                let known = self.tile(space.id);
                let tile = known.unwrap_or_else(|| Tile::new(space.id, &self.act));
                tile.show(space, sheet, self);
                tile
            })
            .collect();
        let laid_out = self.sheet.replace(Some(sheet)) == Some(sheet) && ids(&tiles) == before;
        if !laid_out {
            self.lay_out(&tiles, sheet);
        }
        *self.tiles.borrow_mut() = tiles;
    }

    /// Puts the tiles beside and under each other. The one with the keyboard keeps it.
    fn lay_out(&self, tiles: &[Rc<Tile>], sheet: Sheet) {
        let chosen = self.chosen();
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        self.new.set_size_request(sheet.width, sheet.height);
        let roots = tiles.iter().map(|tile| tile.root.upcast_ref());
        let new: &gtk::Widget = self.new.upcast_ref();
        for (at, root) in roots.chain([new]).enumerate() {
            let (row, column) = (at / sheet.columns, at % sheet.columns);
            self.grid.attach(root, column as i32, row as i32, 1, 1);
        }
        match chosen.map(|id| tiles.iter().find(|tile| tile.id == id)) {
            Some(Some(tile)) => tile.go.grab_focus(),
            Some(None) => self.new.grab_focus(),
            None => false,
        };
    }

    fn tile(&self, id: i64) -> Option<Rc<Tile>> {
        let tiles = self.tiles.borrow();
        tiles.iter().find(|tile| tile.id == id).cloned()
    }

    /// The workspace whose tile has the keyboard; for the new one, which has no tile of its own, 0.
    fn chosen(&self) -> Option<i64> {
        let has = |widget: &gtk::Widget| {
            widget
                .state_flags()
                .intersects(gtk::StateFlags::FOCUS_WITHIN | gtk::StateFlags::FOCUSED)
        };
        if has(self.new.upcast_ref()) {
            return Some(0);
        }
        let tiles = self.tiles.borrow();
        let tile = tiles.iter().find(|tile| has(tile.root.upcast_ref()));
        tile.map(|tile| tile.id)
    }

    /// Gives the keyboard to the tile of the workspace that the person is on.
    pub fn choose_here(&self) {
        let tiles = self.tiles.borrow();
        if let Some(tile) = tiles.iter().find(|tile| tile.space.borrow().here) {
            tile.go.grab_focus();
        }
    }

    /// A key was pressed: whether that was for the map.
    pub fn key(&self, key: gdk::Key, held: gdk::ModifierType) -> bool {
        let others = gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK;
        if held.intersects(others) {
            return false;
        }
        let arrow = match key {
            gdk::Key::Escape => {
                if !self.let_go() {
                    (self.act)(Act::Leave);
                }
                return true;
            }
            gdk::Key::Left | gdk::Key::KP_Left => Arrow::Left,
            gdk::Key::Right | gdk::Key::KP_Right => Arrow::Right,
            gdk::Key::Up | gdk::Key::KP_Up => Arrow::Up,
            gdk::Key::Down | gdk::Key::KP_Down => Arrow::Down,
            _ => return false,
        };
        let Some(sheet) = self.sheet.get() else {
            return true;
        };
        let to = {
            let tiles = self.tiles.borrow();
            let chosen = self.chosen();
            let from = tiles
                .iter()
                .position(|tile| Some(tile.id) == chosen)
                .unwrap_or(tiles.len());
            let to = match chosen {
                None => tiles.iter().position(|tile| tile.space.borrow().here),
                Some(_) => Some(step(from, arrow, sheet.columns, tiles.len() + 1)),
            };
            tiles.get(to.unwrap_or(0)).map(|tile| tile.go.clone())
        };
        to.unwrap_or_else(|| self.new.clone()).grab_focus();
        true
    }

    /// The windows, and how large their pictures are to be, those of the workspace that the person is on first;
    /// only those with a `working` agent if so asked.
    pub fn wanted(&self, working: bool) -> Vec<(Address, [u32; 2])> {
        let tiles = self.tiles.borrow();
        let mut tiles: Vec<_> = tiles.iter().collect();
        tiles.sort_by_key(|tile| !tile.space.borrow().here);
        let size = |place: [i32; 4]| {
            [place[2], place[3]].map(|side| (f64::from(side) * self.scale).ceil() as u32)
        };
        tiles
            .iter()
            .flat_map(|tile| {
                let panes = tile.panes.borrow();
                let wanted = panes.iter().filter(|pane| pane.shown.works || !working);
                let wanted = wanted.map(|pane| (pane.shown.address, size(pane.place)));
                wanted.collect::<Vec<_>>()
            })
            .collect()
    }

    /// A window's picture has come.
    pub fn picture(&self, taken: Taken) {
        let texture: gdk::Texture = gdk::MemoryTexture::new(
            taken.width as i32,
            taken.height as i32,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(taken.rgb),
            taken.width as usize * 3,
        )
        .upcast();
        for tile in self.tiles.borrow().iter() {
            for pane in tile.panes.borrow().iter() {
                if pane.shown.address == taken.window {
                    pane.show_picture(&texture);
                }
            }
        }
        self.pictures.borrow_mut().insert(taken.window, texture);
    }

    fn follow_drags(self: &Rc<Self>) {
        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        // Before the tile's button, which would take the press for itself.
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, x, y| {
            let held = weak.upgrade().and_then(|map| {
                let held = map.window_at(x, y)?;
                *map.held.borrow_mut() = Some(held);
                Some(())
            });
            if held.is_none() {
                drag.set_state(gtk::EventSequenceState::Denied);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |drag, dx, dy| {
            let Some((map, (x, y))) = weak.upgrade().zip(drag.start_point()) else {
                return;
            };
            if map.drag(x + dx, y + dy, dx.hypot(dy) >= FAR) {
                drag.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_cancel(move |_, _| {
            if let Some(map) = weak.upgrade() {
                map.let_go();
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            let Some(map) = weak.upgrade() else {
                return;
            };
            let held = map.held.borrow().clone();
            map.let_go();
            if let Some(held) = held
                && let Some(over) = held.over
                && over != held.from
            {
                (map.act)(Act::Bring(held.window, over));
            }
        });
        self.root.add_controller(drag);
    }

    /// The pointer is at `x`, `y` with the window held, and went `far` enough to mean it. Whether the window
    /// goes along from now on.
    fn drag(&self, x: f64, y: f64, far: bool) -> bool {
        let begins = {
            let mut held = self.held.borrow_mut();
            let Some(held) = held.as_mut() else {
                return false;
            };
            if !held.goes && !far {
                return false;
            }
            let begins = !held.goes;
            held.goes = true;
            held.over = self.tile_at(x, y);
            begins
        };
        let Some(held) = self.held.borrow().clone() else {
            return false;
        };
        let to = held.over.filter(|over| *over != held.from);
        for tile in self.tiles.borrow().iter() {
            set_class(&tile.go, "drop", to == Some(tile.id));
            for pane in tile.panes.borrow().iter() {
                set_class(&pane.root, "held", pane.shown.address == held.window);
            }
        }
        set_class(&self.new, "drop", to == Some(self.new_id.get()));
        if begins {
            self.ghost.set_text(&held.app);
            self.ghost.set_visible(true);
        }
        // Over the pointer, and on the screen.
        let (_, natural) = self.ghost.preferred_size();
        // What is measured has the margins in it.
        let width = natural.width() - self.ghost.margin_start();
        let height = natural.height() - self.ghost.margin_top();
        let left = x as i32 - width / 2;
        let most = (self.root.width() - width).max(0);
        self.ghost.set_margin_start(left.clamp(0, most));
        let top = y as i32 - height - 10;
        self.ghost.set_margin_top(top.max(0));
        if let Some(at) = point_in(&self.root, &self.scroller, x, y) {
            let scroll = self.scroller.vadjustment();
            if at[1] < EDGE {
                scroll.set_value(scroll.value() - SCROLL);
            } else if at[1] > f64::from(self.scroller.height()) - EDGE {
                scroll.set_value(scroll.value() + SCROLL);
            }
        }
        begins
    }

    /// Lets go of the window that is dragged, without doing anything. Whether there was one.
    fn let_go(&self) -> bool {
        let held = self.held.take();
        self.ghost.set_visible(false);
        for tile in self.tiles.borrow().iter() {
            tile.go.remove_css_class("drop");
            for pane in tile.panes.borrow().iter() {
                pane.root.remove_css_class("held");
            }
        }
        self.new.remove_css_class("drop");
        if let Some((spaces, counts)) = self.late.take() {
            self.show(spaces, counts);
        }
        held.is_some_and(|held| held.goes)
    }

    /// The window at this place of the map.
    fn window_at(&self, x: f64, y: f64) -> Option<Held> {
        if !is_in(&self.root, &self.scroller, x, y) {
            return None;
        }
        let tiles = self.tiles.borrow();
        tiles.iter().find_map(|tile| {
            let at = point_in(&self.root, &tile.desk, x, y)?;
            let panes = tile.panes.borrow();
            // The last is on top.
            let pane = panes.iter().rev().find(|pane| pane.holds(at))?;
            Some(Held {
                window: pane.shown.address,
                app: pane.shown.app.name.clone(),
                from: tile.id,
                goes: false,
                over: None,
            })
        })
    }

    /// The workspace whose tile is there, the new one too.
    fn tile_at(&self, x: f64, y: f64) -> Option<i64> {
        if !is_in(&self.root, &self.scroller, x, y) {
            return None;
        }
        let tiles = self.tiles.borrow();
        let tile = tiles.iter().find(|t| is_in(&self.root, &t.root, x, y));
        tile.map(|tile| tile.id)
            .or_else(|| is_in(&self.root, &self.new, x, y).then(|| self.new_id.get()))
    }
}

/// Where `x`, `y` of `root` is in `widget`.
fn point_in(
    root: &impl IsA<gtk::Widget>,
    widget: &impl IsA<gtk::Widget>,
    x: f64,
    y: f64,
) -> Option<[f64; 2]> {
    let point = graphene::Point::new(x as f32, y as f32);
    let at = root.compute_point(widget, &point)?;
    Some([f64::from(at.x()), f64::from(at.y())])
}

fn is_in(root: &impl IsA<gtk::Widget>, widget: &impl IsA<gtk::Widget>, x: f64, y: f64) -> bool {
    let sizes = [widget.as_ref().width(), widget.as_ref().height()].map(f64::from);
    point_in(root, widget, x, y)
        .is_some_and(|at| (0..2).all(|side| at[side] >= 0.0 && at[side] < sizes[side]))
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    match on {
        true => widget.add_css_class(class),
        false => widget.remove_css_class(class),
    }
}

/// A line of text that takes the room there is, and asks for none: a tile is as wide as its picture.
fn line(text: &str, class: &str) -> Label {
    let line = Label::new(Some(text));
    line.add_css_class(class);
    line.set_xalign(0.0);
    line.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.set_max_width_chars(1);
    line.set_hexpand(true);
    line
}

/// A workspace: its picture, what it is called and holds, and what the agents do there.
struct Tile {
    id: i64,
    space: RefCell<Space>,
    root: gtk::Box,
    /// The picture, which leads there.
    go: gtk::Button,
    /// Holds the windows, each at its place.
    desk: gtk::Overlay,
    room: gtk::Box,
    ground: gtk::Picture,
    size: Cell<[i32; 2]>,
    panes: Rc<RefCell<Vec<Pane>>>,
    apps: Label,
    here: Label,
    works: gtk::Box,
    rows: RefCell<Vec<Row>>,
    act: Acts,
}

impl Tile {
    fn new(id: i64, act: &Acts) -> Rc<Tile> {
        let desk = gtk::Overlay::new();
        desk.set_overflow(gtk::Overflow::Hidden);
        let ground = gtk::Picture::new();
        ground.set_content_fit(gtk::ContentFit::Fill);
        // What lies over the first child has no say in the size: a wallpaper would like to be as large as the screen.
        let room = gtk::Box::new(Orientation::Vertical, 0);
        desk.set_child(Some(&room));
        desk.add_overlay(&ground);
        let panes: Rc<RefCell<Vec<Pane>>> = Rc::default();
        let placed = Rc::downgrade(&panes);
        desk.connect_get_child_position(move |_, child| {
            let panes = placed.upgrade()?;
            let panes = panes.borrow();
            let pane = panes
                .iter()
                .find(|pane| pane.root.upcast_ref::<gtk::Widget>() == child)?;
            let [left, top, width, height] = pane.place;
            Some(gdk::Rectangle::new(left, top, width, height))
        });

        let go = gtk::Button::new();
        go.add_css_class("space");
        go.set_child(Some(&desk));
        go.set_halign(Align::Center);
        let to = act.clone();
        go.connect_clicked(move |_| to(Act::Go(id)));

        let name = label(&format!("Workspace {id}"), &["name"]);
        let apps = line("", "apps");
        let here = Label::new(None);
        here.add_css_class("here");
        let words = gtk::Box::new(Orientation::Horizontal, 10);
        words.add_css_class("words");
        name.set_wrap(false);
        words.append(&name);
        words.append(&apps);
        words.append(&here);

        let works = gtk::Box::new(Orientation::Vertical, 8);
        let root = gtk::Box::new(Orientation::Vertical, 8);
        root.set_valign(Align::Start);
        root.append(&go);
        root.append(&words);
        root.append(&works);
        Rc::new(Tile {
            id,
            space: RefCell::new(Space {
                id,
                shape: [0; 2],
                here: false,
                on: None,
                apps: Vec::new(),
                windows: Vec::new(),
                works: Vec::new(),
            }),
            root,
            go,
            desk,
            room,
            ground,
            size: Cell::default(),
            panes,
            apps,
            here,
            works,
            rows: RefCell::default(),
            act: act.clone(),
        })
    }

    fn show(&self, space: Space, sheet: Sheet, map: &Map) {
        let size = sheet.picture(space.shape);
        let resized = self.size.replace(size) != size;
        if resized {
            self.root.set_size_request(sheet.width, -1);
            self.room.set_size_request(size[0], size[1]);
            self.ground.set_paintable(map.wallpaper.as_ref());
        }
        let was = self.space.replace(space.clone());
        if resized || was.windows != space.windows {
            for pane in self.panes.take() {
                self.desk.remove_overlay(&pane.root);
            }
            for shown in &space.windows {
                let pane = Pane::new(shown.clone(), Sheet::window(size, shown.place));
                if let Some(texture) = map.pictures.borrow().get(&shown.address) {
                    pane.show_picture(texture);
                }
                let root = pane.root.clone();
                self.panes.borrow_mut().push(pane);
                self.desk.add_overlay(&root);
            }
        }
        set_class(&self.go, "here", space.here);
        set_class(&self.go, "waits", space.waits());
        let apps = space.apps_said();
        self.apps.set_text(&apps);
        self.here.set_text(&match &space.on {
            _ if space.here => "You're here".to_owned(),
            Some(on) => format!("Shown on {on}"),
            None => String::new(),
        });
        speak(&self.go, &format!("Go to workspace {}: {apps}", self.id));
        self.show_works(&space.works);
    }

    /// What an agent says of itself changes often: only that is written anew then, or its button would go from
    /// under the pointer.
    fn show_works(&self, works: &[Work]) {
        let same = {
            let rows = self.rows.borrow();
            let shown = rows.iter().map(|row| (row.id, row.state));
            shown.eq(works.iter().map(|work| (work.id, work.state)))
        };
        if !same {
            clear(&self.works);
            let rows = works.iter().map(|work| Row::new(work, self.id, &self.act));
            let rows: Vec<Row> = rows.collect();
            for row in &rows {
                self.works.append(&row.root);
            }
            *self.rows.borrow_mut() = rows;
        }
        for (row, work) in self.rows.borrow().iter().zip(works) {
            row.step.set_text(&work.step);
            row.agent.set_text(&work.agent);
            row.agent.set_visible(!work.agent.is_empty());
        }
    }
}

/// A window.
struct Pane {
    shown: Shown,
    /// Left, top, width and height in its tile's picture.
    place: [i32; 4],
    root: gtk::Overlay,
    picture: gtk::Picture,
    stand_in: gtk::Box,
}

impl Pane {
    fn new(shown: Shown, place: [i32; 4]) -> Pane {
        let [_, _, width, height] = place;
        let stand_in = gtk::Box::new(Orientation::Vertical, 4);
        stand_in.set_valign(Align::Center);
        let image = gtk::Image::new();
        image.set_pixel_size((width.min(height) / 3).clamp(8, 48));
        shown.app.icon.show(&image);
        stand_in.append(&image);
        if width >= TITLED[0] && height >= TITLED[1] {
            let title = Label::new(Some(&shown.title));
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            stand_in.append(&title);
        }
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Fill);
        picture.set_can_shrink(true);
        let root = gtk::Overlay::new();
        root.add_css_class("window");
        root.set_overflow(gtk::Overflow::Hidden);
        root.set_child(Some(&picture));
        root.add_overlay(&stand_in);
        root.set_tooltip_text(Some(&shown.title));
        set_class(&root, "works", shown.works);
        Pane {
            shown,
            place,
            root,
            picture,
            stand_in,
        }
    }

    fn holds(&self, at: [f64; 2]) -> bool {
        let [left, top, width, height] = self.place.map(f64::from);
        (left..left + width).contains(&at[0]) && (top..top + height).contains(&at[1])
    }

    fn show_picture(&self, texture: &gdk::Texture) {
        self.picture.set_paintable(Some(texture));
        self.stand_in.set_visible(false);
    }
}

/// What an agent does, under its workspace.
struct Row {
    id: Id,
    state: State,
    root: gtk::Box,
    step: Label,
    agent: Label,
}

impl Row {
    fn new(work: &Work, on: i64, act: &Acts) -> Row {
        let goal = line(&work.goal, "goal");
        goal.set_tooltip_text(Some(&work.goal));
        let step = line("", "step");
        let agent = line("", "agent");
        let stands = gtk::Box::new(Orientation::Horizontal, 7);
        if let Some(sign) = work.state.sign() {
            stands.append(Badge::of(sign, false, sign::SIZE).widget());
        } else {
            let dot = gtk::Box::new(Orientation::Horizontal, 0);
            dot.add_css_class("dot");
            dot.set_valign(Align::Center);
            stands.append(&dot);
        }
        stands.append(&step);
        let words = gtk::Box::new(Orientation::Vertical, 3);
        words.set_hexpand(true);
        words.set_valign(Align::Center);
        words.append(&goal);
        words.append(&stands);
        words.append(&agent);

        let root = gtk::Box::new(Orientation::Horizontal, 10);
        root.add_css_class("work");
        root.add_css_class(work.state.class());
        root.append(&words);
        let does = match work.state {
            State::Works => Some(("Stop", Variant::Outline, Act::Stop(work.id))),
            State::Waits => Some(("Show card", Variant::Solid, Act::ShowCard(work.id, on))),
            State::Done | State::Failed | State::Stopped => None,
        };
        if let Some((text, variant, what)) = does {
            let does = button(text, variant);
            does.set_valign(Align::Center);
            speak(&does, &format!("{text}: {}", work.goal));
            let act = act.clone();
            does.connect_clicked(move |does| {
                if let Act::Stop(_) = what {
                    // It ends as soon as it can.
                    does.set_sensitive(false);
                }
                act(what);
            });
            root.append(&does);
        }
        Row {
            id: work.id,
            state: work.state,
            root,
            step,
            agent,
        }
    }
}
