//! What zsh's line editor tells of itself with skyarch's settings (`config/zsh/agent.zsh`): how much is typed, and
//! how much of what stands on the line is only suggested, in grey. On the screen the two look alike.
//!
//! It comes as a variable of kitty's pane, which any program that prints there can set. So it counts only while the
//! pane's own shell is in front at its prompt, and with that shell's process in it: the shell sets it anew
//! as it goes to its prompt.

use serde_json::Value;

/// Asks it to take the suggestion away, tell of itself and remember the line.
pub const LOOK: &str = "\u{1b}[7117~";
/// Has it run the line, if that is still the one it remembered.
pub const RUN: &str = "\u{1b}[7118~";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zle {
    /// How many characters are typed.
    pub typed: usize,
    /// How many of them are after the cursor.
    pub after: usize,
    /// How many are suggested behind them.
    pub grey: usize,
    /// What is typed goes into the line: it isn't vi's command mode or a menu.
    pub inserts: bool,
    /// It reads a new command, and not the rest of one.
    pub starts: bool,
    /// How often it was asked.
    pub looked: u64,
}

impl Zle {
    /// What the shell in `pane` tells, by kitty's description of it.
    pub fn of(pane: &Value) -> Option<Zle> {
        let shell = pane["pid"].as_u64()?;
        let in_front = pane["foreground_processes"].as_array()?;
        let alone = !in_front.is_empty() && in_front.iter().all(|p| p["pid"] == shell);
        if pane["at_prompt"] != true || !alone {
            return None;
        }
        let words = pane["user_vars"]["skyarch_zle"].as_str()?;
        let words: Vec<&str> = words.split_whitespace().collect();
        let [process, typed, after, grey, keymap, context, looked] = words[..] else {
            return None;
        };
        let zle = Zle {
            typed: typed.parse().ok()?,
            after: after.parse().ok()?,
            grey: grey.parse().ok()?,
            inserts: matches!(keymap, "main" | "emacs" | "viins"),
            starts: context == "start",
            looked: looked.parse().ok()?,
        };
        (process.parse() == Ok(shell) && zle.after <= zle.typed).then_some(zle)
    }

    /// Whether nothing is typed and a command can be.
    pub fn is_empty(&self) -> bool {
        self.typed == 0 && self.inserts && self.starts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_shell_at_its_prompt_is_believed() {
        let pane = |said: &str| {
            json!({
                "pid": 70, "at_prompt": true, "user_vars": { "skyarch_zle": said },
                "foreground_processes": [{ "pid": 70, "cmdline": ["/usr/bin/zsh"] }],
            })
        };
        let told = Zle::of(&pane("70 7 2 9 main start 3 ")).unwrap();
        assert_eq!(
            (told.typed, told.after, told.grey, told.looked),
            (7, 2, 9, 3)
        );
        assert!(told.inserts && told.starts && !told.is_empty());
        assert!(Zle::of(&pane("70 0 0 0 main start 0")).unwrap().is_empty());
        for other in ["70 0 0 0 vicmd start 0", "70 0 0 0 main cont 0"] {
            assert!(!Zle::of(&pane(other)).unwrap().is_empty(), "{other}");
        }
        // Another process', and nonsense.
        for said in [
            "71 0 0 0 main start 0",
            "70 1 2 0 main start 0",
            "70 -1 0 0 main start 0",
            "70 0 0 0 main start",
            "",
        ] {
            assert_eq!(Zle::of(&pane(said)), None, "{said}");
        }
        let mut busy = pane("70 0 0 0 main start 0");
        busy["at_prompt"] = json!(false);
        assert_eq!(Zle::of(&busy), None);
        let mut ssh = pane("70 0 0 0 main start 0");
        ssh["foreground_processes"] = json!([{ "pid": 71, "cmdline": ["ssh", "server"] }]);
        assert_eq!(Zle::of(&ssh), None);
    }
}
