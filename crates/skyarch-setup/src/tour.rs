//! The tour of the basic shortcuts: one at a time, on two windows of its own and on a workspace of their own. The person
//! presses the keys, the desktop does what it always does, and the tour looks whether that came of it.
//!
//! Two things have to come together: Hyprland's configuration says that the shortcut's keys were pressed
//! (`skyarch_tour` in config/hypr/skyarch.lua), which it never says of the agent's keyboard and pointer, and what is on
//! the screen is as it should be then. So neither the agent nor a window that moves by itself is taken for the person.

/// What is tried, in this order: each begins where the one before ended, or nearly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trick {
    /// The card in which things are searched and the agent is asked.
    Card,
    Apps,
    Move,
    /// All the room for one window, and back.
    Fill,
    Hide,
    Workspace,
    /// The window goes to another workspace.
    Take,
    Map,
    Close,
    Reopen,
}

use Trick::{Apps, Card, Close, Fill, Hide, Map, Move, Reopen, Take, Workspace};

impl Trick {
    pub const ALL: [Trick; 10] = [
        Card, Apps, Move, Fill, Hide, Workspace, Take, Map, Close, Reopen,
    ];

    /// The shortcut's name in Hyprland's configuration and in the settings.
    pub fn shortcut(self) -> &'static str {
        match self {
            Card => "conversation",
            Apps => "apps",
            Move => "move",
            Fill => "maximize",
            Hide => "hide",
            Workspace => "workspace",
            Take => "move-to-workspace",
            Map => "overview",
            Close => "close",
            Reopen => "reopen",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Card => "Open the search card",
            Apps => "Open the Apps menu",
            Move => "Move a window",
            Fill => "Fill the screen",
            Hide => "Hide a window",
            Workspace => "Go to another workspace",
            Take => "Take a window along",
            Map => "See all workspaces",
            Close => "Close a window",
            Reopen => "Bring a closed window back",
        }
    }

    /// What it is for, and what to do.
    pub fn about(self) -> &'static str {
        match self {
            Card => "Find an app or a file there, or tell the agent what you want done.",
            Apps => "All your apps, with a search.",
            Move => {
                "Hold the key and drag a practice window, with the mouse or the touchpad, to another side of the \
                 other one."
            }
            Fill => "One window gets all the room.",
            Hide => "It goes out of sight, and stays open.",
            Workspace => {
                "A workspace is a desktop with windows of its own. There are ten: the keys 1 to 9, and 0."
            }
            Take => "The window you are in goes to another workspace, and you with it.",
            Map => {
                "A map with every workspace and its windows. Look around, then press the same keys or Escape to \
                 leave it."
            }
            Close => "It is gone at once. For 20 seconds you can still have it back.",
            Reopen => "The practice window is closed. This undoes it.",
        }
    }

    /// Asks for its keys; `taps` where that is one key alone.
    pub fn ask(self, taps: bool) -> &'static str {
        match self {
            Move => "Hold the key and drag a practice window now.",
            Workspace | Take => "Press the keys now. Any other number does it too.",
            _ if taps => "Press the key once, alone, and let it go.",
            _ => "Press the keys now.",
        }
    }

    /// Said when the keys were pressed and nothing came of it.
    pub fn hint(self) -> &'static str {
        match self {
            Move => {
                "That was a click, or it came back to its place. Drag it to another side of the other window."
            }
            Close => "Press them once more: it asks first when only the pointer chose the window.",
            Workspace | Take => "You are there already. Press another number.",
            Card | Apps | Map | Reopen => {
                "Those are the keys, but nothing came of it. Press them again."
            }
            Fill | Hide => {
                "Those are the keys, but no practice window was in use. Click one, and press them again."
            }
        }
    }

    /// Whether it needs the two windows where they were at first.
    fn needs_order(self) -> bool {
        self != Map
    }
}

/// What the shell has open that a shortcut of the tour opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Card,
    Apps,
    Map,
}

/// Where a practice window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// On the workspace with this number.
    On(i64),
    Hidden,
    /// Closed, and waiting to be brought back.
    Closed,
}

/// One of the practice windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Practice {
    pub address: u64,
    pub place: Place,
    /// It has all the room.
    pub filled: bool,
    /// It isn't in the layout: it floats, or is being dragged.
    pub floating: bool,
    pub at: [i32; 2],
}

/// How the desktop is now, as far as the tour goes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scene {
    /// The workspace that is seen.
    pub here: i64,
    pub windows: Vec<Practice>,
    pub open: Option<Surface>,
}

impl Scene {
    fn any(&self, is: impl Fn(&Practice) -> bool) -> bool {
        self.windows.iter().any(is)
    }

