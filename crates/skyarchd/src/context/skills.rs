//! The skills of the system agent, whichever program that is.
//!
//! The system skills that are on are named on the status line, loaded when a request says a trigger, offered
//! when a request names one or its app is focused, and read whole or by heading on lookup. Of the workflows only the
//! one that the person calls by name is told, and to whoever answers that. Nothing here knows of the developer skills,
//! which `skyarch agent begin` hands over.

use skyarch_skills::{Skill, SkillKind, State};

use super::{Line, Provider, World, has_phrase, words};

/// The most characters of a skill's instructions in one go; longer ones are read by heading.
pub const MAX_BODY: usize = 1500;
/// The most of one that the person calls by name, which nothing is left to look up of but in the longest.
const MAX_CALLED: usize = 6000;
/// The most skills named on the status line.
const MAX_NAMED: usize = 8;
/// The most skills offered for a request besides the one it triggers.
const MAX_OFFERED: usize = 3;

/// The system skills that are on, as consented to: those that the agent follows by itself.
pub fn on() -> Vec<Skill> {
    on_of(SkillKind::System)
}

/// The workflows that are on: only the person calls one.
pub fn workflows() -> Vec<Skill> {
    on_of(SkillKind::Workflow)
}

fn on_of(kind: SkillKind) -> Vec<Skill> {
    let state = State::load();
    skyarch_skills::find()
        .skills
        .into_iter()
        .filter(|skill| skill.kind == kind && state.is_on(skill))
        .collect()
}

/// The skill whose trigger the request's words say, the longest trigger winning, and that trigger.
pub fn triggered<'a>(skills: &'a [Skill], words: &[String]) -> Option<(&'a Skill, &'a str)> {
    skills
        .iter()
        .flat_map(|s| s.header.triggers.iter().map(move |t| (s, t.as_str())))
        .filter(|(_, trigger)| has_phrase(words, &super::words(trigger).join(" ")))
        .max_by_key(|(_, trigger)| trigger.len())
}

/// Whether the words name the skill: its name, or its ID read as words.
fn named(skill: &Skill, words: &[String]) -> bool {
    [&skill.header.name, &skill.id]
        .iter()
        .any(|name| has_phrase(words, &super::words(name).join(" ")))
}

/// The skill a lookup's query asks for, and the heading it names, if any: `morning-routine`,
/// `morning routine`, `morning-routine grouping`.
pub fn asked<'a>(skills: &'a [Skill], query: &str) -> Option<(&'a Skill, Option<String>)> {
    let query = query.trim().to_lowercase();
    skills.iter().find_map(|skill| {
        [skill.id.to_lowercase(), skill.header.name.to_lowercase()]
            .into_iter()
            .find_map(|key| {
                if query == key {
                    return Some((skill, None));
                }
                let rest = query.strip_prefix(&key)?.strip_prefix(' ')?.trim();
                Some((skill, Some(rest.to_string())))
            })
    })
}

/// What the model gets of a skill: its instructions, whole or cut with its headings named.
fn body(skill: &Skill, why: &str) -> Line {
    Line::block(
        "skills",
        format!(
            "Skill {} ({}){why}. Follow it:\n{}",
            skill.id,
            skill.header.name,
            skill.excerpt(MAX_BODY)
        ),
    )
}

/// What whoever answers gets of the workflows `ids` that the person calls by name (`/morning-routine`), in this order.
pub fn called(ids: &[String]) -> Vec<Line> {
    match ids {
        [] => Vec::new(),
        ids => called_of(&workflows(), ids),
    }
}

fn called_of(on: &[Skill], ids: &[String]) -> Vec<Line> {
    let one = |id: &String| {
        let Some(skill) = on.iter().find(|skill| skill.id == *id) else {
            // It was turned off or changed since they wrote that.
            return format!(
                "The user calls the skill {id} by name, but it is off now. Tell them so."
            );
        };
        format!(
            "Skill {} ({}), which the user calls by name with /{}. Follow it, as the rest of what they write \
             says:\n{}",
            skill.id,
            skill.header.name,
            skill.id,
            skill.excerpt(MAX_CALLED)
        )
    };
    let line = |text| Line {
        text,
        source: "skills",
        sensitive: false,
    };
    ids.iter().map(one).map(line).collect()
}

/// The tools of the workflows `ids` that are on, for an agent that calls them as `skill_tool`: empty when they have
/// none.
pub fn tools_of(ids: &[String]) -> String {
    match ids {
        [] => String::new(),
        ids => tools_among(&workflows(), ids),
    }
}

