//! skyarch's look and its controls, for every window skyarch draws: the shell's setup,
//! the settings, onboarding. GTK 4's own widgets, dressed after shadcn/ui, so that the keyboard and
//! the accessibility tree work as they do in any GTK app; a widget of our own only where GTK has
//! none (tabs with icons, a sidebar, toasts).
//!
//! ```no_run
//! use gtk::prelude::*;
//! use skyarch_ui as ui;
//! use ui::{Row, Tone, Variant};
//!
//! let app = gtk::Application::new(Some("ai.skyarch.Example"), Default::default());
//! // Once, before the first window. The string is the application's own stylesheet, over the kit's.
//! app.connect_startup(|_| {
//!     ui::Theme::install("");
//! });
//! app.connect_activate(|app| {
//!     let page = ui::column();
//!     page.append(&ui::page_title("Example"));
//!     let list = ui::list();
//!     let on = ui::switch();
//!     list.append(Row::new("Bluetooth", "Off").with(&on).root());
//!     page.append(&list);
//!     let save = ui::button("Save", Variant::Solid);
//!     page.append(&save);
//!     let toasts = ui::Toasts::new(&ui::scrolled(&page));
//!     let window = ui::window(app, "Example", (720, 560));
//!     window.set_child(Some(toasts.root()));
//!     save.connect_clicked(move |_| toasts.show("Saved.", Tone::Good));
//!     window.present();
//! });
//! ```
//!
//! What goes where: a page is a [`column`] in [`scrolled`], with [`page_title`] or a [`heading`]
//! over each [`list`] of [`Row`]s; a form is a [`card`] of [`Field`]s; pages are behind [`Tabs`] or
//! a [`Sidebar`], or one after the other under [`Steps`]; what came of an action is a toast, what stays true a [`notice`].
//!
//! Every control without words of its own takes a name for the accessibility tree (`spoken`):
//! the system agent, like a screen reader, finds it by that. A field for a secret is [`password`],
//! which has the password role: the agent types there only after the person's own card says so.
//!
//! `cargo run -p skyarch-ui --example gallery` shows everything, dark and light.

mod accent;
mod at_most;
mod button;
mod combo;
mod dialog;
mod download;
mod field;
mod find;
mod fold;
pub mod picture;
mod pieces;
mod pointer;
mod ring;
mod row;
mod select;
mod sidebar;
mod sign_in;
mod steps;
mod tabs;
mod theme;
mod toast;
mod toggle;
mod turning;

use gtk::glib;
use gtk::prelude::*;

pub use accent::Accent;
pub use at_most::at_most;
pub use button::{
    Size, Variant, button, button_with_icon, confirm_button, dress, icon_button, set_busy,
};
pub use dialog::{Dialog, ask, confirm};
pub use download::{DownloadRow, Got, Wanted};
pub use field::{Field, calendar, input, password, search, spin};
pub use fold::{Fold, fold};
pub use pieces::{
    Tone, actions, badge, card, clear, code, column, detail, heading, key, list, meter, muted,
    nothing, notice, notice_with_words, page_title, pages, progress, scrolled, separator, skeleton,
    spinner, texts, title, window,
};
pub use ring::Ring;
pub use row::{Row, opener};
pub use select::{Select, dress_dropdown, open_at_chosen};
pub use sidebar::Sidebar;
pub use sign_in::SignInCard;
pub use steps::Steps;
pub use tabs::Tabs;
pub use theme::Theme;
pub use toast::Toasts;
pub use toggle::{RadioCards, checkbox, leave_wheel, slider, switch};
pub use turning::{STEP, moves, steps_on, turning};

/// One of the kit's icons (`data/icons`: Lucide's, `lucide-<name>-symbolic`, the agents' logos,
/// `agent-<id>`, and the skyarch mark, `skyarch`) or of the desktop's theme, drawn in the text's
/// colour and left out of what AT-SPI reads: the button or row around it carries the words.
pub fn icon(name: &str) -> gtk::Image {
    glib::Object::builder()
        .property("icon-name", name)
        .property("accessible-role", gtk::AccessibleRole::Presentation)
        .build()
}

/// How large the person wants text, 1 for the usual size: for what is measured in pixels and has to
/// make room for it. The stylesheets' own text sizes are in `pt`, which GTK scales by this.
pub fn text_scale() -> f64 {
    let dpi = gtk::Settings::default().map_or(0, |settings| settings.gtk_xft_dpi());
    scale(dpi)
}

/// Of GTK's `gtk-xft-dpi`, in 1024ths of a dot per inch: 96 for the usual size, less than 0 when it
/// isn't known.
fn scale(dpi: i32) -> f64 {
    match dpi {
        1.. => f64::from(dpi) / 1024.0 / 96.0,
        _ => 1.0,
    }
}

/// The accessible name of a control that has no words of its own.
pub fn speak(control: &impl IsA<gtk::Accessible>, spoken: &str) {
    control.update_property(&[gtk::accessible::Property::Label(spoken)]);
}

#[cfg(test)]
mod tests {
    use super::scale;

    #[test]
    fn text_is_as_large_as_the_setting_says() {
        assert_eq!(scale(96 * 1024), 1.0);
        assert_eq!(scale(144 * 1024), 1.5);
        assert_eq!(scale(-1), 1.0);
    }

    #[test]
    fn text_sizes_grow_with_the_setting() {
        // In px they wouldn't.
        let fixed = |line: &&str| line.contains("font-size") && line.contains("px");
        assert_eq!(include_str!("ui.css").lines().find(fixed), None);
    }
}
