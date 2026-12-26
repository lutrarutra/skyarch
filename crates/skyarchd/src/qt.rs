//! Keys for a window of a Qt application that isn't its active one.
//!
//! Hyprland hands such a window a key in one go: the keyboard enters it, the key goes down and up, and
//! the keyboard leaves. Qt passes the key on at once, but makes the window its active one only after a
//! round trip to the compositor (`QWaylandDisplay::handleWaylandSync`), when the keyboard has left
//! again. The control with the focus in the window gets the key all the same, so text and what a field
//! does itself with a key arrive. A shortcut is looked for in the active window alone
//! (`qWidgetShortcutContextMatcher`). With none active, nothing takes it, and nobody can tell from
//! outside whether the control did, so it isn't called done. With another window of the application
//! active, which may be the user's, the shortcut is done *there*: only what the control surely takes
//! itself is sent then. That is plain text for a text field, or for a terminal: this one leaves most
//! letters to the shortcuts (`TerminalDisplay::handleShortcutOverrideEvent`), but a letter that is one
//! in a terminal's windows couldn't be typed there by anyone.
//!
//! A menu takes everything, whichever window is in front: see `popups.rs`.

use skyarch_a11y::{A11y, Node, States};
use skyarch_hypr::{Instance, Window};
use skyarch_wayland::{KeyCombo, Modifiers};

use crate::controls;

/// Keys that a text field does something with itself, whether its window is the active one or not:
/// those of QWidgetTextControl and QLineEdit.
const EDITING: [&str; 22] = [
    "ctrl+a",
    "ctrl+c",
    "ctrl+x",
    "ctrl+v",
    "ctrl+z",
    "ctrl+shift+z",
    "ctrl+y",
    "ctrl+insert",
    "ctrl+delete",
    "ctrl+backspace",
    "ctrl+left",
    "ctrl+right",
    "ctrl+up",
    "ctrl+down",
    "ctrl+home",
    "ctrl+end",
    "ctrl+shift+left",
    "ctrl+shift+right",
    "ctrl+shift+up",
    "ctrl+shift+down",
    "ctrl+shift+home",
    "ctrl+shift+end",
];

/// What has the focus in the window, as far as it changes what a key is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    /// Text that can be edited: of several `lines`, or of one, where Enter and Tab are no text.
    Text { lines: bool },
    /// A terminal, which takes nearly every key itself.
    Terminal,
    /// Something else, or it can't be told.
    Other,
}

/// Whether a Qt application looks for `combo` among its shortcuts, rather than leaving it to the
/// control that has the focus.
pub fn is_shortcut(combo: KeyCombo, on: On) -> bool {
    let held = |modifiers| combo.modifiers.contains(modifiers);
    let modified = held(Modifiers::CTRL) || held(Modifiers::ALT) || held(Modifiers::SUPER);
    let named = |name: &str| name.parse() == Ok(combo);
    // F1 to F24.
    let function = (0xffbe..=0xffd5).contains(&combo.keysym);
    match on {
        On::Terminal => held(Modifiers::CTRL | Modifiers::SHIFT) || held(Modifiers::SUPER),
        On::Text { .. } => {
            (modified || function || named("escape")) && !EDITING.iter().any(|name| named(name))
        }
        On::Other => {
            modified
                || function
                || named("escape")
                || named("delete")
                || named("shift+delete")
                || named("insert")
                // Space presses a button, or picks an item.
                || (combo.types_a_character() && !named("space"))
        }
    }
}

/// Whether `combo` is plain text to what has the focus, which no other window's shortcut takes.
pub fn types(combo: KeyCombo, on: On) -> bool {
    matches!(on, On::Text { .. } | On::Terminal) && combo.types_a_character()
}

/// The same of every character of `text`.
pub fn is_plain(text: &str, on: On) -> bool {
    let lines = match on {
        On::Text { lines } => lines,
        On::Terminal => false,
        On::Other => return false,
    };
    text.chars()
        .all(|c| !c.is_control() || (lines && matches!(c, '\n' | '\t')))
}

/// Where a window of a Qt application stands among the windows of that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    /// It is the active one: it takes its shortcuts.
    InFront,
    /// None of them is.
    Behind,
    /// Another one is, or is about to be: it takes the shortcuts.
    Beside,
}

