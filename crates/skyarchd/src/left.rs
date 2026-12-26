//! What the agent typed at a terminal's password prompt and nobody has entered yet.
//!
//! A prompt may end on its own, by a time limit or as its program is stopped, and leaves what was
//! typed in the terminal's input. The next program there gets it: a shell takes the password for a
//! command line, and Enter runs it. So it is remembered from its first character on where it was
//! typed and what asked for it there. Until Enter follows at that same prompt, or a key that clears
//! the line, nothing else is done in that pane once the prompt is another one, or none.
//!
//! The text itself isn't kept.

use std::path::Path;

use skyarch_hypr::{Address, Window};
use skyarch_wayland::{KeyCombo, Modifiers};

use crate::chats::Stopped;
use crate::kitty::{Asks, Pane};

/// What the audit log says of what is refused after such a prompt.
pub const ENDED: &str = "a password prompt ended before what was typed there was entered";

/// The prompts with text of the agent's that wasn't entered. Kept from one request to the next, as
/// the text is.
#[derive(Default)]
pub struct Left(Vec<Prompt>);

struct Prompt {
    /// The window it was typed in: of several kitty windows, which pane is whose may be unknown.
    window: Address,
    kitty: i64,
    /// As it was before the first character.
    pane: Pane,
}

impl Prompt {
    /// Whether it is one that keys for `window` may reach, where they reach one of the panes `now`.
    fn reached(&self, window: &Window, now: &[Pane]) -> bool {
        self.kitty == window.pid
            && now.iter().any(|pane| pane.id == self.pane.id)
            && (now.len() == 1 || self.window == window.address)
    }
}

impl Left {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether text was left in the kitty that `window` is of, in any pane: what goes there has to be
    /// checked.
    pub fn in_kitty(&self, window: &Window) -> bool {
        self.0.iter().any(|p| p.kitty == window.pid)
    }

    /// Text is about to be typed in `window`, where it reaches one of the panes `now`. Those that
    /// ask for a password, or may, are returned.
    pub fn typing(&mut self, window: &Window, now: &[Pane]) -> Vec<Pane> {
        self.0
            .retain(|p| Path::new(&format!("/proc/{}", p.kitty)).exists());
        let asking = now.iter().filter(|pane| pane.asks != Asks::No);
        let asking: Vec<Pane> = asking.cloned().collect();
        for pane in &asking {
            let known = |p: &Prompt| {
                (p.window, p.kitty, p.pane.id) == (window.address, window.pid, pane.id)
            };
            if !self.0.iter().any(known) {
                self.0.push(Prompt {
                    window: window.address,
                    kitty: window.pid,
                    pane: pane.clone(),
                });
            }
        }
        asking
    }

    /// Refuses input for `window`, which reaches one of the panes `now` (`None`: kitty doesn't
    /// tell), once a prompt there ended with text left, or where that can't be told. `at_prompt`
    /// says that the input was judged to go to a password prompt: one has to be there.
    pub fn check(
        &self,
        window: &Window,
        now: Option<&[Pane]>,
        at_prompt: bool,
    ) -> Result<(), Stopped> {
        let typed = self.in_kitty(window);
        // None of kitty's panes either: its socket is gone, and it had one when this was typed.
        let Some(now) = now.filter(|now| !(typed && now.is_empty())) else {
            return match at_prompt || typed {
                true => Err(unsure()),
                false => Ok(()),
            };
        };
        let mut left = self.0.iter().filter(|p| p.reached(window, now));
        let waits = |p: &Prompt| now.iter().any(|pane| p.pane.waits_still(pane));
        if left.any(|p| !waits(p)) {
            return Err(ended());
        }
        if at_prompt && now.iter().all(|pane| pane.asks == Asks::No) {
            return Err(Stopped::changed(
                "the password prompt has ended",
                "not done: the password prompt there has ended. Look again before you go on".into(),
            ));
        }
        Ok(())
    }

    /// The line in `window` was entered or cleared, in one of the panes `now`.
    pub fn over(&mut self, window: &Window, now: &[Pane]) {
        self.0.retain(|p| !p.reached(window, now));
    }
}

/// Whether `combo` empties the line typed so far, at a shell as at a password prompt.
pub fn clears(combo: KeyCombo) -> bool {
    ["ctrl+u", "ctrl+c"].iter().any(|key| is(combo, key))
}

/// Whether `combo` clears it by cutting it off, which a shell can put back (ctrl+y).
pub fn cuts(combo: KeyCombo) -> bool {
    is(combo, "ctrl+u")
}

