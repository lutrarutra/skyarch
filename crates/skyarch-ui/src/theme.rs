//! The stylesheets on the display, and the desktop settings they follow: dark or light, the accent,
//! less motion.

use gtk::prelude::*;
use gtk::{CssProvider, gdk, gio, glib};

use crate::accent::Accent;

const KIT: &str = include_str!("ui.css");
const MOTION: &str = include_str!("motion.css");

/// Where the desktop keeps the accent; the key is newer (GNOME 47) than the schema.
const INTERFACE: &str = "org.gnome.desktop.interface";
const ACCENT: &str = "accent-color";

/// Since GTK 4.20; an older one keeps the light look.
const SCHEME: &str = "gtk-interface-color-scheme";

/// What of GTK's settings a stylesheet's media queries follow, and since when GTK has them. Only
/// GTK's own theme follows the desktop by itself.
const FOLLOWED: [(&str, &str); 2] = [
    (SCHEME, "prefers-color-scheme"),
    // 4.22.
    ("gtk-interface-reduced-motion", "prefers-reduced-motion"),
];

/// GTK's own input method: dead keys and the compose key.
const OWN_KEYS: &str = "gtk-im-context-simple";

/// The stylesheets of this process.
#[derive(Debug, Clone)]
pub struct Theme {
    accent: CssProvider,
}

impl Theme {
    /// Puts the kit's look and icons, and the application's own stylesheet `css` over it, on the
    /// default display, and the hand over what can be clicked. Once, after GTK is initialised (an
    /// application's `startup`).
    ///
    /// # Panics
    ///
    /// Without a display.
    pub fn install(css: &str) -> Theme {
        gio::resources_register_include!("skyarch-ui.gresource").expect("the icons are built in");
        let display = gdk::Display::default().expect("a display");
        gtk::IconTheme::for_display(&display).add_resource_path("/ai/skyarch/Ui/icons");
        compose_keys(&gtk::Settings::for_display(&display));
        crate::pointer::show_hand();
        let application = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
        let add = |css: &str, priority| {
            let provider = CssProvider::new();
            follow(&provider);
            provider.load_from_string(css);
            gtk::style_context_add_provider_for_display(&display, &provider, priority);
            provider
        };
        add(&format!("{KIT}\n{}", Accent::swatches()), application - 2);
        let accent = add("", application - 1);
        add(css, application);
        add(MOTION, application + 1);
        let theme = Theme { accent };
        theme.follow_accent();
        theme
    }

    /// Shows everything `dark` or `light` whatever the desktop is, until that changes: for
    /// pictures.
    pub fn scheme(&self, name: &str) {
        let Some(settings) = gtk::Settings::default() else {
            return;
        };
        // By name: the property is newer than the GTK the crate is built for. The stylesheets follow it,
        // and so does whatever else does on the desktop.
        if let Some(property) = settings.find_property(SCHEME)
            && let Some(class) = glib::EnumClass::with_type(property.value_type())
            && let Some(value) = class.to_value_by_nick(name)
        {
            settings.set_property_from_value(SCHEME, &value);
        }
    }

    /// Shows everything with this accent, until the desktop's changes: for pictures.
    pub fn set_accent(&self, accent: Accent) {
        self.accent.load_from_string(&accent.css());
    }

    fn follow_accent(&self) {
        let has_it = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(INTERFACE, true))
            .is_some_and(|schema| schema.has_key(ACCENT));
        if !has_it {
            return;
        }
        let settings = gio::Settings::new(INTERFACE);
        let theme = self.clone();
        let show = move |settings: &gio::Settings| {
            theme.set_accent(Accent::by_id(&settings.string(ACCENT)));
        };
        show(&settings);
        settings.connect_changed(Some(ACCENT), move |settings, _| show(settings));
        // Its signals are what follow the setting, for as long as the program runs.
        std::mem::forget(settings);
    }
}

/// Has every text field of this process take dead keys and the compose key. Since 4.20 GTK leaves
/// them to the compositor's input method where there may be one, and Hyprland has none of its own:
/// ´ and then e gave e. skyarch-config sets this for all of GTK's apps; here it holds without it.
fn compose_keys(settings: &gtk::Settings) {
    let asked = std::env::var("GTK_IM_MODULE").ok();
    if let Some(ours) = input_method(asked.as_deref(), settings.gtk_im_module().as_deref()) {
        settings.set_gtk_im_module(Some(ours));
    }
}

/// The input method to set, unless somebody chose one: in the environment (`asked`) or in the
/// desktop's setting (`set`).
fn input_method(asked: Option<&str>, set: Option<&str>) -> Option<&'static str> {
    let chosen = |name: Option<&str>| name.is_some_and(|name| !name.is_empty());
    (!chosen(asked) && !chosen(set)).then_some(OWN_KEYS)
}

fn follow(provider: &CssProvider) {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    for (setting, query) in FOLLOWED {
        if settings.find_property(setting).is_some() && provider.find_property(query).is_some() {
            settings
                .bind_property(setting, provider, query)
                .sync_create()
                .build();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OWN_KEYS, input_method};

    #[test]
    fn dead_keys_work_unless_an_input_method_was_chosen() {
        assert_eq!(input_method(None, None), Some(OWN_KEYS));
        assert_eq!(input_method(Some(""), Some("")), Some(OWN_KEYS));
        assert_eq!(input_method(Some("fcitx"), None), None);
        assert_eq!(input_method(None, Some("wayland")), None);
        // What every installation says already.
        let installed = include_str!("../../../config/glib-2.0/90_skyarch.gschema.override");
        assert!(installed.contains(&format!("\ngtk-im-module='{OWN_KEYS}'\n")));
    }
}
