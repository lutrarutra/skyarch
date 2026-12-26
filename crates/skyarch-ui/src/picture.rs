//! Pictures of widgets, for the galleries (`examples/gallery.rs`, the shell's and the settings'):
//! any display will do, such as `gtk4-broadwayd :5` with `GDK_BACKEND=broadway
//! BROADWAY_DISPLAY=:5`. They panic where a picture can't be made.

use std::path::Path;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Orientation, gdk, glib, graphene, gsk};

/// Sets the text size to that of `GALLERY_TEXT`, in percent as in the settings (`GALLERY_TEXT=150`),
/// if there is one. Before the first window.
pub fn set_text_size() {
    let Ok(percent) = std::env::var("GALLERY_TEXT") else {
        return;
    };
    let percent: i32 = percent.parse().expect("GALLERY_TEXT, a number of percent");
    let settings = gtk::Settings::default().expect("a display");
    settings.set_gtk_xft_dpi(96 * 1024 * percent / 100);
}

/// Lets GTK lay out and draw for a moment.
pub fn settle() {
    wait(700);
}

pub fn wait(millis: u64) {
    let main_loop = glib::MainLoop::new(None, false);
    let ends = main_loop.clone();
    glib::timeout_add_local_once(Duration::from_millis(millis), move || ends.quit());
    main_loop.run();
}

/// Lays `widget` out again at its size, as the next frames would: a display nobody looks at draws
/// only the first, and a bar that comes in, a chat that goes to its end or a tab that loses its
/// name each take another. It gets as wide and high as it needs to be, and no smaller.
pub fn lay_out(widget: &impl IsA<gtk::Widget>) {
    let bounds = widget.compute_bounds(widget).expect("its box");
    let mut width = bounds.width() as i32 + widget.margin_start() + widget.margin_end();
    let height = bounds.height() as i32 + widget.margin_top() + widget.margin_bottom();
    // Each time anew: another text size may take until a later one to reach all that is in it.
    let mut allocate = |height: i32| {
        width = width.max(widget.measure(Orientation::Horizontal, -1).0);
        let height = height.max(widget.measure(Orientation::Vertical, width).0);
        widget.allocate(width, height, -1, None);
        height
    };
    let mut height = height;
    for _ in 0..4 {
        height = allocate(height);
        wait(60);
    }
    allocate(height);
}

/// Draws `widget` as it is laid out to `name-1.png`, `name-2.png`… in `folder`, each at most
/// `SLICE` high, on the colour behind the shell's glass.
pub fn draw(widget: &impl IsA<gtk::Widget>, scheme: &str, folder: &Path, name: &str) {
    const SLICE: f32 = 1400.0;
    let bounds = widget.compute_bounds(widget).expect("its box");
    let (width, height) = (bounds.width(), bounds.height());
    assert!(width > 0.0 && height > 0.0, "{name} isn't laid out");
    let snapshot = gtk::Snapshot::new();
    let behind = if scheme == "dark" {
        gdk::RGBA::new(0.1, 0.1, 0.11, 1.0)
    } else {
        gdk::RGBA::WHITE
    };
    snapshot.append_color(&behind, &graphene::Rect::new(0.0, 0.0, width, height));
    // By its parent: a `WidgetPaintable` has only what the last frame drew, and nothing once the
    // widget has changed since.
    if let Some(parent) = widget.parent() {
        let corner = graphene::Point::new(bounds.x(), bounds.y());
        let at = widget.compute_point(&parent, &corner).expect("its place");
        snapshot.translate(&graphene::Point::new(-at.x(), -at.y()));
        parent.snapshot_child(widget, &snapshot);
    } else {
        let mut child = widget.first_child();
        while let Some(shown) = child {
            widget.snapshot_child(&shown, &snapshot);
            child = shown.next_sibling();
        }
    }
    let node = snapshot.to_node().expect("something to draw");
    let renderer = gsk::CairoRenderer::new();
    let surface = widget.native().and_then(|native| native.surface());
    renderer.realize(surface.as_ref()).expect("a renderer");
    let mut top = 0.0;
    let mut number = 1;
    while top < height {
        let slice = graphene::Rect::new(0.0, top, width, SLICE.min(height - top));
        let file = folder.join(format!("{name}-{scheme}-{number}.png"));
        renderer
            .render_texture(&node, Some(&slice))
            .save_to_png(&file)
            .expect("the picture");
        top += SLICE;
        number += 1;
    }
    renderer.unrealize();
}

/// The first widget with this CSS `class` in `widget`.
pub fn find(widget: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    if widget.has_css_class(class) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(inside) = child {
        if let Some(found) = find(&inside, class) {
            return Some(found);
        }
        child = inside.next_sibling();
    }
    None
}
