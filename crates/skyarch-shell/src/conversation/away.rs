//! What hides the floating card: the person turning to something else.
//!
//! Hyprland tells of it (`Elsewhere::of`). A press of the pointer comes from `config/hypr/skyarch.lua`
//! while the card shows: its bindings leave out the pointer of the agent, and let the press through to
//! what it was for. Workspaces and windows change for others too, the agent above all, so those count
//! only when they are the person's ([`Away::leaves`]): once the card goes, the keys go elsewhere.

use std::time::{Duration, Instant};

use skyarch_hypr::{Address, Event};

use crate::cover::Area;

/// How long after Super was let go a window that opens, closes or moves is still taken for what a
/// shortcut did, if the person does nothing in the card meanwhile: an app takes a moment to show its
/// window.
const SHORTCUT: Duration = Duration::from_secs(5);

/// Something that happened outside the card.
#[derive(Debug, Clone, PartialEq)]
pub enum Elsewhere {
    /// A button of the person's pointer went down there, in layout coordinates.
    Pressed(f64, f64),
    /// It was let go. The wheel turning is told as a button that went down and up.
    LetGo,
    /// The person asked for the window on one side, with a key.
    Focus,
    /// Another workspace shows.
    Workspace,
    /// A window opened, on the workspace with this name.
    Opened { window: Address, workspace: String },
    /// A window closed, or went to another workspace.
    Window,
}