    /// How the windows lie to each other; both may shift when the tour's own window grows.
    fn lie(&self) -> Option<[i32; 2]> {
        let [a, b] = &self.windows[..] else {
            return None;
        };
        Some([b.at[0] - a.at[0], b.at[1] - a.at[1]])
    }

    fn count(&self, place: Place) -> usize {
        self.windows.iter().filter(|w| w.place == place).count()
    }

    /// Nothing is in the way, and both windows are tiles on the workspace `home`, which is seen.
    fn is_in_order(&self, home: i64) -> bool {
        self.open.is_none()
            && self.here == home
            && self.windows.len() == WINDOWS
            && !self.any(|w| w.place != Place::On(home) || w.filled || w.floating)
    }

    fn is_in_reach(&self) -> bool {
        self.open.is_none()
            && self.windows.len() == WINDOWS
            && !self.any(|w| !matches!(w.place, Place::On(_)) || w.filled)
    }
}

/// How many windows there are to practise on.
pub const WINDOWS: usize = 2;

/// How far a shortcut is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    /// The windows are being put where it begins.
    #[default]
    Preparing,
    /// The keys are waited for.
    Asked,
    /// They did it, and there is a way back to try, which nobody has to.
    Back,
    Done,
}

/// Where the person is in the tour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tour {
    at: usize,
    stage: Stage,
    /// The workspace of the practice windows.
    home: i64,
    /// How it was when the keys were asked for.
    before: Scene,
    now: Scene,
    pressed: bool,
    done: [bool; Trick::ALL.len()],
}

impl Tour {
    pub fn new(home: i64) -> Tour {
        Tour {
            at: 0,
            stage: Stage::default(),
            home,
            before: Scene::default(),
            now: Scene::default(),
            pressed: false,
            done: [false; Trick::ALL.len()],
        }
    }

    pub fn home(&self) -> i64 {
        self.home
    }

    /// None once all have been shown.
    pub fn trick(&self) -> Option<Trick> {
        Trick::ALL.get(self.at).copied()
    }