/// Whether `combo` enters the line at a password prompt.
pub fn enters(combo: KeyCombo) -> bool {
    // With Shift or Alt too; with Ctrl or Super it may be a shortcut of the terminal's.
    let enter = "enter"
        .parse::<KeyCombo>()
        .is_ok_and(|k| k.keysym == combo.keysym);
    (enter && (Modifiers::SHIFT | Modifiers::ALT).contains(combo.modifiers))
        || ["ctrl+j", "ctrl+m"].iter().any(|key| is(combo, key))
}

fn is(combo: KeyCombo, key: &str) -> bool {
    key.parse() == Ok(combo)
}

/// `text` with each newline a part of its own, as what comes before one has to be there when the
/// prompt is looked at again.
pub fn parts(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(ends_line).flat_map(|line| {
        let (before, end) = line.split_at(line.trim_end_matches(ends_line).len());
        [before, end].into_iter().filter(|part| !part.is_empty())
    })
}

/// Whether `c` typed is Enter.
pub fn ends_line(c: char) -> bool {
    matches!(c, '\n' | '\r')
}

/// The prompt that text was typed at isn't there any more.
pub fn ended() -> Stopped {
    Stopped::changed(
        ENDED,
        "refused: the password prompt there ended before what was typed was entered, so that text \
         may still be in the terminal's input, where Enter would run it as a command. Clear the \
         line first with the key ctrl+u or ctrl+c, then look at what is there"
            .into(),
    )
}

