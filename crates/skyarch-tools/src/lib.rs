//! The agent's action types and the control protocol that carries them.
//!
//! One tool set serves every caller: the command-line tool, the local grammar, the model path and,
//! later, extensions and developer-mode MCP. Each action is a typed value, so a request is either a
//! valid action or rejected before anything happens. The JSON schemas sent to the model arrive in
//! step 8.

pub mod control;
pub mod grammar;
pub mod settings;
pub mod terminal;
pub mod web;

use serde::{Deserialize, Serialize};
use skyarch_skills::SkillKind;

/// The highest number of a workspace the agent goes to.
pub const MAX_WORKSPACE: u32 = 99;

/// Something the agent does to the desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Type text into the focused window.
    Type {
        /// The text; newline is Enter and tab is Tab (which the policy lets only a terminal have).
        text: String,
    },
    /// Press key combinations in order, such as `ctrl+l` or `enter`. They reach the focused
    /// application only, never the compositor's key bindings.
    Key {
        /// The combinations.
        combos: Vec<String>,
    },
    /// Move the pointer to a position in layout coordinates.
    Move {
        /// Where.
        at: Point,
    },
    /// Click, at a position if given, otherwise where the pointer is.
    Click {
        /// Where.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Point>,
        /// Which button.
        #[serde(default)]
        button: MouseButton,
        /// Twice, as fast as opens what is there.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        double: bool,
    },
    /// Drag: press a button at one position, move to another, release there.
    Drag {
        /// Where the press is.
        from: Point,
        /// Where the release is.
        to: Point,
        /// Which button.
        #[serde(default)]
        button: MouseButton,
    },
    /// Use a control of the focused window, picked from its accessibility tree: the agent carries
    /// it out the way a screen reader does (the control's own action, such as a button's press, or
    /// keyboard focus for a text field) and clicks at `at` where that can't be done. Sent by a
    /// client, without the agent's tree, it is the click.
    Activate {
        /// The control in a few words, for the record: `button "Reload"`.
        control: String,
        /// Its middle, in layout coordinates: where the click goes if it comes to that.
        at: Point,
    },
    /// Launch an installed application and wait until its window is open and focused.
    Launch {
        /// A name or kind, such as `firefox` or `terminal`.
        query: String,
        /// Also wait until the screen stops changing.
        #[serde(default)]
        settle: bool,
    },
    /// Work in a window that is open, by its address (`0x…`): keys, text and controls go to it
    /// from then on. During a request the user's focus stays where it is; otherwise the window
    /// gets the focus.
    Focus {
        /// The window's address, as Hyprland gives it.
        window: String,
    },
    /// Close a window, by its address, as its own close button would: the application may ask
    /// something first, such as whether to save, and then it stays open.
    Close {
        /// The window's address, as Hyprland gives it.
        window: String,
    },
    /// Go to a workspace. For a request that asks for that it is shown, on the monitor the user is on: the
    /// only action of the agent's that moves what the user sees and where they type. For one that only says
    /// that something is there the agent goes alone.
    Workspace {
        /// Its number, from 1 to [`MAX_WORKSPACE`].
        number: u32,
    },
    /// Arrange the windows of the desktop: maximize, hide, float or tile one, give it a place and a size, or lay out
    /// several at once. The user's view stays where it is.
    Arrange(Arrange),
    /// Open a web address in the user's default browser (the app their `mimeapps.list` gives web
    /// links to), as a click on a link would, and wait until a window of it shows the page.
    Open {
        /// The address: `https://…` or `http://…`.
        url: String,
    },
    /// Change a setting of the computer (see [`settings`]): no window is touched.
    Set {
        /// The setting's key: `theme`, `wifi`.
        setting: String,
        /// The value, as the setting takes it: `dark`, `off`, `50`.
        value: String,
    },
    /// Put back the setting the agent changed last, as it was before.
    Revert,
    /// Save a skill the person taught, in their skills (see `skyarch_skills::save`), replacing
    /// one of the same ID.
    SaveSkill {
        /// The skill's ID: lowercase words joined by `-`.
        id: String,
        /// Its `SKILL.md`: the header between `---` lines, then the instructions.
        skill: String,
        /// Scripts its tools run, by file name.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scripts: Vec<Script>,
    },
    /// Run a tool of a skill that is on, confined (see `skyarch_skills::run`).
    Tool {
        /// The skill's ID.
        skill: String,
        /// The tool's name in the skill.
        tool: String,
        /// Its parameters, as the skill declares them.
        params: serde_json::Map<String, serde_json::Value>,
    },
    /// Install an app from Flathub, for this user only, or from Arch's repositories where Flathub
    /// doesn't have it. The person approves it, seeing what is known of it: nothing but its ID is
    /// asked for here.
    Install {
        /// The app's ID: `org.gimp.GIMP`.
        app: String,
    },
    /// Install a program with the script its maker gives for that, where neither Flathub nor Arch has it.
    /// The person approves it, seeing where the script comes from, and can read it.
    InstallScript {
        /// The program's name, as people call it: `Claude Code`.
        name: String,
        /// The script's address on the maker's own site: `https://…`.
        address: String,
        /// What the maker's command gives the script, if anything.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        arguments: Vec<String>,
    },
    /// Remove an app that Flatpak installed for this user, or one of Arch's repositories with the
    /// packages only it needed. The person approves it, seeing what goes and what stays.
    Remove {
        /// The app's ID: `org.gimp.GIMP`.
        app: String,
        /// Whether what it keeps in the person's home goes too: for good, or to the trash for an app
        /// of Arch's.
        #[serde(default)]
        data: bool,
    },
    /// Upgrade the system from Arch's repositories. The person approves it, seeing what changes.
    Upgrade,
    /// Run a command in the user's default terminal, where they see it and what it prints, and give what came
    /// of it (see [`terminal`]).
    Run {
        /// The command, as bash takes it.
        command: String,
        /// The folder it runs in, by its whole path; the home without one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        /// What it is for, in the agent's words: the person reads it, and nothing goes by it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        why: String,
        /// How many minutes it may take.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<u32>,
        /// The terminal it runs in: `new`, or a window's address; without one, that used last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<String>,
    },
    /// Start the person's developer agent in a terminal they see, with a task, and hear how it gets on: skyarch's own
    /// agent writes no code.
    Develop {
        /// What it is to do: an argument of the program's, which no shell reads.
        task: String,
        /// The project's folder, by its whole path; made if it isn't there.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        /// What it is for, in the agent's words: the person reads it, and nothing goes by it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        why: String,
        /// The task is a change to skyarch itself, whose source is then the folder.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        skyarch: bool,
        /// The task is to draw icons for the apps, for which there is a folder and a guide.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        icons: bool,
        /// The task is to write or change a skill of this kind, for which there are a folder and a guide too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skill: Option<SkillKind>,
    },
}

