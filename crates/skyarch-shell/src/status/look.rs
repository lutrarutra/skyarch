//! An entry's icon as GTK draws it: by name, or an app's picture made for the bar's colour.

use gtk::prelude::*;
use gtk::{gdk, glib};
use skyarch_settings::app_icon::AppIcon;
use skyarch_tray::Picture;

use super::entry::Icon;
use crate::tasks::Tasks;

/// Puts `icon` into `image`, `size` pixels large. False if there is none.
pub fn show(image: &gtk::Image, icon: &Icon, size: i32, tasks: &Tasks) -> bool {
    image.set_pixel_size(size);
    match icon {
        Icon::None => return false,
        Icon::Own(name) => image.set_icon_name(Some(name)),
        Icon::App { name, picture, of } => {
            let named = name.as_deref().filter(|name| {
                gdk::Display::default()
                    .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(name))
            });
            match (named, picture) {
                (Some(name), _) => image.set_icon_name(Some(name)),
                (None, Some(picture)) => {
                    let texture = texture(picture, size * image.scale_factor().max(2));
                    image.set_paintable(Some(&texture));
                }
                (None, None) => {
                    let app = tasks.apps().for_window(of).map(AppIcon::of);
                    app.unwrap_or_default().show(image);
                }
            }
        }
    }
    true
}

fn texture(picture: &Picture, side: i32) -> gdk::MemoryTexture {
    let picture = picture.on_bar(crate::is_dark());
    // Made smaller by its means: GTK would skip pixels of a much larger one.
    let side = side.unsigned_abs();
    let picture = match picture.width.max(picture.height) > side {
        true => picture.fitted(side),
        false => picture,
    };
    let row = picture.width as usize * 4;
    gdk::MemoryTexture::new(
        picture.width as i32,
        picture.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(picture.rgba),
        row,
    )
}
