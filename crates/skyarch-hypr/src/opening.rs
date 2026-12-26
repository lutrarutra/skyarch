//! Where what is started opens: on the workspace where it was started. `skyarch.lua` sees to that in the
//! compositor (`skyarch_opens`), as the window may come much later, from a process that ran already.

use std::collections::BTreeSet;

use crate::{Instance, Monitor, Result, Window, lua_string};

/// The workspaces that keys lead to (Super + 1 to 0).
const KEYED: i64 = 10;

/// An application that is about to be started.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opening {
    /// The workspace, as window rules name it ([`crate::WorkspaceRef::rule`]).
    pub workspace: String,
    /// The classes its windows may have, in small letters.
    pub classes: Vec<String>,
    /// The new window takes no focus: the agent's.
    pub behind: bool,
    /// If it opens no other window, the one it has comes to this workspace.
    pub bring: bool,
    /// It is known to have one window only: that comes at once.
    pub alone: bool,
}

impl Opening {
    fn lua(&self) -> String {
        let classes: Vec<String> = self.classes.iter().map(|c| lua_string(c)).collect();
        format!(
            "skyarch_opens({{ workspace = {}, classes = {{ {} }}, behind = {}, bring = {}, alone = {} }})",
            lua_string(&self.workspace),
            classes.join(", "),
            self.behind,
            self.bring,
            self.alone
        )
    }
}

impl Instance {
    /// Says so right before the start. An error where Hyprland runs without skyarch's module: the window then
    /// opens wherever it does.
    pub fn opens(&self, opening: &Opening) -> Result<()> {
        if opening.classes.is_empty() || opening.workspace.is_empty() {
            return Ok(());
        }
        self.eval(&opening.lua())
    }
}

/// The workspace the person is on, as window rules name it: the one in use on the monitor in use, or the
/// special one that is over it.
pub fn present(monitors: &[Monitor]) -> Option<String> {
    let monitor = monitors.iter().find(|m| m.focused).or(monitors.first())?;
    let special = &monitor.special_workspace;
    special.rule().or_else(|| monitor.active_workspace.rule())
}

/// The workspace for something new, with the person on the one with the number `present`: that one if
/// nothing is on it; else the next after it without windows, or the first; else one more than there are.
/// A hidden window counts for the workspace it was hidden from, and one that another monitor shows isn't free,
/// nor one that is `busy` with something else.
pub fn next_free(monitors: &[Monitor], windows: &[Window], busy: &[i64]) -> i64 {
    let focused = monitors.iter().find(|m| m.focused).or(monitors.first());
    let present = focused.map_or(1, |m| m.active_workspace.id);
    let on = |w: &Window| w.workspace.hidden_from().unwrap_or(w.workspace.id);
    let mut taken: BTreeSet<i64> = windows.iter().filter(|w| w.mapped).map(on).collect();
    taken.extend(busy);
    if present > 0 && !taken.contains(&present) {
        return present;
    }
    let elsewhere = monitors.iter().filter(|m| !m.focused && !m.disabled);
    taken.extend(elsewhere.map(|m| m.active_workspace.id));
    let free = |id: &i64| !taken.contains(id);
    (present.max(0) + 1..=KEYED)
        .find(free)
        .or_else(|| (1..=KEYED).find(free))
        .or_else(|| (KEYED + 1..).find(free))
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(focused: bool, active: i64, special: &str) -> Monitor {
        let mut monitor: Monitor = serde_json::from_str::<Vec<Monitor>>(include_str!(
            "../tests/fixtures/hyprland-0.57.2/monitors.json"
        ))
        .unwrap()
        .remove(0);
        monitor.focused = focused;
        monitor.active_workspace.id = active;
        monitor.active_workspace.name = active.to_string();
        monitor.special_workspace.id = 0;
        monitor.special_workspace.name = special.into();
        monitor
    }

    fn windows(on: &[&str]) -> Vec<Window> {
        let one = serde_json::from_str::<Vec<Window>>(include_str!(
            "../tests/fixtures/hyprland-0.57.2/clients.json"
        ))
        .unwrap()
        .remove(0);
        let on = on.iter().map(|name| {
            let mut window = one.clone();
            window.mapped = true;
            window.workspace.id = name.parse().unwrap_or(0);
            window.workspace.name = (*name).into();
            window
        });
        on.collect()
    }

    #[test]
    fn the_next_free_workspace_comes_after_this_one_and_then_from_the_start() {
        let next = |at, on: &[&str]| next_free(&[monitor(true, at, "")], &windows(on), &[]);
        assert_eq!(next(1, &["1", "2", "4"]), 3);
        assert_eq!(next(3, &["1", "3", "4"]), 5);
        assert_eq!(next(10, &["1", "10"]), 2);
        // A hidden one's workspace isn't free, and this one is when nothing is on it.
        assert_eq!(next(1, &["1", "special:hidden-2-18"]), 3);
        assert_eq!(next(4, &["1", "2"]), 4);
        assert_eq!(next(4, &["special:hidden-4-18"]), 5);
        let all: Vec<String> = (1..=10).map(|id| id.to_string()).collect();
        let mut all: Vec<&str> = all.iter().map(String::as_str).collect();
        assert_eq!(next(4, &all), 11);
        all.push("11");
        assert_eq!(next(11, &all), 12);
    }

    #[test]
    fn what_another_monitor_shows_isnt_free() {
        let monitors = [monitor(false, 2, ""), monitor(true, 1, "")];
        assert_eq!(next_free(&monitors, &windows(&["1"]), &[]), 3);
        // An agent works on this one, which is empty, and on the one after the other monitor's.
        assert_eq!(next_free(&monitors, &windows(&[]), &[1, 3]), 4);
    }

    #[test]
    fn here_is_the_special_workspace_while_it_is_over_the_other() {
        assert_eq!(
            present(&[monitor(false, 2, ""), monitor(true, 3, "")]).unwrap(),
            "3"
        );
        let over = [monitor(true, 3, "special:magic")];
        assert_eq!(present(&over).unwrap(), "special:magic");
        let hidden = [monitor(true, 3, "special:hidden-5-1")];
        assert_eq!(present(&hidden).unwrap(), "5");
    }

    #[test]
    fn a_class_is_a_string_to_lua() {
        let opening = Opening {
            workspace: "3".into(),
            classes: vec!["a\" }) os.exit() --".into()],
            bring: true,
            ..Opening::default()
        };
        assert_eq!(
            opening.lua(),
            r#"skyarch_opens({ workspace = "3", classes = { "a\" }) os.exit() --" }, behind = false, bring = true, alone = false })"#
        );
    }
}