impl Action {
    /// The action's name, as in its JSON form.
    pub fn name(&self) -> &'static str {
        match self {
            Action::Type { .. } => "type",
            Action::Key { .. } => "key",
            Action::Move { .. } => "move",
            Action::Click { .. } => "click",
            Action::Drag { .. } => "drag",
            Action::Activate { .. } => "activate",
            Action::Launch { .. } => "launch",
            Action::Focus { .. } => "focus",
            Action::Close { .. } => "close",
            Action::Workspace { .. } => "workspace",
            Action::Arrange(_) => "arrange",
            Action::Open { .. } => "open",
            Action::Set { .. } => "set",
            Action::Revert => "revert",
            Action::Tool { .. } => "tool",
            Action::SaveSkill { .. } => "save_skill",
            Action::Install { .. } => "install",
            Action::InstallScript { .. } => "install_script",
            Action::Remove { .. } => "remove",
            Action::Upgrade => "upgrade",
            Action::Run { .. } => "run",
            Action::Develop { .. } => "develop",
        }
    }
}

/// What becomes of the windows ([`Action::Arrange`]). Windows are named by their addresses (`0x…`), and sizes are in
/// percent of the screen's room under the bars.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arrange {
    /// The window that `to`, `width` and `height` are for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// What becomes of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Spot>,
    /// Another window, which `to` is meant beside; without it a side is one of the whole workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<String>,
    /// Its width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u8>,
    /// Its height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u8>,
    /// The workspace it goes to first, or the one of the `columns`, from 1 to [`MAX_WORKSPACE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<u32>,
    /// All of the workspace at once: columns from the left, each with its windows from the top.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<Vec<String>>,
}

impl Arrange {
    /// The windows it names, each once.
    pub fn windows(&self) -> Vec<&str> {
        let mut all: Vec<&str> = Vec::new();
        let named = self.window.iter().chain(&self.beside);
        for window in named.chain(self.columns.iter().flatten()) {
            if !all.contains(&window.as_str()) {
                all.push(window);
            }
        }
        all
    }
}

/// What becomes of a window ([`Arrange::to`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    /// All of the room under the bar is its own.
    Maximized,
    /// Neither maximized nor hidden: as it was with the others.
    Normal,
    /// Out of sight; its icon in the bar brings it back.
    Hidden,
    /// Over the others, out of the layout.
    Floating,
    /// In the layout.
    Tiled,
    /// To the left of another, or at the left of the workspace.
    Left,
    /// To the right.
    Right,
    /// Above, or at the top.
    Top,
    /// Below, or at the bottom.
    Bottom,
    /// Floating in the middle.
    Center,
    /// Where the other one is, and that one here.
    Swap,
}