impl Elsewhere {
    /// What `event` tells of, if it's something of this kind. The focus going to another monitor
    /// isn't: the pointer moving there is enough for that.
    pub fn of(event: &Event) -> Option<Elsewhere> {
        match event {
            Event::WorkspaceFocused { .. } => Some(Elsewhere::Workspace),
            Event::WindowOpened {
                address, workspace, ..
            } => Some(Elsewhere::Opened {
                window: *address,
                workspace: workspace.clone(),
            }),
            Event::WindowClosed { .. } | Event::WindowMoved { .. } => Some(Elsewhere::Window),
            Event::Other { name, .. } if name == "activespecialv2" => Some(Elsewhere::Workspace),
            Event::Other { name, data } if name == "custom" => {
                let mut words = data.strip_prefix("skyarch-elsewhere ")?.split(' ');
                match words.next()? {
                    "pressed" => {
                        let mut number = || words.next()?.parse().ok();
                        Some(Elsewhere::Pressed(number()?, number()?))
                    }
                    "let-go" => Some(Elsewhere::LetGo),
                    "focus" => Some(Elsewhere::Focus),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The Super key, as the card has seen it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Super {
    #[default]
    Up,
    Down,
    LetGo(Instant),
}

/// Whether what happens elsewhere is the person's doing.
#[derive(Debug, Default)]
pub struct Away {
    /// The button that went down last did so elsewhere. The card hides when it's let go: Hyprland lets
    /// go of every button when the card goes, which would end what is dragged. And where it went down
    /// is judged at once, as a list closes with the choice.
    pressed: bool,
    /// Shortcuts are held with it; Hyprland keeps their other key to itself.
    held: Super,
}

impl Away {
    pub fn super_pressed(&mut self) {
        self.held = Super::Down;
    }

    /// Pressed before the card had the keyboard, it was for the card: Super+Space.
    pub fn super_let_go(&mut self, now: Instant) {
        if self.held == Super::Down {
            self.held = Super::LetGo(now);
        }
    }

    /// Something was typed in the card, with Super `held` as it came or not. Not held, it has been let go
    /// where the card couldn't see it, as on the lock screen after Super+L.
    pub fn typed(&mut self, held: bool) {
        if held {
            self.goes_on();
        } else {
            self.held = Super::Up;
        }
    }

    /// The person goes on in the card, with a key or a button: what opens now isn't what they wait for,
    /// and must not get the rest of what they type.
    pub fn goes_on(&mut self) {
        if matches!(self.held, Super::LetGo(_)) {
            self.held = Super::Up;
        }
    }

    /// What is dragged from elsewhere is `over` the card, or left it again.
    pub fn dragged(&mut self, over: bool) {
        self.pressed = !over;
        if over {
            self.goes_on();
        }
    }

    /// The shortcut was for skyarch itself, an approval or the card: what comes next isn't its doing.
    pub fn was_ours(&mut self) {
        self.held = Super::Up;
    }

    /// The card shows anew.
    pub fn is_back(&mut self) {
        *self = Away::default();
    }

    /// Whether the card hides for `what`. `ours` is where a press isn't elsewhere: the card itself,
    /// what it popped up, an approval. The person is on `workspace`. While a request is `working`, a
    /// window may be the agent's, whose windows never get the person's keys, and another workspace
    /// counts only while Super is held.
    pub fn leaves(
        &mut self,
        what: &Elsewhere,
        ours: &[Area],
        workspace: &str,
        working: bool,
        now: Instant,
    ) -> bool {
        let shortcut = match self.held {
            Super::Up => false,
            Super::Down => true,
            Super::LetGo(at) => now.saturating_duration_since(at) <= SHORTCUT,
        };
        match what {
            Elsewhere::Pressed(x, y) => {
                self.pressed = !ours.iter().any(|area| area.holds(*x, *y));
                if !self.pressed {
                    self.goes_on();
                }
                false
            }
            Elsewhere::LetGo => std::mem::take(&mut self.pressed),
            Elsewhere::Focus => true,
            Elsewhere::Workspace => !working || self.held == Super::Down,
            Elsewhere::Opened { workspace: on, .. } => shortcut && !working && on == workspace,
            Elsewhere::Window => shortcut && !working,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(name: &str, data: &str) -> Option<Elsewhere> {
        Elsewhere::of(&Event::Other {
            name: name.into(),
            data: data.into(),
        })
    }

    #[test]
    fn hyprland_tells_of_presses_and_workspaces() {
        assert_eq!(
            told("custom", "skyarch-elsewhere pressed 12.5 -40.0"),
            Some(Elsewhere::Pressed(12.5, -40.0))
        );
        assert_eq!(
            told("custom", "skyarch-elsewhere let-go"),
            Some(Elsewhere::LetGo)
        );
        assert_eq!(
            told("custom", "skyarch-elsewhere focus"),
            Some(Elsewhere::Focus)
        );
        assert_eq!(
            told("activespecialv2", "-99,special:magic,DP-1"),
            Some(Elsewhere::Workspace)
        );
        for other in ["skyarch-elsewhere pressed 12", "skyarch-elsewhere", "hello"] {
            assert_eq!(told("custom", other), None, "{other}");
        }
        // The pointer moved to another monitor.
        let monitor = Event::MonitorFocused {
            monitor: "DP-2".into(),
            workspace: "3".into(),
        };
        assert_eq!(Elsewhere::of(&monitor), None);
    }

    #[test]
    fn a_press_beside_the_card_hides_it_and_one_on_what_it_shows_does_not() {
        let card = Area {
            x: 640.0,
            y: 200.0,
            width: 640.0,
            height: 300.0,
        };
        // The model picker, lower than the card.
        let picker = Area {
            x: 1000.0,
            y: 240.0,
            width: 280.0,
            height: 400.0,
        };
        let mut away = Away::default();
        let mut leaves = |x, y| {
            let now = Instant::now();
            let press = Elsewhere::Pressed(x, y);
            assert!(!away.leaves(&press, &[card, picker], "1", true, now));
            // The picker has closed by then, and the pointer may be anywhere.
            let leaves = away.leaves(&Elsewhere::LetGo, &[], "1", true, now);
            assert!(!away.leaves(&Elsewhere::LetGo, &[], "1", true, now), "once");
            leaves
        };
        assert!(!leaves(640.0, 200.0));
        assert!(!leaves(1100.0, 600.0), "on the picker");
        assert!(leaves(639.0, 300.0), "in the shadow");
        assert!(leaves(700.0, 501.0), "below the card, beside the picker");
        assert!(leaves(-300.0, 300.0), "on another monitor");
    }

    /// A window that opened on workspace 1.
    fn opened() -> Elsewhere {
        Elsewhere::Opened {
            window: Address(1),
            workspace: "1".into(),
        }
    }

    #[test]
    fn a_window_counts_only_as_what_the_persons_shortcut_brought() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let mut away = Away::default();
        // Super+Space brought the card: only its release is seen.
        away.super_let_go(start);
        assert!(!away.leaves(&opened(), &[], "1", false, later(100)));

        // While the shortcut is held, and until the app has opened.
        away.super_pressed();
        assert!(away.leaves(&opened(), &[], "1", false, later(200)));
        away.super_let_go(later(300));
        for what in [opened(), Elsewhere::Window] {
            assert!(away.leaves(&what, &[], "1", false, later(5000)));
            assert!(!away.leaves(&what, &[], "1", false, later(5400)));
            // It may be the agent's.
            assert!(!away.leaves(&what, &[], "1", true, later(400)));
        }
        assert!(
            !away.leaves(&opened(), &[], "2", false, later(400)),
            "on a workspace the person isn't on"
        );

        // Super+Y: what comes next isn't the person's.
        away.super_pressed();
        away.was_ours();
        away.super_let_go(later(600));
        assert!(!away.leaves(&opened(), &[], "1", false, later(700)));
    }

    #[test]
    fn who_types_on_in_the_card_keeps_it() {
        let now = Instant::now();
        let card = Area {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let mut away = Away::default();
        away.super_pressed();
        away.super_let_go(now);
        away.typed(false);
        assert!(!away.leaves(&opened(), &[], "1", false, now), "a letter");

        // Super+L: the lock screen has the release.
        away.super_pressed();
        away.typed(true);
        assert!(
            away.leaves(&opened(), &[], "1", false, now),
            "still held, with a key that is no shortcut"
        );
        away.typed(false);
        assert!(!away.leaves(&opened(), &[], "1", false, now), "let go of");
        assert!(!away.leaves(&Elsewhere::Workspace, &[], "1", true, now));

        away.super_pressed();
        away.super_let_go(now);
        assert!(!away.leaves(&Elsewhere::Pressed(5.0, 5.0), &[card], "1", false, now));
        assert!(!away.leaves(&opened(), &[], "1", false, now), "a click");
    }

    #[test]
    fn another_workspace_is_the_persons_unless_the_agent_may_have_gone_there() {
        let now = Instant::now();
        let mut away = Away::default();
        let leaves =
            |away: &mut Away, working| away.leaves(&Elsewhere::Workspace, &[], "1", working, now);
        assert!(leaves(&mut away, false));
        assert!(!leaves(&mut away, true));
        away.super_pressed();
        assert!(leaves(&mut away, true));
        away.super_let_go(now);
        assert!(!leaves(&mut away, true));
    }
}
