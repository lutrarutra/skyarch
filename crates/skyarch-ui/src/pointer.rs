//! The hand over whatever a click does something to, in every window of the process.
//!
//! GTK keeps the arrow over its buttons, and its stylesheets have no word for the pointer's shape:
//! it is a property of each widget. So this sets it on each as it comes on the screen, those inside
//! GTK's own widgets included, such as the × in a header bar or the lines of an open drop-down.
//! A control that is off needs nothing here: GTK doesn't look for a shape in one, so it has the arrow.

use gtk::glib::subclass::SignalId;
use gtk::glib::translate::IntoGlib;
use gtk::glib::{self, gobject_ffi};
use gtk::prelude::*;

const HAND: &str = "pointer";

/// From now on, for as long as the program runs. After GTK is initialised; again does nothing.
pub fn show_hand() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // A class has its signals once it is loaded.
        let _loaded = glib::Class::<gtk::Widget>::from_type(gtk::Widget::static_type());
        let map = SignalId::lookup("map", gtk::Widget::static_type()).expect("GTK's signal");
        // GLib's way to hear a signal of all objects, which its crate has no safe call for. The
        // alternative is a call at each button of each program, and none for those GTK makes itself.
        // SAFETY: the signal exists and allows hooks, the function is static and takes no data.
        #[allow(unsafe_code)]
        unsafe {
            gobject_ffi::g_signal_add_emission_hook(
                map.into_glib(),
                0,
                Some(mapped),
                std::ptr::null_mut(),
                None,
            );
        }
    });
}

#[allow(unsafe_code)]
unsafe extern "C" fn mapped(
    _: *mut gobject_ffi::GSignalInvocationHint,
    count: std::ffi::c_uint,
    values: *const gobject_ffi::GValue,
    _: glib::ffi::gpointer,
) -> glib::ffi::gboolean {
    if count > 0 {
        // SAFETY: GLib passes `count` values, valid during the call, the first being the widget;
        // `glib::Value` has the layout of a `GValue`.
        let first = unsafe { &*values.cast::<glib::Value>() };
        if let Ok(widget) = first.get::<gtk::Widget>() {
            dress(&widget);
        }
    }
    // It stays.
    glib::ffi::GTRUE
}

fn dress(widget: &gtk::Widget) {
    // GTK gives a field's icons the arrow itself; any other shape was chosen by who made the widget.
    if is_field_button(widget) || (widget.cursor().is_none() && is_clickable(widget)) {
        widget.set_cursor_from_name(Some(HAND));
    }
}

fn is_clickable(widget: &gtk::Widget) -> bool {
    if let Some(row) = widget.downcast_ref::<gtk::ListBoxRow>() {
        return row.is_activatable();
    }
    if widget.is::<gtk::Button>() || widget.is::<gtk::CheckButton>() || widget.is::<gtk::Switch>() {
        return true;
    }
    // Those that GTK has no public type for.
    match widget.type_().name() {
        // An item of a menu.
        "GtkModelButton" => true,
        // A line of a list, where one click chooses it.
        "GtkListItemWidget" => widget
            .parent()
            .and_downcast::<gtk::ListView>()
            .is_some_and(|list| list.is_single_click_activate()),
        _ => widget.has_css_class("day-number"),
    }
}