/// Which window has the user's focus, as Hyprland has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focused {
    This,
    /// Another one of the same process.
    Sibling,
    Other,
}

/// The application of `window` in the accessibility tree, if it is one of Qt's.
pub fn application(bus: &A11y, window: &Window) -> Option<Node> {
    let apps = bus.applications().ok()?;
    let app = skyarch_a11y::owner(&apps, u32::try_from(window.pid).ok()?)?;
    controls::is_qt(bus, &app.root).then(|| app.root.clone())
}

/// Where `window` of `application` stands now. Its application says so itself, as that is what its
/// shortcuts go by: the user's keyboard may be on a layer over the window that is in front. Hyprland
/// knows it a moment earlier when the user goes to another one.
pub fn stands(bus: &A11y, hyprland: &Instance, window: &Window, application: &Node) -> Stands {
    let windows = bus.children(application).unwrap_or_default();
    let active: Vec<&Node> = windows
        .iter()
        .filter(|node| {
            bus.info(node, 0)
                .is_ok_and(|info| info.states.has(States::ACTIVE))
        })
        .collect();
    let frame = controls::frame(bus, hyprland, window);
    // Last, as it changes first.
    let focused = match hyprland.active_window().ok().flatten() {
        Some(focused) if focused.address == window.address => Focused::This,
        Some(focused) if beside(window, &focused) => Focused::Sibling,
        _ => Focused::Other,
    };
    placed(frame.as_ref(), &active, focused)
}

/// Whether `focused`, the window with the user's focus, is another one of the process of `window`.
pub fn beside(window: &Window, focused: &Window) -> bool {
    focused.pid == window.pid && focused.address != window.address
}

/// [`stands`], of the window `frame`, if it can be told among its application's, of which these are
/// `active`.
fn placed(frame: Option<&Node>, active: &[&Node], focused: Focused) -> Stands {
    let itself = match frame {
        Some(frame) => active.contains(&frame),
        None => focused == Focused::This,
    };
    match (itself, focused) {
        (_, Focused::Sibling) => Stands::Beside,
        (true, _) => Stands::InFront,
        (false, _) if active.is_empty() => Stands::Behind,
        (false, _) => Stands::Beside,
    }
}

/// What would take keys that are for a window of the same application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taker {
    /// Another window that is in front, as its own shortcuts.
    Window,
    /// A menu.
    Menu,
    /// Any of them: the application is too busy to say.
    Busy,
}

/// Keys weren't sent, or only the first of them (`begun`), as something else of the same application
/// would take them.
#[derive(Debug)]
pub struct Elsewhere {
    pub by: Taker,
    pub begun: bool,
    /// They were for a terminal, which has no fields or buttons to use instead.
    pub terminal: bool,
}

impl std::fmt::Display for Elsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let done = match self.begun {
            true => "stopped partway: look at what was done",
            false => "not done",
        };
        if self.by == Taker::Menu {
            return write!(
                f,
                "{done}. The application shows a menu, which would take what is typed in any of its \
                 windows. If it is one that you opened, use one of its items or press escape first; \
                 otherwise ask the user to close it"
            );
        }
        if self.by == Taker::Busy {
            return write!(
                f,
                "{done}. The application doesn't answer, and another window of it is in front: a menu there \
                 may take what is typed. Look again before you go on, and tell the user if it stays so"
            );
        }
        let instead = match self.terminal {
            true => {
                "In this terminal only plain text can be typed now, and neither Enter nor a key that \
                 clears it can be pressed after it: a command typed would just stand there. Do it in \
                 another application's window, or ask the user to leave that window"
            }
            false => {
                "Here, use the menu or the buttons instead, and type only plain text, into a text \
                 field picked before"
            }
        };
        write!(
            f,
            "{done}. Another window of the same application is in front, and would take keys meant \
             for this one as its own shortcuts. {instead}"
        )
    }
}