    /// Which one it is, from 1.
    pub fn number(&self) -> usize {
        self.at + 1
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn is_done(&self, trick: Trick) -> bool {
        let at = Trick::ALL.iter().position(|one| *one == trick);
        at.is_some_and(|at| self.done[at])
    }

    /// How many the person did.
    pub fn count(&self) -> usize {
        self.done.iter().filter(|done| **done).count()
    }

    /// Whether the keys were pressed, and nothing has come of it so far.
    pub fn is_waited_for(&self) -> bool {
        self.stage == Stage::Asked && self.pressed
    }

    /// Whether `scene` is what the shortcut begins with, so that the keys can be asked for.
    pub fn can_begin(&self, scene: &Scene) -> bool {
        match self.trick() {
            None => true,
            // One is closed, and the other is there to see where it comes back.
            Some(Reopen) => {
                scene.open.is_none()
                    && scene.here == self.home
                    && scene.windows.len() == WINDOWS
                    && scene.count(Place::Closed) == 1
            }
            Some(trick) if trick.needs_order() => scene.is_in_order(self.home),
            Some(_) => scene.is_in_reach(),
        }
    }

    /// Everything is where it begins: the keys are asked for now.
    pub fn begin(&mut self, scene: Scene) {
        self.stage = Stage::Asked;
        self.pressed = false;
        self.before = scene.clone();
        self.now = scene;
    }

    /// The same once more from the beginning, as its keys are others now, or a practice window went.
    pub fn again(&mut self) {
        self.stage = Stage::Preparing;
        self.pressed = false;
    }

    /// The person pressed the keys of the shortcut with this name.
    pub fn pressed(&mut self, shortcut: &str) {
        if self.stage == Stage::Asked && self.trick().is_some_and(|t| t.shortcut() == shortcut) {
            self.pressed = true;
            self.look();
        }
    }

    /// Takes in how the desktop is. Whether the stage is another one now.
    pub fn show(&mut self, scene: Scene) -> bool {
        let before = self.stage;
        self.now = scene;
        self.look();
        self.stage != before
    }

    fn look(&mut self) {
        if self.stage == Stage::Asked && self.pressed && self.has_happened() {
            self.done[self.at] = true;
            self.stage = Stage::Back;
        }
        if self.stage == Stage::Back && self.is_back() {
            self.stage = Stage::Done;
        }
    }

    /// Whether what the keys do is there to see.
    fn has_happened(&self) -> bool {
        let (before, now) = (&self.before, &self.now);
        let was = |window: &Practice| before.windows.iter().find(|w| w.address == window.address);
        match self.trick() {
            None => false,
            Some(Card) => now.open == Some(Surface::Card),
            Some(Apps) => now.open == Some(Surface::Apps),
            Some(Map) => now.open == Some(Surface::Map),
            // While one is dragged it floats, and the other has all the room.
            Some(Move) => {
                !now.any(|w| w.floating)
                    && (now.lie() != before.lie()
                        || now.any(|w| was(w).is_some_and(|old| old.place != w.place)))
            }
            Some(Fill) => now.any(|w| w.filled),
            Some(Hide) => now.count(Place::Hidden) > 0,
            Some(Workspace) => now.here != before.here,
            Some(Take) => now.any(|w| {
                w.place == Place::On(now.here) && was(w).is_some_and(|old| old.place != w.place)
            }),
            Some(Close) => now.count(Place::Closed) > 0,
            Some(Reopen) => {
                now.windows.len() == before.windows.len() && now.count(Place::Closed) == 0
            }
        }
    }

    /// Whether all is as before, or there is no way back to try.
    fn is_back(&self) -> bool {
        match self.trick() {
            Some(Card | Apps | Map) => self.now.open.is_none(),
            Some(Fill) => !self.now.any(|w| w.filled),
            Some(Hide) => self.now.count(Place::Hidden) == 0,
            Some(Workspace) => self.now.here == self.before.here,
            _ => true,
        }
    }

    /// What is said once the keys did it. `back` is how the keys are called that lead back to the practice windows'
    /// workspace, if there are any.
    pub fn praise(&self, back: Option<&str>) -> String {
        let trick = self.trick();
        if self.stage == Stage::Done {
            return match trick {
                Some(Take) => {
                    format!(
                        "You are on workspace {} now, and so is the window.",
                        self.now.here
                    )
                }
                Some(Close) => "Closed. Now have it back.".into(),
                Some(Reopen) => "There it is again, where it was.".into(),
                _ => "Well done.".into(),
            };
        }
        match trick {
            Some(Card | Apps | Map) => "There it is. The same keys close it, or Escape.".into(),
            Some(Fill) => "It has all the room now. The same keys put it back.".into(),
            Some(Hide) => "It is hidden. Click its icon in the bar to bring it back.".into(),
            Some(Workspace) => {
                let here = format!("This is workspace {}.", self.now.here);
                match back {
                    Some(keys) => format!("{here} {keys} takes you back to the practice windows."),
                    None => here,
                }
            }
            _ => String::new(),
        }
    }

    /// On to the next, whether this one was done or not. False when that was the last.
    pub fn advance(&mut self) -> bool {
        self.at = (self.at + 1).min(Trick::ALL.len());
        self.again();
        self.trick().is_some()
    }

    pub fn can_go_back(&self) -> bool {
        self.at > 0
    }

    pub fn back(&mut self) {
        self.at = self.at.saturating_sub(1);
        self.again();
    }
}

/// What the last page says.
pub const END: &str = "The tour is over";
pub const AFTER: &str =
    "Every shortcut is in Settings, under Shortcuts, and can be changed there at any time.";
/// The agent has no way of its own to change one: in the settings its clicks and keys wait for a yes.
pub const AGENT: &str = "You can also ask the agent: it knows your shortcuts, and can open that page and help you change one. It \
                         needs your yes for each step there.";

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: i64 = 4;

    fn window(address: u64, at: i32) -> Practice {
        Practice {
            address,
            place: Place::On(HOME),
            filled: false,
            floating: false,
            at: [at, 0],
        }
    }

    fn order() -> Scene {
        Scene {
            here: HOME,
            windows: vec![window(1, 0), window(2, 500)],
            open: None,
        }
    }

    /// A tour that asks for `trick`.
    fn at(trick: Trick) -> Tour {
        let mut tour = Tour::new(HOME);
        while tour.trick() != Some(trick) {
            assert!(tour.advance());
        }
        let mut scene = order();
        if trick == Reopen {
            scene.windows[0].place = Place::Closed;
        }
        assert!(tour.can_begin(&scene));
        tour.begin(scene);
        tour
    }

    /// What `trick` leads to.
    fn happened(trick: Trick) -> Scene {
        let mut scene = order();
        let first = &mut scene.windows[0];
        match trick {
            Card => scene.open = Some(Surface::Card),
            Apps => scene.open = Some(Surface::Apps),
            Map => scene.open = Some(Surface::Map),
            Move => first.at = [0, 300],
            Fill => first.filled = true,
            Hide => first.place = Place::Hidden,
            Workspace => scene.here = 5,
            Take => {
                first.place = Place::On(5);
                scene.here = 5;
            }
            Close => first.place = Place::Closed,
            Reopen => {}
        }
        scene
    }

