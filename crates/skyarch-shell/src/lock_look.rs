//! Has the lock screen look like the login screen (skyarch-greeter): the same sky, and everything on it at the same
//! place and size.
//!
//! hyprlock shows it. Nothing is drawn when the screen locks: while the desktop runs, this draws the sky for each
//! display beforehand and writes it with a configuration into `$XDG_RUNTIME_DIR/skyarch-lock`, which
//! config/hypr/hyprlock.conf reads in. Without it, that one has a plain ground and a field for any display. A
//! hyprlock that crashed takes this folder's configuration away (skyarch-lock.service), and none is written until
//! the person signs out.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File};
use std::io::{self, BufWriter};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::cairo::{Context, Format, ImageSurface};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use skyarch_sky::Place;

const FOLDER: &str = "skyarch-lock";
const LOOK: &str = "look.conf";
/// The look that hyprlock crashed with, as skyarch-lock.service names it.
const CRASHED: &str = "crashed.conf";

/// How often the sky is drawn anew: the stars move on by four degrees.
const REDRAW: Duration = Duration::from_secs(15 * 60);
/// What changes together is drawn once, and not while the desktop starts.
const SETTLE: Duration = Duration::from_secs(2);

const INTERFACE: &str = "org.gnome.desktop.interface";
const SCALE: &str = "text-scaling-factor";
const SCHEME: &str = "color-scheme";
/// The keyboard's properties in GTK 4.18, newer than the one the crate is built for.
const NAMES: &str = "layout-names";

// The login screen's measures (its form.rs and style.css; a test compares them). Shares are of the display's height.
const HORIZON: f64 = 640.0 / 1080.0;
const LINE: f64 = 30.0 / 1080.0;
const TIME: f64 = 0.15;
const DIGITS: f64 = 0.13;
const NAME: f64 = 0.715;
const WIDTH: f64 = 340.0;
const FIELD: f64 = 48.0;
const GAP: f64 = 14.0;
const CAPS: &str = "Caps Lock is on";
const ASKS: &str = "Password";
/// Icons: GTK's usual ones, and those in the corner.
const ICON: f64 = 16.0;
const CORNER_ICON: f64 = 18.0;
/// Inter's height above and below the line, as shares of its size.
const ASCENT: f64 = 0.96875;
const DESCENT: f64 = 0.2415;

/// Its colours, as `RRGGBB` and `RRGGBBAA`.
struct Colours {
    ink: &'static str,
    quiet: &'static str,
    line: &'static str,
    on_glass: &'static str,
    ring: &'static str,
    glow: &'static str,
    wrong: &'static str,
    warn: &'static str,
    /// The picture's own (skyarch-wallpaper): its ground and its sea.
    ground: &'static str,
    sea: &'static str,
}

const DARK: Colours = Colours {
    ink: "FAFAFA",
    quiet: "C4C4C8",
    line: "FFFFFF26",
    on_glass: "121215B8",
    ring: "3B82F6",
    glow: "3B82F673",
    wrong: "F87171",
    warn: "FACC15",
    ground: "09090B",
    sea: "0C1638",
};

const LIGHT: Colours = Colours {
    ink: "0A0A0A",
    quiet: "4B4B50",
    line: "0A0A0A24",
    on_glass: "FFFFFFCC",
    ring: "3B82F6",
    glow: "3B82F659",
    wrong: "B91C1C",
    warn: "A16207",
    ground: "FAFAFA",
    sea: "C8D6F0",
};

/// One display: as Hyprland calls it, its size in the desktop's pixels and its scale.
#[derive(Debug, Clone, PartialEq)]
struct Display {
    name: String,
    size: (f64, f64),
    scale: f64,
}

impl Display {
    /// Its size in its own pixels, as hyprlock works it out.
    fn pixels(&self) -> (f64, f64) {
        let own = |side: f64| (side * self.scale + 1e-6).floor();
        (own(self.size.0), own(self.size.1))
    }
}

/// A small picture, drawn by GTK: straight RGBA.
#[derive(Debug, Clone)]
struct Small {
    size: (i32, i32),
    rgba: Vec<u8>,
}

/// What GTK has to draw or measure for a display.
#[derive(Debug, Clone)]
struct Parts {
    arrow: Small,
    keyboard: Small,
    /// A sheet of sea with the note on Caps Lock cut out.
    caps: Small,
    /// How wide "Password" is in the field, in the display's pixels.
    asks: f64,
    /// How wide the name of the widest layout is, in the display's pixels. None without a keyboard.
    layout: Option<f64>,
}

/// Everything the look depends on.
#[derive(Debug, Clone)]
struct Wanted {
    displays: Vec<(Display, Parts)>,
    dark: bool,
    text: f64,
    person: String,
    place: Place,
}

/// Draws it now, whenever what it shows changes, and from time to time.
#[derive(Clone)]
pub struct LockLook(Rc<Inner>);