/// Whether it is the eye in a password's field or the × in a search's.
fn is_field_button(widget: &gtk::Widget) -> bool {
    let Some(field) = widget.parent().filter(|_| widget.is::<gtk::Image>()) else {
        return false;
    };
    // Beside them are the sign for Caps Lock, and a search's magnifying glass, which comes first: a click
    // does nothing to those.
    (field.is::<gtk::PasswordEntry>() && !widget.has_css_class("caps-lock-indicator"))
        || (field.is::<gtk::SearchEntry>() && widget.prev_sibling().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape GTK shows over the middle of `widget`: that of the innermost widget there which has
    /// one, up to the edge of the surface.
    fn shape_over(widget: &impl IsA<gtk::Widget>) -> Option<String> {
        let native = widget.native().expect("on the screen");
        let bounds = widget.compute_bounds(&native).expect("in its window");
        let at = bounds.center();
        let mut under = native.pick(at.x().into(), at.y().into(), gtk::PickFlags::DEFAULT);
        while let Some(this) = under {
            if let Some(cursor) = this.cursor() {
                return cursor.name().map(Into::into);
            }
            under = this
                .parent()
                .filter(|_| this != *native.upcast_ref::<gtk::Widget>());
        }
        None
    }

    fn inside(widget: &gtk::Widget, wanted: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
        if wanted(widget) {
            return Some(widget.clone());
        }
        let mut child = widget.first_child();
        while let Some(this) = child {
            if let Some(found) = inside(&this, wanted) {
                return Some(found);
            }
            child = this.next_sibling();
        }
        None
    }

    /// Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn the_hand_is_over_what_a_click_does_something_to() {
        gtk::init().expect("a display");
        show_hand();
        show_hand();
        let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let button = crate::button("Save", crate::Variant::Solid);
        let off = crate::button("Save", crate::Variant::Solid);
        off.set_sensitive(false);
        let (switch, check) = (crate::switch(), crate::checkbox("Remember"));
        let (text, words) = (crate::input("Name"), gtk::Label::new(Some("Words")));
        let own = gtk::Button::with_label("Its maker chose");
        own.set_cursor_from_name(Some("grab"));
        let (secret, search) = (crate::password("Password"), crate::search("Find"));
        search.set_text("sky");
        let calendar = crate::calendar("Day");
        let choices = crate::dress_dropdown(gtk::DropDown::from_strings(&["One", "Two"]));
        let list = gtk::ListBox::new();
        list.append(&gtk::Label::new(Some("A row")));
        let still = gtk::ListBoxRow::new();
        still.set_child(Some(&gtk::Label::new(Some("Only to read"))));
        still.set_activatable(false);
        list.append(&still);
        for widget in [
            button.upcast_ref::<gtk::Widget>(),
            off.upcast_ref(),
            switch.upcast_ref(),
            check.upcast_ref(),
            text.upcast_ref(),
            words.upcast_ref(),
            own.upcast_ref(),
            secret.upcast_ref(),
            search.upcast_ref(),
            calendar.upcast_ref(),
            choices.upcast_ref(),
            list.upcast_ref(),
        ] {
            page.append(widget);
        }
        let window = gtk::Window::new();
        let bar = gtk::HeaderBar::new();
        window.set_titlebar(Some(&bar));
        window.set_child(Some(&page));
        window.present();
        crate::picture::wait(500);

        let hand = Some(HAND.to_owned());
        let part = |of: &gtk::Widget, wanted: &dyn Fn(&gtk::Widget) -> bool| {
            inside(of, wanted).expect("GTK has it")
        };
        let image = |of: &gtk::Widget| {
            let images = |w: &gtk::Widget| {
                w.is::<gtk::Image>() && w.is_mapped() && w.prev_sibling().is_some()
            };
            part(of, &images)
        };
        let close = part(bar.upcast_ref(), &|w| {
            w.is::<gtk::Button>() && w.has_css_class("close")
        });
        assert_eq!(shape_over(&close), hand, "the window's ×");
        assert_eq!(shape_over(&button), hand);
        assert_eq!(shape_over(&switch), hand);
        assert_eq!(shape_over(&check), hand);
        assert_eq!(shape_over(&choices), hand);
        assert_eq!(shape_over(&image(secret.upcast_ref())), hand, "the eye");
        assert_eq!(shape_over(&image(search.upcast_ref())), hand, "the ×");
        let day = part(calendar.upcast_ref(), &|w| w.has_css_class("day-number"));
        assert_eq!(shape_over(&day), hand);
        assert_eq!(shape_over(&list.row_at_index(0).expect("a row")), hand);

        assert_eq!(shape_over(&still), None);
        assert_eq!(shape_over(&off), None, "a button that is off");
        assert_eq!(shape_over(&words), None);
        assert_eq!(shape_over(&text).as_deref(), Some("text"));
        assert_eq!(shape_over(&search).as_deref(), Some("text"));
        assert_eq!(shape_over(&own).as_deref(), Some("grab"));

        off.set_sensitive(true);
        assert_eq!(shape_over(&off), hand, "on again");

        // The lines of an open list; it is a surface of its own.
        let popover = part(choices.upcast_ref(), &|w| w.is::<gtk::Popover>());
        popover.downcast_ref::<gtk::Popover>().expect("it").popup();
        crate::picture::wait(500);
        let line = part(&popover, &|w| w.type_().name() == "GtkListItemWidget");
        assert_eq!(shape_over(&line), hand);
    }
}