/// The same of the system skill whose trigger `request` says, which such an agent has in its context.
pub fn tools_for(request: &str) -> String {
    let on = on();
    triggered(&on, &words(request)).map_or_else(String::new, |(skill, _)| tools_with(&on, skill))
}

/// The same of the system skill that a lookup of `query` gives.
pub fn tools_looked_up(query: &str) -> String {
    let on = on();
    asked(&on, query).map_or_else(String::new, |(skill, _)| tools_with(&on, skill))
}

fn tools_with(on: &[Skill], skill: &Skill) -> String {
    tools_among(on, std::slice::from_ref(&skill.id))
}

fn tools_among(on: &[Skill], ids: &[String]) -> String {
    let called = ids
        .iter()
        .filter_map(|id| on.iter().find(|skill| skill.id == *id));
    let tools = called.flat_map(|skill| {
        skill.header.tools.iter().map(|tool| {
            let params = serde_json::to_string(&tool.params).unwrap_or_default();
            format!(
                "\n- skill {}, tool {}, params {params}: {}",
                skill.id, tool.name, tool.description
            )
        })
    });
    let tools: String = tools.collect();
    match tools.as_str() {
        "" => tools,
        _ => format!("Tools of theirs, which you run with skyarch's tool skill_tool:{tools}"),
    }
}

/// A skill offered but not loaded.
fn offer(skill: &Skill, why: &str) -> Line {
    Line::new(
        "skills",
        format!(
            "Skill {}{why}: {} (lookup skills {} for its steps)",
            skill.id, skill.header.description, skill.id
        ),
    )
}

/// Whether the focused window is one of the skill's apps.
fn for_focused(skill: &Skill, world: &World<'_>) -> bool {
    let Some(focused) = world.windows.iter().find(|w| w.has_focus()) else {
        return false;
    };
    let Some(app) = world.apps.for_window(&focused.class) else {
        return false;
    };
    let id = app.id.trim_end_matches(".desktop");
    skill.header.apps.iter().any(|a| a == id)
}

/// The skills that are on, from the user's files and the system's.
#[derive(Debug)]
pub struct SkillsProvider;

impl SkillsProvider {
    /// What a request's words call for, from `skills`.
    fn inject_from(&self, skills: &[Skill], world: &World<'_>, words: &[String]) -> Vec<Line> {
        let mut lines = Vec::new();
        let loaded = triggered(skills, words);
        if let Some((skill, trigger)) = loaded {
            lines.push(body(
                skill,
                &format!(", which the request asks for with {trigger:?}"),
            ));
        }
        let others = skills
            .iter()
            .filter(|s| loaded.is_none_or(|(l, _)| l.id != s.id));
        let by_name = others
            .clone()
            .filter(|s| named(s, words))
            .map(|s| offer(s, ""));
        let focused = others
            .filter(|s| !named(s, words) && for_focused(s, world))
            .map(|s| offer(s, ", for the focused app"));
        lines.extend(by_name.chain(focused).take(MAX_OFFERED));
        lines
    }

    fn lookup_in(&self, skills: &[Skill], query: &str) -> Vec<Line> {
        if let Some((skill, heading)) = asked(skills, query) {
            return match heading.and_then(|h| skill.section(&h).map(|s| (h, s))) {
                Some((heading, section)) => vec![Line::block(
                    self.name(),
                    format!("Skill {}, under {heading:?}:\n{section}", skill.id),
                )],
                None => vec![body(skill, "")],
            };
        }
        // Not one skill: those the query's words fit, or all.
        let query = words(query);
        let fits = |s: &&Skill| {
            let about = words(&format!(
                "{} {} {}",
                s.id, s.header.name, s.header.description
            ));
            query.iter().any(|q| about.contains(q))
        };
        let fitting: Vec<&Skill> = skills.iter().filter(fits).collect();
        let shown = if fitting.is_empty() {
            skills.iter().collect()
        } else {
            fitting
        };
        shown.into_iter().map(|s| offer(s, "")).collect()
    }
}

