//! The other chats: those on this workspace in every prompt, so the agent leaves their windows
//! alone and knows what they do; all of them, on any workspace, by lookup.

use super::{Line, Provider, World, words};
use crate::chats::Chat;

/// The most other chats of the workspace on the status line.
const MAX_SIBLINGS: usize = 3;

#[derive(Debug)]
pub struct ChatsProvider;

impl Provider for ChatsProvider {
    fn name(&self) -> &'static str {
        "chats"
    }

    fn about(&self) -> &'static str {
        "the other chats with the agent, what each does and which windows it holds"
    }

    fn status(&self, world: &World<'_>) -> Option<Line> {
        let siblings = siblings(world);
        if siblings.is_empty() {
            return None;
        }
        let more = siblings.len().saturating_sub(MAX_SIBLINGS);
        let mut text =
            String::from("Other chats on this workspace (leave the windows they hold alone):");
        for chat in siblings.iter().take(MAX_SIBLINGS) {
            text += &format!("\n- {}", chat.line());
        }
        if more > 0 {
            text += &format!("\n({more} more: look up chats)");
        }
        let mut line = Line::block(self.name(), text);
        line.sensitive = true;
        Some(line)
    }

    fn lookup(&self, world: &World<'_>, query: &str) -> Vec<Line> {
        let wanted = words(query);
        others(world)
            .filter(|c| {
                let said = words(&format!(
                    "{} {} {}",
                    c.goal,
                    c.windows.join(" "),
                    c.chat.as_deref().unwrap_or("")
                ));
                wanted.iter().all(|w| said.contains(w) || *w == c.workspace)
            })
            .map(|c| {
                let mut line = Line::new(
                    self.name(),
                    format!("On workspace {}: {}", c.workspace, c.line()),
                );
                line.sensitive = true;
                line
            })
            .collect()
    }
}

/// The other chats of the workspace, running ones first, then the latest that ended.
fn siblings<'a>(world: &'a World<'_>) -> Vec<&'a Chat> {
    let mut siblings: Vec<&Chat> = others(world)
        .filter(|c| c.workspace_id == world.workspace)
        .collect();
    siblings.sort_by_key(|c| (!c.state.running(), std::cmp::Reverse(c.request)));
    siblings
}

/// Every chat but the one asking.
fn others<'a>(world: &'a World<'_>) -> impl Iterator<Item = &'a Chat> {
    world
        .chats
        .iter()
        .filter(move |c| Some(c.request) != world.request)
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use serde_json::json;
    use skyarch_apps::Apps;

    use super::*;
    use crate::chats::{Chats, State};

    fn chats() -> Vec<Chat> {
        let chats = Chats::default();
        chats.begin(1, Some("a"), (1, "1"), "summarize my inbox");
        chats.state(1, State::Acting);
        chats.windows(1, vec!["thunderbird".into()]);
        chats.begin(2, Some("b"), (1, "1"), "play some jazz");
        chats.begin(3, None, (2, "2"), "write the report");
        chats.finish(
            3,
            &Ok(json!({ "steps": [{ "said": "Opened LibreOffice" }] })),
        );
        chats.snapshot()
    }

    fn world<'a>(apps: &'a Apps, chats: &'a [Chat], request: u32) -> World<'a> {
        World {
            apps,
            windows: &[],
            workspace: 1,
            hyprland: None,
            now: SystemTime::now(),
            settings: None,
            chats,
            request: Some(request),
        }
    }

    #[test]
    fn a_chat_is_told_the_others_on_its_workspace() {
        let apps = Apps::default();
        let chats = chats();
        let line = ChatsProvider.status(&world(&apps, &chats, 2)).unwrap();
        assert_eq!(
            line.text,
            "Other chats on this workspace (leave the windows they hold alone):\n\
             - \"summarize my inbox\": acting, in thunderbird"
        );
        // Alone on its workspace: nothing to say.
        let mut alone = world(&apps, &chats, 3);
        alone.workspace = 2;
        assert_eq!(ChatsProvider.status(&alone), None);
    }

    #[test]
    fn a_lookup_finds_chats_on_any_workspace() {
        let apps = Apps::default();
        let chats = chats();
        let all = ChatsProvider.lookup(&world(&apps, &chats, 2), "");
        assert_eq!(all.len(), 2);
        let report = ChatsProvider.lookup(&world(&apps, &chats, 2), "report");
        assert_eq!(
            report[0].text,
            "On workspace 2: \"write the report\": done (Opened LibreOffice)"
        );
    }
}