fn unsure() -> Stopped {
    Stopped::changed(
        ENDED,
        "refused: the terminal doesn't tell whether the password prompt there still waits, and \
         what is typed or entered could run as a command. Clear the line first with the key ctrl+u \
         or ctrl+c, then look at what is there"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMPT: &[(u64, &str)] = &[(41, "timeout"), (42, "python3")];
    const SHELL: &[(u64, &str)] = &[(40, "bash")];

    /// A window of the kitty that this test's own process stands for.
    fn window(address: u64) -> Window {
        serde_json::from_value(serde_json::json!({
            "address": format!("0x{address:x}"), "mapped": true, "hidden": false,
            "at": [0, 0], "size": [800, 600], "workspace": { "id": 1, "name": "1" },
            "floating": false, "monitor": 0, "class": "kitty", "title": "~",
            "initialClass": "kitty", "initialTitle": "kitty", "pid": std::process::id(),
            "xwayland": false, "fullscreen": 0, "focusHistoryID": 0,
        }))
        .unwrap()
    }

    fn asking(id: u64, programs: &[(u64, &str)]) -> Pane {
        Pane::test(id, Asks::Password, programs)
    }

    fn shell(id: u64) -> Pane {
        Pane::test(id, Asks::No, SHELL)
    }

    fn logged(refused: Result<(), Stopped>) -> Option<&'static str> {
        let stopped = refused.expect_err("it is refused");
        assert!(stopped.changed);
        stopped.logged
    }

    /// Text typed at the prompt in pane 1 of window 1.
    fn typed() -> Left {
        let mut left = Left::default();
        assert_eq!(left.typing(&window(1), &[asking(1, PROMPT)]).len(), 1);
        left
    }

    #[test]
    fn nothing_goes_to_the_shell_after_a_prompt_that_ended() {
        let mut left = typed();
        let window = window(1);
        // While it waits, more text and Enter are for it.
        assert!(
            left.check(&window, Some(&[asking(1, PROMPT)]), true)
                .is_ok()
        );
        // The shell is back, in between two programs, or the next prompt is there.
        let between = Pane::test(1, Asks::Maybe("a shell"), SHELL);
        let next = asking(1, &[(50, "sudo")]);
        // One of the two programs left.
        let part = asking(1, &PROMPT[..1]);
        // The same program, which now shows what is typed, or became another one.
        let shows = Pane::test(1, Asks::No, PROMPT);
        let other = asking(1, &[PROMPT[0], (42, "sh")]);
        // Programs that aren't told.
        let untold = asking(1, &[]);
        for now in [shell(1), between, next, part, shows, other, untold] {
            assert_eq!(
                logged(left.check(&window, Some(&[now]), false)),
                Some(ENDED)
            );
        }
        // Nor does kitty answer.
        assert_eq!(logged(left.check(&window, None, false)), Some(ENDED));
        assert_eq!(logged(left.check(&window, Some(&[]), false)), Some(ENDED));
        // It stays so until the line is cleared.
        assert!(left.typing(&window, &[shell(1)]).is_empty());
        assert!(left.check(&window, Some(&[shell(1)]), false).is_err());
        left.over(&window, &[shell(1)]);
        assert!(left.is_empty());
        assert!(left.check(&window, Some(&[shell(1)]), false).is_ok());
        assert!(left.check(&window, None, false).is_ok());
    }

    #[test]
    fn the_refusal_says_what_to_do_and_not_what_was_typed() {
        for stopped in [ended(), unsure()] {
            assert!(stopped.why.contains("ctrl+u") && stopped.why.contains("ctrl+c"));
            assert_eq!(stopped.logged, Some(ENDED));
        }
    }

    #[test]
    fn an_ordinary_sudo_goes_on() {
        let sudo = asking(1, &[(60, "sudo")]);
        let window = window(1);
        let mut left = Left::default();
        // A wrong password, then the same sudo asks again, then the right one.
        for _ in 0..2 {
            left.typing(&window, std::slice::from_ref(&sudo));
            assert!(
                left.check(&window, Some(std::slice::from_ref(&sudo)), true)
                    .is_ok()
            );
            left.over(&window, std::slice::from_ref(&sudo));
        }
        assert!(left.check(&window, Some(&[shell(1)]), false).is_ok());
        // Ctrl+C at the prompt.
        left.typing(&window, std::slice::from_ref(&sudo));
        left.over(&window, &[sudo]);
        assert!(left.check(&window, Some(&[shell(1)]), false).is_ok());
    }

    #[test]
    fn what_was_approved_for_a_prompt_needs_one() {
        let left = Left::default();
        let window = window(1);
        let gone = left.check(&window, Some(&[shell(1)]), true);
        assert_eq!(logged(gone), Some("the password prompt has ended"));
        assert!(left.check(&window, None, true).is_err());
        assert!(
            left.check(&window, Some(&[asking(1, PROMPT)]), true)
                .is_ok()
        );
    }

    #[test]
    fn another_pane_or_window_isnt_affected() {
        let mut left = typed();
        // Another tab is in front, and another window of the same kitty.
        assert!(left.check(&window(1), Some(&[shell(2)]), false).is_ok());
        assert!(left.check(&window(2), Some(&[shell(3)]), false).is_ok());
        // Which pane is reached has to be read for each of them, but not for another kitty.
        assert!(left.in_kitty(&window(1)) && left.in_kitty(&window(2)));
        let mut other = window(4);
        other.pid += 1;
        assert!(!left.in_kitty(&other));
        // Clearing the line there leaves this one.
        left.over(&window(1), &[shell(2)]);
        assert!(left.check(&window(1), Some(&[shell(1)]), false).is_err());
        // Which window has which pane can't be told: the text went to window 1.
        let either = [shell(1), shell(3)];
        assert!(left.check(&window(1), Some(&either), false).is_err());
        assert!(left.check(&window(2), Some(&either), false).is_ok());
        left.over(&window(2), &either);
        assert!(!left.is_empty());
        left.over(&window(1), &either);
        assert!(left.is_empty());
    }

    #[test]
    fn a_shell_is_typed_in_as_ever() {
        let mut left = Left::default();
        assert!(left.typing(&window(1), &[shell(1)]).is_empty());
        assert!(left.is_empty());
        // Another program's window has no panes.
        assert!(left.check(&window(1), Some(&[]), false).is_ok());
    }

    #[test]
    fn keys_that_enter_or_clear_the_line_are_known() {
        let key = |name: &str| name.parse::<KeyCombo>().unwrap();
        for name in ["ctrl+u", "ctrl+c"] {
            assert!(clears(key(name)) && !enters(key(name)), "{name}");
        }
        assert!(cuts(key("ctrl+u")) && !cuts(key("ctrl+c")));
        for name in ["enter", "return", "shift+enter", "ctrl+j", "ctrl+m"] {
            assert!(enters(key(name)) && !clears(key(name)), "{name}");
        }
        // Ctrl+O runs the line in bash; Ctrl+Shift+Enter opens a pane in kitty.
        for name in [
            "ctrl+o",
            "ctrl+d",
            "ctrl+shift+enter",
            "ctrl+shift+c",
            "u",
            "escape",
        ] {
            assert!(!enters(key(name)) && !clears(key(name)), "{name}");
        }
    }

    #[test]
    fn a_newline_is_looked_at_on_its_own() {
        let parts = |text| parts(text).collect::<Vec<_>>();
        assert_eq!(parts("né pass\n"), ["né pass", "\n"]);
        assert_eq!(parts("pass"), ["pass"]);
        assert_eq!(parts("a\r\nb"), ["a", "\r", "\n", "b"]);
        assert_eq!(parts("\n"), ["\n"]);
        assert!(parts("").is_empty());
    }
}