impl Provider for SkillsProvider {
    fn name(&self) -> &'static str {
        "skills"
    }

    fn about(&self) -> &'static str {
        "the skills the user taught: a skill's steps by its ID, or a part by its heading"
    }

    fn status(&self, _world: &World<'_>) -> Option<Line> {
        let skills = on();
        if skills.is_empty() {
            return None;
        }
        let mut names: Vec<String> = skills
            .iter()
            .take(MAX_NAMED)
            .map(|s| format!("{} ({})", s.id, s.header.name))
            .collect();
        if skills.len() > MAX_NAMED {
            names.push(format!("{} more", skills.len() - MAX_NAMED));
        }
        Some(Line::new(
            self.name(),
            format!(
                "Skills (lookup skills <ID> for one's steps): {}",
                names.join(", ")
            ),
        ))
    }

    fn inject(&self, world: &World<'_>, words: &[String]) -> Vec<Line> {
        self.inject_from(&on(), world, words)
    }

    fn lookup(&self, _world: &World<'_>, query: &str) -> Vec<Line> {
        self.lookup_in(&on(), query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyarch_apps::Apps;
    use skyarch_skills::Origin;
    use std::path::Path;
    use std::time::SystemTime;

    fn skill(id: &str, header: &str, body: &str) -> Skill {
        Skill::parse(
            id,
            SkillKind::System,
            Origin::User,
            Path::new("/nowhere"),
            &format!("---\n{header}\n---\n{body}"),
        )
        .unwrap()
    }

    fn skills() -> Vec<Skill> {
        vec![
            skill(
                "morning-routine",
                "name: Morning routine\ndescription: Summarizes the unread mail.\n\
                 triggers: [morning routine, good morning]",
                "Open the mail app.\n\n## Grouping\n\nToday, later, newsletters.",
            ),
            skill(
                "focus-mode",
                "name: Focus mode\ndescription: Closes chat apps.\ntriggers: [focus mode]",
                "Close Slack.",
            ),
            skill(
                "impress",
                "name: Slides\ndescription: Presenting with LibreOffice Impress.\n\
                 apps: [org.libreoffice.Impress]",
                "Page Down is the next slide.",
            ),
        ]
    }

    fn world(apps: &Apps) -> World<'_> {
        World {
            apps,
            windows: &[],
            workspace: 1,
            hyprland: None,
            settings: None,
            chats: &[],
            request: None,
            now: SystemTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_trigger_loads_the_skill_and_a_name_offers_it() {
        let apps = Apps::default();
        let skills = skills();
        let inject = |text: &str| SkillsProvider.inject_from(&skills, &world(&apps), &words(text));
        let lines = inject("Good morning!");
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].text.starts_with(
                "Skill morning-routine (Morning routine), which the request asks for with \"good morning\". Follow it:\nOpen the mail app."
            ),
            "{}",
            lines[0].text
        );
        let lines = inject("what does focus mode do");
        assert_eq!(lines.len(), 1, "a trigger loads it");
        let lines = inject("what can the slides skill do");
        assert_eq!(
            lines[0].text,
            "Skill impress: Presenting with LibreOffice Impress. (lookup skills impress for its steps)"
        );
        assert!(inject("open the mail").is_empty());
    }

    #[test]
    fn one_called_by_name_comes_whole_and_once() {
        let mut skills = skills();
        skills[0].body = "Read the mail.\n".repeat(150);
        let ids = ["morning-routine", "gone"].map(String::from);
        let lines = called_of(&skills, &ids);
        let first = &lines[0].text;
        assert!(first.starts_with(
            "Skill morning-routine (Morning routine), which the user calls by name with /morning-routine."
        ));
        assert!(first.ends_with(skills[0].body.trim_end()) || first.contains(&skills[0].body));
        assert!(lines[1].text.contains("gone by name, but it is off now"));
    }

    #[test]
    fn another_agent_is_told_the_tools_of_one_that_is_called() {
        let with = skill(
            "mail",
            "name: Mail\ndescription: d\ntools:\n  - name: unread\n    description: The unread mail.\n    \
             run: [/usr/bin/python3, unread.py]\n    params: { folder: string }",
            "b",
        );
        let mut skills = skills();
        skills.push(with);
        let of = |id: &str| tools_among(&skills, &[id.to_owned()]);
        assert_eq!(of("focus-mode"), "");
        assert_eq!(
            of("mail"),
            "Tools of theirs, which you run with skyarch's tool skill_tool:\n- skill mail, tool unread, params \
             {\"folder\":\"string\"}: The unread mail."
        );
    }

    #[test]
    fn lookups_give_a_skill_whole_or_by_heading() {
        let skills = skills();
        let p = SkillsProvider;
        let whole = p.lookup_in(&skills, "morning-routine");
        assert!(whole[0].text.contains("## Grouping"), "{}", whole[0].text);
        assert_eq!(
            p.lookup_in(&skills, "Morning Routine")[0].text,
            whole[0].text
        );
        let part = p.lookup_in(&skills, "morning-routine grouping");
        assert_eq!(
            part[0].text,
            "Skill morning-routine, under \"grouping\":\n## Grouping\n\nToday, later, newsletters."
        );
        let mail = p.lookup_in(&skills, "mail");
        assert_eq!(mail.len(), 1);
        assert!(mail[0].text.starts_with("Skill morning-routine:"));
        assert_eq!(p.lookup_in(&skills, "").len(), 3);
    }
}
