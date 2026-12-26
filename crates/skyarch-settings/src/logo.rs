//! The agents' logos, by their icons' names.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use skyarch_system::agents::{OPENCODE, SKYARCH};

/// Whether the desktop is dark or light (GTK 4.20), which GTK reads from the settings portal.
pub const SCHEME: &str = "gtk-interface-color-scheme";

/// OpenCode's logo is in a single colour, and comes for either background.
const ON_DARK: &str = "agent-opencode-dark";
const ON_LIGHT: &str = "agent-opencode-light";

thread_local! {
    /// The agents that the person has pictures of their own for, with the icons made of them.
    static OWN: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
}

/// Where the copies of the person's pictures are, for an icon theme to find them.
pub fn own_pictures() -> std::path::PathBuf {
    glib::user_runtime_dir().join("skyarch/agent-icons")
}

/// Has the person's own pictures of the agents shown in place of the logos: once, before the windows are made. One that is
/// put there later shows from the next start on.
pub fn use_own_pictures() {
    let (Some(from), Some(display)) = (skyarch_icons::agents::folder(), gdk::Display::default())
    else {
        return;
    };
    let to = own_pictures();
    match skyarch_icons::agents::copy(&from, &to) {
        Ok(own) if own.is_empty() => {}
        Ok(own) => {
            gtk::IconTheme::for_display(&display).add_search_path(&to);
            OWN.set(own);
        }
        Err(e) => eprintln!("skyarch: the pictures in {}: {e}", from.display()),
    }
}

/// The desktop's scheme: `dark`, `light` or `default`; None: GTK doesn't know of any.
pub fn scheme() -> Option<glib::GString> {
    let settings = gtk::Settings::default()?;
    settings.find_property(SCHEME)?;
    let value = settings.property_value(SCHEME);
    glib::EnumValue::from_value(&value).map(|(_, scheme)| scheme.nick().into())
}

/// Whether the windows are dark: the stylesheets are light until dark is asked for.
pub fn looks_dark() -> bool {
    scheme().is_some_and(|scheme| scheme == "dark")
}

/// The icon of an agent, in its own colours: skyarch's mark, the person's own picture, or the agent's logo, its maker's
/// trademark, shown only to say which agent it is (skyarch-ui/data/icons/LICENSE-*). Some may be no smaller than 20 pixels. None is told while the daemon is off: skyarch's then.
pub fn agent_icon_name(agent: &str) -> String {
    if let Some(own) = OWN.with_borrow(|own| own.get(agent).cloned()) {
        return own;
    }
    match agent {
        SKYARCH | "" => "skyarch".to_owned(),
        OPENCODE => on(looks_dark()).to_owned(),
        other => format!("agent-{other}"),
    }
}

/// The icon that is shown for the one a desktop entry names, where that depends on more than the icon theme: an agent's
/// with a picture of the person's, and OpenCode's, whose entry can't say which of its two is seen on this background.
pub fn in_place_of(icon: &str) -> Option<String> {
    let agent = icon.strip_prefix("agent-")?;
    let shown = agent_icon_name(agent);
    (shown != icon).then_some(shown)
}

fn on(dark: bool) -> &'static str {
    if dark { ON_DARK } else { ON_LIGHT }
}

/// Has the logos on screen follow the desktop between dark and light: the other one would hardly be seen.
pub fn follow_scheme() {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    if settings.find_property(SCHEME).is_none() {
        return;
    }
    settings.connect_notify_local(Some(SCHEME), |_, _| {
        let logo = on(looks_dark());
        let windows: gio::ListModel = gtk::Window::toplevels();
        for window in windows.iter::<glib::Object>().flatten() {
            if let Some(window) = window.downcast_ref::<gtk::Widget>() {
                redraw(window, logo);
            }
        }
    });
}

/// Shows OpenCode's `logo` wherever `widget` has one of them, popovers included.
fn redraw(widget: &gtk::Widget, logo: &str) {
    if let Some(image) = widget.downcast_ref::<gtk::Image>()
        && let Some(name) = image.icon_name()
        && (name == ON_DARK || name == ON_LIGHT)
    {
        image.set_icon_name(Some(logo));
    }
    let mut child = widget.first_child();
    while let Some(inside) = child {
        redraw(&inside, logo);
        child = inside.next_sibling();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_the_agent_off_the_logo_is_skyarchs() {
        // No agent is told then.
        assert_eq!(agent_icon_name(""), "skyarch");
        assert_eq!(agent_icon_name("codex"), "agent-codex");
        assert_eq!(agent_icon_name("antigravity"), "agent-antigravity");
    }

    #[test]
    fn a_picture_of_the_persons_wins() {
        assert_eq!(in_place_of("agent-codex"), None);
        assert_eq!(in_place_of("firefox"), None);
        OWN.set(
            ["codex", OPENCODE]
                .map(|a| (a.into(), format!("own-{a}")))
                .into(),
        );
        assert_eq!(agent_icon_name("codex"), "own-codex");
        assert_eq!(in_place_of("agent-codex").as_deref(), Some("own-codex"));
        assert_eq!(
            in_place_of("agent-opencode").as_deref(),
            Some("own-opencode")
        );
        assert_eq!(agent_icon_name("pi"), "agent-pi");
        OWN.take();
    }

    /// The logo for a dark desktop is nearly white. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn a_logo_can_be_seen_in_light_and_in_dark() {
        gtk::init().unwrap();
        let theme = skyarch_ui::Theme::install("");
        follow_scheme();
        let image = gtk::Image::new();
        let popover = gtk::Popover::new();
        popover.set_child(Some(&image));
        let button = gtk::MenuButton::new();
        button.set_popover(Some(&popover));
        let window = gtk::Window::new();
        window.set_child(Some(&button));
        theme.scheme("light");
        image.set_icon_name(Some(&agent_icon_name(OPENCODE)));
        for (scheme, logo) in [("light", ON_LIGHT), ("dark", ON_DARK), ("light", ON_LIGHT)] {
            theme.scheme(scheme);
            assert_eq!(image.icon_name().as_deref(), Some(logo));
            assert_eq!(agent_icon_name(OPENCODE), logo);
        }
        // What the stylesheets take for light, as nothing asks for dark.
        theme.scheme("default");
        assert_eq!(image.icon_name().as_deref(), Some(ON_LIGHT));
        window.destroy();
    }
}