    #[test]
    fn each_counts_only_when_the_keys_were_pressed_and_it_happened() {
        for trick in Trick::ALL {
            let mut tour = at(trick);
            // By itself, or by the agent.
            assert!(!tour.show(happened(trick)), "{trick:?}");
            assert_eq!(tour.stage(), Stage::Asked);
            // The keys, and nothing came of it so far.
            let mut tour = at(trick);
            tour.pressed("lock");
            assert!(!tour.is_waited_for());
            tour.pressed(trick.shortcut());
            assert!(tour.is_waited_for() && !tour.is_done(trick), "{trick:?}");
            assert!(tour.show(happened(trick)), "{trick:?}");
            assert!(tour.is_done(trick) && !tour.is_waited_for());
            assert!(!tour.praise(None).is_empty(), "{trick:?}");
            // Or first one and then the other.
            let mut tour = at(trick);
            tour.show(happened(trick));
            tour.pressed(trick.shortcut());
            assert!(tour.is_done(trick), "{trick:?}");
        }
    }

    #[test]
    fn what_has_a_way_back_waits_for_it() {
        for trick in Trick::ALL {
            let mut tour = at(trick);
            tour.pressed(trick.shortcut());
            tour.show(happened(trick));
            let waits = matches!(trick, Card | Apps | Map | Fill | Hide | Workspace);
            let stage = if waits { Stage::Back } else { Stage::Done };
            assert_eq!(tour.stage(), stage, "{trick:?}");
            if waits {
                tour.show(order());
                assert_eq!(tour.stage(), Stage::Done, "{trick:?}");
            }
        }
        let mut tour = at(Workspace);
        tour.pressed("workspace");
        tour.show(happened(Workspace));
        assert_eq!(
            tour.praise(Some("Super + 4")),
            "This is workspace 5. Super + 4 takes you back to the practice windows."
        );
    }

    #[test]
    fn a_window_that_is_still_dragged_has_not_moved() {
        let mut tour = at(Move);
        tour.pressed("move");
        let mut dragged = order();
        dragged.windows[0].floating = true;
        dragged.windows[0].at = [40, 60];
        dragged.windows[1].at = [0, 0];
        assert!(!tour.show(dragged));
        // Let go where it was, and with less room for both.
        assert!(!tour.show(order()));
        let mut lower = order();
        lower.windows.iter_mut().for_each(|w| w.at[1] += 20);
        assert!(!tour.show(lower));
        assert!(tour.show(happened(Move)));
    }

    #[test]
    fn it_begins_only_with_everything_in_its_place() {
        let mut tour = Tour::new(HOME);
        assert!(tour.can_begin(&order()));
        for trick in Trick::ALL {
            if !matches!(trick, Move | Reopen) {
                assert!(!tour.can_begin(&happened(trick)), "{trick:?}");
            }
        }
        let mut missing = order();
        missing.windows.pop();
        assert!(!tour.can_begin(&missing));
        while tour.trick() != Some(Map) {
            tour.advance();
        }
        // The map is worth more with windows on two workspaces.
        assert!(tour.can_begin(&happened(Take)));
        assert!(!tour.can_begin(&happened(Hide)));
        tour.advance();
        assert!(!tour.can_begin(&happened(Take)));
    }

    #[test]
    fn it_goes_on_and_back_and_ends() {
        let mut tour = Tour::new(HOME);
        assert!(!tour.can_go_back());
        for number in 1..=Trick::ALL.len() {
            assert_eq!((tour.number(), tour.stage()), (number, Stage::Preparing));
            assert_eq!(tour.advance(), number < Trick::ALL.len());
        }
        assert_eq!((tour.trick(), tour.count()), (None, 0));
        assert!(!tour.advance());
        tour.back();
        assert_eq!(tour.trick(), Some(Reopen));
        // What was done stays so.
        let mut tour = at(Fill);
        tour.pressed("maximize");
        tour.show(happened(Fill));
        tour.back();
        tour.advance();
        assert!(tour.is_done(Fill) && tour.count() == 1);
        assert_eq!(tour.stage(), Stage::Preparing);
    }

    #[test]
    fn every_shortcut_is_one_of_the_configurations() {
        let files = [
            include_str!("../../../config/hypr/skyarch.lua"),
            include_str!("../../../config/hypr/hyprland.lua"),
        ];
        for trick in Trick::ALL {
            let name = trick.shortcut();
            let named = ["M.bind(\"", "arrange(\"", "\nbind(\""];
            let is = |file: &&str| {
                named
                    .iter()
                    .any(|bind| file.contains(&format!("{bind}{name}\"")))
            };
            assert!(files.iter().any(is), "{name}");
        }
    }
}
