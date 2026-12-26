//! The box that shows where a dragged window would go is Hyprland's (`skyarch.lua`, `skyarch_drop_preview`). It has the
//! accent and *Less motion* from here: Hyprland doesn't read the desktop's settings.

use gtk::gio;
use gtk::prelude::*;
use skyarch_hypr::Instance;
use skyarch_ui::Accent;

const INTERFACE: &str = "org.gnome.desktop.interface";
const ACCENT: &str = "accent-color";
const SLIDES: &str = "enable-animations";

/// Keeps Hyprland told, for as long as this is there.
#[derive(Debug)]
pub struct Drops(Option<gio::Settings>);

impl Drops {
    pub fn start() -> Drops {
        let schema =
            gio::SettingsSchemaSource::default().and_then(|all| all.lookup(INTERFACE, true));
        let there = schema.is_some_and(|schema| schema.has_key(ACCENT) && schema.has_key(SLIDES));
        // Else it stays as skyarch.lua has it.
        let settings = there.then(|| gio::Settings::new(INTERFACE));
        if let Some(settings) = &settings {
            for key in [ACCENT, SLIDES] {
                settings.connect_changed(Some(key), |settings, _| tell(settings));
            }
        }
        let drops = Drops(settings);
        drops.tell_again();
        drops
    }

    /// Hyprland read its configuration again, which has the defaults.
    pub fn tell_again(&self) {
        if let Some(settings) = &self.0 {
            tell(settings);
        }
    }
}

fn tell(settings: &gio::Settings) {
    let accent = Accent::by_id(&settings.string(ACCENT));
    if let Ok(hyprland) = Instance::find()
        && let Err(e) = hyprland.show_drops(&accent.ring(), settings.boolean(SLIDES))
    {
        eprintln!("skyarch-shell: Hyprland isn't told the accent: {e}");
    }
}