struct Inner {
    folder: PathBuf,
    display: gdk::Display,
    interface: Option<gio::Settings>,
    city: RefCell<String>,
    /// A change waits for others that come with it.
    due: Cell<bool>,
    /// One drawing at a time; what changes meanwhile is drawn after it.
    works: Cell<bool>,
    again: Cell<bool>,
}

impl std::fmt::Debug for LockLook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LockLook").field(&self.0.folder).finish()
    }
}

impl LockLook {
    /// Follows the displays, the look and the keyboard, for as long as the shell runs.
    pub fn start(display: &gdk::Display, city: &str) -> Option<LockLook> {
        let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        let schema =
            gio::SettingsSchemaSource::default().and_then(|all| all.lookup(INTERFACE, true));
        let interface = schema
            .filter(|schema| schema.has_key(SCALE) && schema.has_key(SCHEME))
            .map(|_| gio::Settings::new(INTERFACE));
        let look = LockLook(Rc::new(Inner {
            folder: runtime.join(FOLDER),
            display: display.clone(),
            interface,
            city: RefCell::new(city.to_owned()),
            due: Cell::new(false),
            works: Cell::new(false),
            again: Cell::new(false),
        }));
        for key in [SCHEME, SCALE] {
            if let Some(interface) = &look.0.interface {
                let look = look.clone();
                interface.connect_changed(Some(key), move |_, _| look.changed());
            }
        }
        let keyboard = display.default_seat().and_then(|seat| seat.keyboard());
        if let Some(keyboard) = keyboard.filter(|it| it.find_property(NAMES).is_some()) {
            let look = look.clone();
            keyboard.connect_notify_local(Some(NAMES), move |_, _| look.changed());
        }
        let monitors = display.monitors();
        let follow = {
            let look = look.clone();
            move |monitors: &gio::ListModel| {
                // Its size and scale come one after the other, and change with the settings.
                for monitor in monitors.iter::<gdk::Monitor>().flatten() {
                    for property in ["geometry", "scale", "connector"] {
                        let look = look.clone();
                        monitor.connect_notify_local(Some(property), move |_, _| look.changed());
                    }
                }
                look.changed();
            }
        };
        follow(&monitors);
        monitors.connect_items_changed(move |all, at, _, added| {
            let new = gio::ListStore::new::<gdk::Monitor>();
            for index in at..at + added {
                if let Some(monitor) = all.item(index).and_downcast::<gdk::Monitor>() {
                    new.append(&monitor);
                }
            }
            follow(new.upcast_ref());
        });
        // The list lives as long as something holds it.
        std::mem::forget(monitors);
        let again = look.clone();
        glib::timeout_add_local(REDRAW, move || {
            again.changed();
            glib::ControlFlow::Continue
        });
        Some(look)
    }

    /// Another city's sky (empty: the system timezone's).
    pub fn set_city(&self, city: &str) {
        *self.0.city.borrow_mut() = city.to_owned();
        self.changed();
    }

    fn changed(&self) {
        if self.0.due.replace(true) {
            return;
        }
        let look = self.clone();
        glib::timeout_add_local_once(SETTLE, move || {
            look.0.due.set(false);
            look.draw();
        });
    }

    fn draw(&self) {
        if self.0.works.get() {
            self.0.again.set(true);
            return;
        }
        self.0.works.set(true);
        let look = self.clone();
        glib::spawn_future_local(async move {
            let displays = gio::spawn_blocking(displays).await;
            match displays.unwrap_or_else(|_| Err("asking Hyprland broke off".into())) {
                Ok(displays) => look.draw_for(displays),
                Err(e) => {
                    eprintln!("skyarch-shell: the lock screen keeps its look: {e}");
                    look.0.works.set(false);
                }
            }
        });
    }

    fn draw_for(&self, displays: Vec<Display>) {
        let wanted = self.wanted(displays);
        if wanted.displays.is_empty() {
            self.0.works.set(false);
            return;
        }
        let folder = self.0.folder.clone();
        let (sender, done) = async_channel::bounded(1);
        let drawn = std::thread::Builder::new()
            .name("lock-look".into())
            .spawn(move || {
                // Only this thread's: everything else goes first, above all a lock that starts.
                let _ = rustix::process::setpriority_process(None, 19);
                let _ = sender.send_blocking(write(&folder, &wanted));
            });
        if let Err(e) = drawn {
            eprintln!("skyarch-shell: the lock screen keeps its look: {e}");
            self.0.works.set(false);
            return;
        }
        let look = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(Err(e)) = done.recv().await {
                eprintln!("skyarch-shell: the lock screen keeps its look: {e}");
            }
            look.0.works.set(false);
            if look.0.again.replace(false) {
                look.changed();
            }
        });
    }

    fn wanted(&self, displays: Vec<Display>) -> Wanted {
        let inner = &self.0;
        let interface = inner.interface.as_ref();
        // As the login screen has it (login_look.rs).
        let dark = interface.is_none_or(|it| it.string(SCHEME) != "prefer-light");
        let text = interface.map_or(1.0, |it| it.double(SCALE));
        let colours = if dark { &DARK } else { &LIGHT };
        let layouts = layouts(&inner.display);
        let displays = displays
            .into_iter()
            .filter_map(|display| {
                let parts = parts(&inner.display, &display, colours, text, &layouts)?;
                Some((display, parts))
            })
            .collect();
        Wanted {
            displays,
            dark,
            text,
            person: person(),
            place: skyarch_wallpaper::find_place(&inner.city.borrow()),
        }
    }
}