impl std::error::Error for Elsewhere {}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: On = On::Text { lines: false };
    const LINES: On = On::Text { lines: true };

    fn combo(name: &str) -> KeyCombo {
        name.parse().unwrap()
    }

    #[test]
    fn a_window_stands_where_its_application_and_hyprland_say() {
        let (one, two) = (
            Node::new(":1.7", "/1").unwrap(),
            Node::new(":1.7", "/2").unwrap(),
        );
        use Focused::{Other, Sibling, This};
        for (frame, active, focused, stands) in [
            (Some(&one), vec![&one], This, Stands::InFront),
            // The keyboard is on a layer over it: Hyprland has it in front, and it isn't active.
            (Some(&one), vec![], This, Stands::Behind),
            (Some(&one), vec![], Other, Stands::Behind),
            (Some(&one), vec![&two], Other, Stands::Beside),
            // The user went to the other one this moment.
            (Some(&one), vec![&one], Sibling, Stands::Beside),
            (Some(&one), vec![], Sibling, Stands::Beside),
            // One that can't be told goes by the keyboard.
            (None, vec![&two], This, Stands::InFront),
            (None, vec![&two], Other, Stands::Beside),
            (None, vec![], Other, Stands::Behind),
        ] {
            assert_eq!(
                placed(frame, &active, focused),
                stands,
                "{frame:?} {active:?} {focused:?}"
            );
        }
    }

    #[test]
    fn what_a_control_takes_itself_is_no_shortcut() {
        for on in [LINE, LINES, On::Other, On::Terminal] {
            for key in ["enter", "tab", "shift+tab", "up", "space", "backspace"] {
                assert!(!is_shortcut(combo(key), on), "{key} on {on:?}");
            }
        }
        for key in ["a", "shift+a", "delete", "ctrl+a", "ctrl+c", "ctrl+left"] {
            assert!(!is_shortcut(combo(key), LINE), "{key}");
            assert!(is_shortcut(combo(key), On::Other), "{key}");
        }
        for key in [
            "ctrl+s",
            "ctrl+shift+s",
            "alt+f",
            "f5",
            "ctrl+w",
            "super+e",
            "escape",
        ] {
            assert!(is_shortcut(combo(key), LINES), "{key}");
            assert!(is_shortcut(combo(key), On::Other), "{key}");
        }
        for key in ["ctrl+c", "f5", "alt+b", "escape"] {
            assert!(!is_shortcut(combo(key), On::Terminal), "{key}");
        }
        assert!(is_shortcut(combo("ctrl+shift+t"), On::Terminal));
    }

    #[test]
    fn only_plain_text_can_do_nothing_in_another_window() {
        for key in ["a", "shift+a", "space", "7"] {
            assert!(types(combo(key), LINE), "{key}");
            assert!(!types(combo(key), On::Other), "{key}");
            assert!(types(combo(key), On::Terminal), "{key}");
        }
        for key in [
            "escape", "enter", "tab", "up", "delete", "ctrl+a", "ctrl+s", "alt+f", "f5",
        ] {
            assert!(!types(combo(key), LINE), "{key}");
            assert!(!types(combo(key), LINES), "{key}");
            assert!(!types(combo(key), On::Terminal), "{key}");
        }
        assert!(is_plain("milk, eggs", LINE));
        // Enter there uses what is default in the window.
        assert!(!is_plain("milk\n", LINE));
        assert!(!is_plain("milk\teggs", LINE));
        assert!(is_plain("milk\n\teggs", LINES));
        assert!(!is_plain("\u{1b}", LINES));
        assert!(!is_plain("milk", On::Other));
        assert!(is_plain("ls -l", On::Terminal));
        // Enter runs it, and may be another window's.
        assert!(!is_plain("ls\n", On::Terminal));
        assert!(!is_plain("cat no\t", On::Terminal));
    }

    #[test]
    fn a_terminal_isnt_told_to_pick_a_field() {
        let told = |terminal| {
            let begun = false;
            let by = Taker::Window;
            Elsewhere {
                by,
                begun,
                terminal,
            }
            .to_string()
        };
        assert!(told(false).contains("a text field picked before"));
        assert!(told(true).contains("neither Enter") && told(true).contains("ask the user to"));
        // skyarch's own model has no step for that.
        assert!(!told(true).contains("wait"));
        assert!(!told(true).contains("field") && !told(true).contains("menu"));
        let menu = Elsewhere {
            by: Taker::Menu,
            begun: false,
            terminal: true,
        };
        assert!(
            menu.to_string()
                .starts_with("not done. The application shows a menu")
        );
        let busy = Elsewhere {
            by: Taker::Busy,
            ..menu
        };
        assert!(busy.to_string().contains("doesn't answer"));
    }
}