impl Spot {
    /// All of them.
    pub const ALL: [Spot; 11] = [
        Spot::Maximized,
        Spot::Normal,
        Spot::Hidden,
        Spot::Floating,
        Spot::Tiled,
        Spot::Left,
        Spot::Right,
        Spot::Top,
        Spot::Bottom,
        Spot::Center,
        Spot::Swap,
    ];

    /// Its name, as in the JSON form.
    pub fn name(self) -> &'static str {
        match self {
            Spot::Maximized => "maximized",
            Spot::Normal => "normal",
            Spot::Hidden => "hidden",
            Spot::Floating => "floating",
            Spot::Tiled => "tiled",
            Spot::Left => "left",
            Spot::Right => "right",
            Spot::Top => "top",
            Spot::Bottom => "bottom",
            Spot::Center => "center",
            Spot::Swap => "swap",
        }
    }

    /// The one of this name.
    pub fn parse(name: &str) -> Option<Spot> {
        Spot::ALL.into_iter().find(|spot| spot.name() == name)
    }
}

/// A file of a skill the agent saves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Script {
    /// Its name in the skill's directory: `unread.py`.
    pub name: String,
    /// What it holds.
    pub text: String,
}

/// A position in layout coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    /// Horizontal.
    pub x: i32,
    /// Vertical.
    pub y: i32,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    /// The left button.
    #[default]
    Left,
    /// The right button.
    Right,
    /// The middle button.
    Middle,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_have_a_stable_json_form() {
        let click = Action::Click {
            at: Some(Point { x: 10, y: 20 }),
            button: MouseButton::Left,
            double: false,
        };
        let json = serde_json::to_string(&click).unwrap();
        assert_eq!(
            json,
            r#"{"action":"click","at":{"x":10,"y":20},"button":"left"}"#
        );
        assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), click);
        let minimal: Action = serde_json::from_str(r#"{"action":"click"}"#).unwrap();
        assert_eq!(
            minimal,
            Action::Click {
                at: None,
                button: MouseButton::Left,
                double: false,
            }
        );
        assert!(serde_json::from_str::<Action>(r#"{"action":"format_disk"}"#).is_err());
        let drag: Action =
            serde_json::from_str(r#"{"action":"drag","from":{"x":1,"y":2},"to":{"x":30,"y":40}}"#)
                .unwrap();
        assert_eq!(
            drag,
            Action::Drag {
                from: Point { x: 1, y: 2 },
                to: Point { x: 30, y: 40 },
                button: MouseButton::Left
            }
        );
        let activate = Action::Activate {
            control: "button \"Reload\"".into(),
            at: Point { x: 150, y: 86 },
        };
        let json = serde_json::to_string(&activate).unwrap();
        assert_eq!(
            json,
            r#"{"action":"activate","control":"button \"Reload\"","at":{"x":150,"y":86}}"#
        );
        assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), activate);
        for (action, json) in [
            (
                Action::Workspace { number: 4 },
                r#"{"action":"workspace","number":4}"#,
            ),
            (
                Action::Close {
                    window: "0x10".into(),
                },
                r#"{"action":"close","window":"0x10"}"#,
            ),
            (
                Action::Arrange(Arrange {
                    window: Some("0x10".into()),
                    to: Some(Spot::Left),
                    width: Some(33),
                    ..Arrange::default()
                }),
                r#"{"action":"arrange","window":"0x10","to":"left","width":33}"#,
            ),
            (
                Action::Arrange(Arrange {
                    columns: vec![vec!["0x10".into()], vec!["0x20".into(), "0x30".into()]],
                    ..Arrange::default()
                }),
                r#"{"action":"arrange","columns":[["0x10"],["0x20","0x30"]]}"#,
            ),
            (
                Action::Install {
                    app: "org.gimp.GIMP".into(),
                },
                r#"{"action":"install","app":"org.gimp.GIMP"}"#,
            ),
            (
                Action::InstallScript {
                    name: "Claude Code".into(),
                    address: "https://claude.ai/install.sh".into(),
                    arguments: Vec::new(),
                },
                r#"{"action":"install_script","name":"Claude Code","address":"https://claude.ai/install.sh"}"#,
            ),
            (
                Action::Remove {
                    app: "org.gimp.GIMP".into(),
                    data: true,
                },
                r#"{"action":"remove","app":"org.gimp.GIMP","data":true}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&action).unwrap(), json);
            assert_eq!(serde_json::from_str::<Action>(json).unwrap(), action);
        }
        for spot in Spot::ALL {
            assert_eq!(serde_json::to_value(spot).unwrap(), spot.name());
            assert_eq!(Spot::parse(spot.name()), Some(spot));
        }
    }
}