/// The displays as Hyprland has them. GTK doesn't know the scale of one that is turned.
fn displays() -> Result<Vec<Display>, String> {
    let monitors = skyarch_hypr::Instance::find().and_then(|it| it.monitors());
    let shown = monitors.map_err(|e| e.to_string())?.into_iter();
    Ok(shown
        .filter(|monitor| {
            // A name goes into the configuration and a file's name.
            let plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
            let there = monitor.width > 0 && monitor.height > 0 && monitor.scale > 0.0;
            there && !monitor.disabled && monitor.name.chars().all(plain)
        })
        .map(|monitor| {
            let (width, height) = (f64::from(monitor.width), f64::from(monitor.height));
            // The odd ones stand on their side.
            let (width, height) = match monitor.transform % 2 {
                0 => (width, height),
                _ => (height, width),
            };
            // Hyprland says a scale with two digits only; it is always a multiple of a 120th.
            let scale = (monitor.scale * 120.0).round() / 120.0;
            Display {
                name: monitor.name,
                size: ((width / scale).round(), (height / scale).round()),
                scale,
            }
        })
        .collect())
}

/// What the person is called, as on the login screen: their full name, or the short one.
fn person() -> String {
    let full = glib::real_name().to_string_lossy().into_owned();
    let full = full.split(',').next().unwrap_or_default().trim();
    if full.is_empty() || full == "Unknown" {
        glib::user_name().to_string_lossy().into_owned()
    } else {
        full.to_owned()
    }
}

/// Every layout of the keyboard by its name, as hyprlock and the login screen show it: "English (US)".
fn layouts(display: &gdk::Display) -> Vec<String> {
    let keyboard = display.default_seat().and_then(|seat| seat.keyboard());
    keyboard
        .filter(|keyboard| keyboard.find_property(NAMES).is_some())
        .map(|keyboard| keyboard.property::<Vec<String>>(NAMES))
        .unwrap_or_default()
}

// What GTK draws: icons and words, small and quickly done.

fn parts(
    of: &gdk::Display,
    display: &Display,
    colours: &Colours,
    text: f64,
    layouts: &[String],
) -> Option<Parts> {
    let scale = display.scale;
    let words = |size: f64, weight: pango::Weight, words: &str| {
        let context = gtk::Label::new(None).pango_context();
        let layout = pango::Layout::new(&context);
        let mut font = pango::FontDescription::from_string("Inter");
        font.set_weight(weight);
        font.set_absolute_size(points(size, text) * scale * f64::from(pango::SCALE));
        layout.set_font_description(Some(&font));
        layout.set_text(words);
        layout
    };
    let icon = |name: &str, size: f64, colour: &gdk::RGBA| {
        let theme = gtk::IconTheme::for_display(of);
        let side = size * scale;
        let icon = theme.lookup_icon(
            name,
            &[],
            side.ceil() as i32,
            1,
            gtk::TextDirection::Ltr,
            gtk::IconLookupFlags::PRELOAD,
        );
        let snapshot = gtk::Snapshot::new();
        icon.snapshot_symbolic(&snapshot, side, side, &[*colour; 4]);
        snapshot.to_node()
    };
    let small = |size: (f64, f64), draw: &dyn Fn(&Context) -> Option<()>| {
        let size = (size.0.ceil() as i32, size.1.ceil() as i32);
        let mut surface = ImageSurface::create(Format::ARgb32, size.0, size.1).ok()?;
        draw(&Context::new(&surface).ok()?)?;
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().ok()?;
        Some(Small {
            size,
            rgba: straight(&data, stride, size),
        })
    };
    let one = |name: &str, size: f64, colour: &str| {
        let node = icon(name, size, &rgba(colour)?)?;
        let side = size * scale;
        small((side, side), &|cr| {
            node.draw(cr);
            Some(())
        })
    };

    let note = words(10.5, pango::Weight::Medium, CAPS);
    let (_, extents) = note.pixel_extents();
    let (side, gap) = (ICON * scale, 7.0 * scale);
    let (wide, high) = (
        side + gap + f64::from(extents.width()),
        side.max(f64::from(extents.height())),
    );
    // With an edge, so that nothing of what is under it looks out.
    let edge = 2.0;
    let caps = small((wide + 2.0 * edge, high + 2.0 * edge), &|cr| {
        let black = gdk::RGBA::BLACK;
        let sea = rgba(colours.sea)?;
        cr.set_source_rgb(sea.red().into(), sea.green().into(), sea.blue().into());
        cr.paint().ok()?;
        // The words and the arrow first by themselves, then out of the sea.
        cr.push_group();
        cr.translate(edge, edge + (high - side) / 2.0);
        icon("lucide-arrow-big-up-symbolic", ICON, &black)?.draw(cr);
        cr.translate(side + gap, (side - f64::from(extents.height())) / 2.0);
        let snapshot = gtk::Snapshot::new();
        snapshot.append_layout(&note, &black);
        snapshot.to_node()?.draw(cr);
        cr.pop_group_to_source().ok()?;
        cr.identity_matrix();
        cr.set_operator(gtk::cairo::Operator::DestOut);
        cr.paint().ok()
    })?;
    let wide = |words: pango::Layout| f64::from(words.pixel_extents().1.width());
    let layout = layouts
        .iter()
        .map(|name| wide(words(10.5, pango::Weight::Medium, name)))
        .reduce(f64::max);
    Some(Parts {
        arrow: one("lucide-arrow-right-symbolic", ICON, colours.quiet)?,
        keyboard: one("lucide-keyboard-symbolic", CORNER_ICON, colours.ink)?,
        caps,
        asks: wide(words(12.0, pango::Weight::Normal, ASKS)),
        layout,
    })
}

fn rgba(colour: &str) -> Option<gdk::RGBA> {
    gdk::RGBA::parse(format!("#{colour}")).ok()
}

/// Cairo's pixels, multiplied with their opacity and in the processor's order, as a PNG has them.
fn straight(data: &[u8], stride: usize, (width, height): (i32, i32)) -> Vec<u8> {
    let (width, height) = (width as usize, height as usize);
    let rows = data.chunks(stride).take(height);
    rows.flat_map(|row| row[..width * 4].as_chunks::<4>().0)
        .flat_map(|pixel| {
            let pixel = u32::from_ne_bytes(*pixel);
            let [a, r, g, b] = pixel.to_be_bytes();
            let own = |c: u8| match a {
                0 => 0,
                a => ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
            };
            [own(r), own(g), own(b), a]
        })
        .collect()
}

/// A size of the stylesheet's in the desktop's pixels: `pt` goes with the person's text size.
fn points(size: f64, text: f64) -> f64 {
    size * 96.0 / 72.0 * text
}

/// How high GTK makes a line of text of a size in pixels.
fn line(size: f64) -> f64 {
    ((ASCENT + DESCENT) * size).ceil().max(1.0)
}

// The files. Not on GTK's thread.

/// Draws and writes everything: each file whole under another name first, and the configuration last. The pictures the
/// configuration names until then stay as they are, for a hyprlock that starts right now.
fn write(folder: &Path, wanted: &Wanted) -> io::Result<()> {
    if folder.join(CRASHED).exists() {
        return Ok(());
    }
    match DirBuilder::new().mode(0o700).create(folder) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let before = fs::read_to_string(folder.join(LOOK)).unwrap_or_default();
    let round = if before.starts_with(&heading("a")) {
        "b"
    } else {
        "a"
    };
    let mut look = heading(round);
    for (display, parts) in &wanted.displays {
        let file = |what: &str| folder.join(format!("{}-{what}-{round}.png", display.name));
        let sky = file("sky");
        let (size, pixels) = draw_sky(display, wanted)?;
        save(&sky, size, png::ColorType::Rgb, &pixels)?;
        let small = [
            ("arrow", &parts.arrow),
            ("keyboard", &parts.keyboard),
            ("caps", &parts.caps),
        ];
        for (what, picture) in small {
            save(
                &file(what),
                picture.size,
                png::ColorType::Rgba,
                &picture.rgba,
            )?;
        }
        look += &configuration(display, parts, wanted, &|what| {
            file(what).display().to_string()
        });
    }
    // Once more: it may have crashed meanwhile.
    if folder.join(CRASHED).exists() {
        return Ok(());
    }
    let new = folder.join(format!("{LOOK}.new"));
    fs::write(&new, look)?;
    fs::rename(new, folder.join(LOOK))
}

fn heading(round: &str) -> String {
    format!("# Written by skyarch-shell for the lock screen, round {round}.\n")
}

fn save(file: &Path, size: (i32, i32), kind: png::ColorType, pixels: &[u8]) -> io::Result<()> {
    let new = file.with_extension("png.new");
    let mut encoder = png::Encoder::new(
        BufWriter::new(File::create(&new)?),
        size.0 as u32,
        size.1 as u32,
    );
    encoder.set_color(kind);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    fs::rename(new, file)
}

/// The top of the name, and all below it, as the login screen's `column_top`.
fn column(height: f64, text: f64) -> f64 {
    let high = line(points(16.5, text)) + GAP + FIELD + GAP + line(points(10.5, text));
    (height * NAME).floor().min(height - high - 12.0).max(0.0)
}

fn draw_sky(display: &Display, wanted: &Wanted) -> io::Result<((i32, i32), Vec<u8>)> {
    let failed = |e: gtk::cairo::Error| io::Error::other(e.to_string());
    let (width, height) = display.pixels();
    let size = (width as i32, height as i32);
    let mut surface = ImageSurface::create(Format::Rgb24, size.0, size.1).map_err(failed)?;
    {
        let cr = Context::new(&surface).map_err(failed)?;
        let palette = if wanted.dark {
            &skyarch_wallpaper::DARK
        } else {
            &skyarch_wallpaper::LIGHT
        };
        // The sun's reflection makes room for the name.
        let top = column(display.size.1, wanted.text) / display.size.1;
        let lines = ((top - HORIZON) / LINE - 0.8).max(0.0) as usize;
        let now = skyarch_sky::julian_day(SystemTime::now());
        skyarch_wallpaper::draw(&cr, (width, height), palette, &wanted.place, now, lines);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface
        .data()
        .map_err(|e| io::Error::other(e.to_string()))?;
    let rows = data.chunks(stride).take(size.1 as usize);
    let pixels = rows
        .flat_map(|row| row[..size.0 as usize * 4].as_chunks::<4>().0)
        .flat_map(|pixel| {
            let [_, r, g, b] = u32::from_ne_bytes(*pixel).to_be_bytes();
            [r, g, b]
        })
        .collect();
    Ok((size, pixels))
}

/// Text for Pango's markup within hyprlock's configuration: everything special in it as a number, the `#` twice as it
/// begins a comment there.
fn plain(text: &str) -> String {
    let mut plain = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if c.is_alphanumeric() || c == ' ' {
            plain.push(c);
        } else {
            let _ = write!(plain, "&##{};", u32::from(c));
        }
    }
    plain
}

/// One of hyprlock's widgets.
fn widget(out: &mut String, kind: &str, display: &Display, values: &[(&str, String)]) {
    let _ = writeln!(out, "{kind} {{\n  monitor = {}", display.name);
    let (width, height) = display.pixels();
    for (key, value) in values {
        // As shares of the display's size: should it have another one before the next drawing, or while the screen
        // is locked, nothing lies outside.
        let share = |side: &str, whole: f64| side.parse::<f64>().map(|at| at / whole * 100.0);
        let place = value.split_once(", ").filter(|_| *key == "position");
        let place = place.and_then(|(x, y)| Some((share(x, width).ok()?, share(y, height).ok()?)));
        let _ = match place {
            Some((x, y)) => writeln!(out, "  {key} = {x:.4}%, {y:.4}%"),
            None => writeln!(out, "  {key} = {value}"),
        };
    }
    out.push_str("}\n");
}

/// The widgets of one display, in its own pixels. skyarchd knows them by their keys, and asks the person about a file
/// with others (its startup.rs, `is_lock_look`). `file` says where a picture is.
fn configuration(
    display: &Display,
    parts: &Parts,
    wanted: &Wanted,
    file: &dyn Fn(&str) -> String,
) -> String {
    let colours = if wanted.dark { &DARK } else { &LIGHT };
    let (scale, text) = (display.scale, wanted.text);
    let (width, height) = display.size;
    let (pixels, _) = display.pixels();
    let own = |size: f64| (size * scale).round() as i64;
    let whole = |colour: &str| format!("rgb({})", colour.to_lowercase());
    let part = |colour: &str| format!("rgba({})", colour.to_lowercase());
    let nothing = || "rgba(00000000)".to_owned();
    // Words of a size in the desktop's pixels. Markup, as hyprlock's own sizes are whole points.
    let words = |size: f64, weight: u32, more: &str, words: &str| {
        let size = (size * scale * 0.75 * 1024.0).round();
        format!("<span font_family='Inter' weight='{weight}' size='{size}'{more}>{words}</span>")
    };
    let mut out = String::new();
    let look = &mut out;

    widget(
        look,
        "background",
        display,
        &[
            ("path", file("sky")),
            ("color", whole(colours.ground)),
            ("zindex", "-10".into()),
        ],
    );

    // A label in the middle, its top at `top`.
    let label = |look: &mut String, top: f64, colour: &str, words: String| {
        widget(
            look,
            "label",
            display,
            &[
                ("text", words),
                ("color", whole(colour)),
                ("position", format!("0, -{}", own(top))),
                ("halign", "center".into()),
                ("valign", "top".into()),
            ],
        );
    };
    let digits = (height * DIGITS).min(width * 0.2);
    let top = (height * TIME).floor();
    // The login screen's line is as high as the digits' size, and what Inter takes more is cut off half above.
    let above = (ASCENT + DESCENT - 1.0) * digits / 2.0;
    let apart = -0.03 * points(10.5, text) * scale * 1024.0;
    let more = format!(" letter_spacing='{apart:.0}' font_features='tnum'");
    label(
        look,
        top - above,
        colours.ink,
        words(digits, 600, &more, "$TIME"),
    );
    // hyprlock has no word for the date. `date` is asked once a minute, apart from what draws.
    let date = words(points(15.0, text), 500, "", "%A, %-d %B").replace('\'', "\"");
    label(
        look,
        top + digits.ceil() + GAP,
        colours.quiet,
        format!("cmd[update:60000] date +'{date}'"),
    );
    let name = column(height, text);
    label(
        look,
        name,
        colours.ink,
        words(points(16.5, text), 600, "", &plain(&wanted.person)),
    );

    // The field. hyprlock's has one line around it and its words in the middle, so it takes several, one over the
    // other: each knows by itself whether something was typed, checked or wrong.
    let field = name + line(points(16.5, text)) + GAP;
    let left = ((pixels - (WIDTH * scale).round()) / 2.0).round() as i64;
    let border = own(1.0).max(1);
    let (box_width, box_height) = (own(WIDTH), own(FIELD));
    let fields = |look: &mut String, values: &[(&str, String)]| {
        let all = [
            ("fade_on_empty", "false".to_owned()),
            ("placeholder_text", "<span> </span>".into()),
            ("fail_text", "<span> </span>".into()),
            ("inner_color", nothing()),
            ("outer_color", nothing()),
            ("check_color", nothing()),
            ("fail_color", nothing()),
            ("capslock_color", nothing()),
            ("outline_thickness", "0".into()),
            ("valign", "top".into()),
        ];
        let unset = |(key, _): &&(&str, String)| values.iter().all(|(own, _)| own != key);
        let mut whole: Vec<_> = all.iter().filter(unset).cloned().collect();
        whole.extend_from_slice(values);
        widget(look, "input-field", display, &whole);
    };
    // The glow around it, the box, what is typed, and the words where nothing is.
    fields(
        look,
        &[
            ("size", format!("{box_width}, {box_height}")),
            ("position", format!("{left}, -{}", own(field))),
            ("halign", "left".into()),
            ("rounding", own(10.0).to_string()),
            ("outline_thickness", own(3.0).max(1).to_string()),
            ("outer_color", part(colours.glow)),
            ("check_color", part(colours.glow)),
            ("capslock_color", part(colours.glow)),
            ("fail_color", part(&format!("{}4D", colours.wrong))),
            // It has no dots, but hyprlock's other way to hide them colours a piece of the line at each key.
            ("font_color", nothing()),
            ("zindex", "1".into()),
        ],
    );
    fields(
        look,
        &[
            (
                "size",
                format!("{}, {}", box_width - 2 * border, box_height - 2 * border),
            ),
            (
                "position",
                format!("{}, -{}", left + border, own(field) + border),
            ),
            ("halign", "left".into()),
            ("rounding", (own(10.0) - border).to_string()),
            ("outline_thickness", border.to_string()),
            ("inner_color", part(colours.on_glass)),
            ("outer_color", whole(colours.ring)),
            ("check_color", whole(colours.ring)),
            ("capslock_color", whole(colours.ring)),
            ("fail_color", whole(colours.wrong)),
            ("font_color", nothing()),
            ("zindex", "2".into()),
        ],
    );
    let size = points(12.0, text);
    let dot = line(size) * scale;
    // hyprlock leaves as much room before the first as above it.
    let before = (box_height as f64 - dot) / 2.0;
    let room = WIDTH - 15.0 - 8.0 - 34.0 - 7.0;
    fields(
        look,
        &[
            (
                "size",
                format!("{}, {box_height}", (room * scale + 2.0 * before).round()),
            ),
            (
                "position",
                format!(
                    "{}, -{}",
                    left + (15.0 * scale - before).round() as i64,
                    own(field)
                ),
            ),
            ("halign", "left".into()),
            ("font_color", whole(colours.ink)),
            ("dots_text_format", words(size, 400, "", "●")),
            ("dots_center", "false".into()),
            ("dots_spacing", "0".into()),
            ("dots_rounding", "0".into()),
            ("zindex", "3".into()),
        ],
    );
    // hyprlock makes a field as wide as its words and its height, if it isn't already. So they begin half its height
    // after its left end, whatever they are. It has the width from the start: hyprlock may draw it only once.
    let asks = words(size, 400, "", ASKS);
    fields(
        look,
        &[
            (
                "size",
                format!("{}, {box_height}", parts.asks as i64 + box_height),
            ),
            (
                "position",
                format!("{}, -{}", left + own(15.0) - box_height / 2, own(field)),
            ),
            ("halign", "left".into()),
            ("font_color", whole(colours.quiet)),
            ("placeholder_text", asks.clone()),
            ("fail_text", asks),
            ("check_text", words(size, 400, "", "Checking…")),
            ("hide_input", "true".into()),
            ("zindex", "3".into()),
        ],
    );
    let image = |look: &mut String, what: &str, small: &Small, left: i64, top: i64, over: u32| {
        widget(
            look,
            "image",
            display,
            &[
                ("path", file(what)),
                ("size", small.size.0.min(small.size.1).to_string()),
                ("border_size", "0".into()),
                ("rounding", "0".into()),
                ("position", format!("{left}, -{top}")),
                ("halign", "left".into()),
                ("valign", "top".into()),
                ("zindex", over.to_string()),
            ],
        );
    };
    let arrow = left + own(WIDTH - 7.0 - 34.0 + (34.0 - ICON) / 2.0);
    let middle = field + FIELD / 2.0;
    image(
        look,
        "arrow",
        &parts.arrow,
        arrow,
        own(middle - ICON / 2.0),
        3,
    );

    // The line below. hyprlock has no words for Caps Lock, only a colour for a field: that one lies under a sheet of
    // sea, which the words are cut out of. What PAM says lies over both.
    let note = field + FIELD + GAP;
    let note_middle = (note + line(points(10.5, text)) / 2.0) * scale;
    let (wide, high) = (i64::from(parts.caps.size.0), i64::from(parts.caps.size.1));
    let sheet = (
        ((pixels - wide as f64) / 2.0).round() as i64,
        (note_middle - high as f64 / 2.0).round() as i64,
    );
    fields(
        look,
        &[
            ("size", format!("{}, {}", wide - 2, high - 2)),
            ("position", format!("{}, -{}", sheet.0 + 1, sheet.1 + 1)),
            ("halign", "left".into()),
            ("rounding", "0".into()),
            ("inner_color", whole(colours.sea)),
            ("check_color", whole(colours.sea)),
            ("fail_color", whole(colours.sea)),
            ("capslock_color", whole(colours.warn)),
            ("hide_input", "true".into()),
            ("zindex", "1".into()),
        ],
    );
    image(look, "caps", &parts.caps, sheet.0, sheet.1, 2);
    let tall = own(FIELD);
    fields(
        look,
        &[
            ("size", format!("{}, {tall}", (pixels * 0.9).round())),
            (
                "position",
                format!("0, -{}", (note_middle - tall as f64 / 2.0).round()),
            ),
            ("halign", "center".into()),
            ("font_color", whole(colours.wrong)),
            ("fail_text", words(points(10.5, text), 500, "", "$PAMFAIL")),
            ("hide_input", "true".into()),
            ("zindex", "3".into()),
        ],
    );

    // The keyboard's layout, left of where the login screen has accessibility and power.
    if let Some(widest) = parts.layout {
        let tall = 36.0_f64.max(line(points(10.5, text)) + 2.0);
        let wide = widest + (2.0 + 2.0 * 9.0 + CORNER_ICON + 8.0) * scale;
        let left = ((width - 24.0 - 2.0 * (38.0 + 8.0)) * scale - wide).round() as i64;
        let top = height - 22.0 - tall;
        widget(
            look,
            "shape",
            display,
            &[
                (
                    "size",
                    format!(
                        "{}, {}",
                        wide.round() as i64 - 2 * border,
                        own(tall) - 2 * border
                    ),
                ),
                ("position", format!("{left}, -{}", own(top))),
                ("halign", "left".into()),
                ("valign", "top".into()),
                ("rounding", (own(9.0) - border).to_string()),
                ("color", part(colours.on_glass)),
                ("border_size", border.to_string()),
                ("border_color", part(colours.line)),
                ("zindex", "1".into()),
            ],
        );
        let icon = left + own(10.0);
        image(
            look,
            "keyboard",
            &parts.keyboard,
            icon,
            own(top + (tall - CORNER_ICON) / 2.0),
            2,
        );
        widget(
            look,
            "label",
            display,
            &[
                ("text", words(points(10.5, text), 500, "", "$LAYOUT")),
                ("color", whole(colours.ink)),
                (
                    "position",
                    format!(
                        "{}, -{}",
                        icon + own(CORNER_ICON + 8.0),
                        own(top + (tall - line(points(10.5, text))) / 2.0)
                    ),
                ),
                ("halign", "left".into()),
                ("valign", "top".into()),
                ("zindex", "2".into()),
            ],
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(dark: bool) -> Wanted {
        let small = |width, height| Small {
            size: (width, height),
            rgba: vec![0; (width * height * 4) as usize],
        };
        let one = Display {
            name: "eDP-1".into(),
            size: (320.0, 200.0),
            scale: 1.6,
        };
        let parts = Parts {
            arrow: small(26, 26),
            keyboard: small(29, 29),
            caps: small(200, 30),
            asks: 110.0,
            layout: Some(120.0),
        };
        Wanted {
            displays: vec![(one, parts)],
            dark,
            text: 1.0,
            person: "Zoë <O'Hara> #1 $TIME".into(),
            place: Place::new("London", 51.51, -0.13),
        }
    }

    /// What one of the two says, the other has to.
    #[test]
    fn it_has_the_login_screens_measures_and_colours() {
        let form = include_str!("../../skyarch-greeter/src/form.rs");
        for line in [
            "const HORIZON: f64 = 640.0 / 1080.0;",
            "const LINE: f64 = 30.0 / 1080.0;",
            "const TIME: f64 = 0.15;",
            "const DIGITS: f64 = 0.13;",
            "const NAME: f64 = 0.715;",
            "const WIDTH: i32 = 340;",
            "const PASSWORD: &str = \"Password\";",
            "\"Caps Lock is on\"",
            "\"Checking…\"",
            "\"%A, %-e %B\"",
        ] {
            assert!(form.contains(line), "{line}");
        }
        assert_eq!((TIME, DIGITS, NAME, WIDTH), (0.15, 0.13, 0.715, 340.0));
        assert_eq!((HORIZON, LINE), (640.0 / 1080.0, 30.0 / 1080.0));

        let style = include_str!("../../skyarch-greeter/src/style.css");
        let (light, dark) = style
            .split_once("@media (prefers-color-scheme: dark)")
            .unwrap();
        for (style, colours) in [(light, &LIGHT), (dark, &DARK)] {
            for (name, colour) in [
                ("quiet", colours.quiet),
                ("warn", colours.warn),
                ("wrong", colours.wrong),
            ] {
                assert!(style.contains(&format!("--{name}: #{colour};")), "{name}");
            }
            for (name, colour) in [("line", colours.line), ("on-glass", colours.on_glass)] {
                let channel = |at: usize| u8::from_str_radix(&colour[at..at + 2], 16).unwrap();
                let alpha = f64::from(channel(6)) / 255.0;
                let (r, g, b) = (channel(0), channel(2), channel(4));
                let css = format!("--{name}: rgba({r}, {g}, {b}, {alpha:.2});");
                assert!(style.contains(&css), "{css}");
            }
        }
        for line in ["min-height: 46px;", "border-radius: 10px;", "0 0 0 3px"] {
            assert!(style.contains(line), "{line}");
        }
    }

    #[test]
    fn a_name_is_only_text() {
        assert_eq!(plain("Zoë B"), "Zoë B");
        assert_eq!(plain("a#<$'\n}"), "a&##35;&##60;&##36;&##39;&##125;");
    }

    #[test]
    fn the_files_are_written_whole_and_the_ones_in_use_stay() {
        let folder = std::env::temp_dir().join(format!("skyarch-lock-look-{}", std::process::id()));
        let look = || fs::read_to_string(folder.join(LOOK)).unwrap();
        write(&folder, &wanted(true)).unwrap();
        let first = look();
        assert!(first.contains("eDP-1-sky-a.png") && !first.contains("-b.png"));
        assert!(first.contains("rgb(0c1638)"));
        // skyarchd asks about any other key.
        let known = include_str!("../../skyarchd/src/startup.rs");
        for (key, _) in first.lines().filter_map(|line| line.split_once(" = ")) {
            assert!(known.contains(&format!("\"{}\"", key.trim())), "{key}");
        }
        // What the name says is nothing to hyprlock.
        assert_eq!(first.matches("$TIME").count(), 1);
        let before = fs::read(folder.join("eDP-1-sky-a.png")).unwrap();
        write(&folder, &wanted(false)).unwrap();
        assert!(look().contains("eDP-1-sky-b.png") && look().contains("rgb(c8d6f0)"));
        assert_eq!(fs::read(folder.join("eDP-1-sky-a.png")).unwrap(), before);
        let info = png::Decoder::new(io::BufReader::new(
            File::open(folder.join("eDP-1-sky-b.png")).unwrap(),
        ));
        let info = info.read_info().unwrap();
        assert_eq!(info.info().size(), (512, 320));
        write(&folder, &wanted(true)).unwrap();
        assert_eq!(look(), first);
        let left = fs::read_dir(&folder).unwrap().flatten();
        assert!(
            left.map(|file| file.file_name())
                .all(|name| !name.to_string_lossy().ends_with(".new"))
        );

        // hyprlock crashed with it.
        fs::rename(folder.join(LOOK), folder.join(CRASHED)).unwrap();
        write(&folder, &wanted(true)).unwrap();
        assert!(!folder.join(LOOK).exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Straight colours, whatever they were multiplied with.
    #[test]
    fn a_small_picture_keeps_its_colours() {
        let pixels: Vec<u8> = [0x8000_4080_u32, 0, 0xff01_0203]
            .iter()
            .flat_map(|pixel| pixel.to_ne_bytes())
            .collect();
        assert_eq!(
            straight(&pixels, 12, (3, 1)),
            [0, 128, 255, 128, 0, 0, 0, 0, 1, 2, 3, 255]
        );
    }
}
