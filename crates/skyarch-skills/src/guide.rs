//! What a developer agent is told that writes a skill. The person starts it for that from the card or from a skill's row,
//! or the system agent hands their wish over: in each case it is told this, and no other agent is.
//!
//! It is told of the one kind that is wished for, and of the one skill it is to change; of the others that the person has
//! it is told neither names nor texts.

use crate::{Error, Origin, SkillKind, add, find};

/// What a system skill and a workflow have in common is most of it: a line that begins with the kind in braces is in the
/// guide for that one alone.
const SKYARCHS: &str = include_str!("../../../config/coding/write-skyarch-skill/SKILL.md");
const DEVELOPERS: &str = include_str!("../../../config/coding/write-developer-skill/SKILL.md");

/// The guide for those of the kind `kind`, which is put where such agents look for theirs: its name, and the text.
pub fn guide(kind: SkillKind) -> (&'static str, String) {
    if kind == SkillKind::Developer {
        return ("write-developer-skill", DEVELOPERS.to_owned());
    }
    let its = |line: &'static str| {
        for other in SkillKind::ALL {
            if let Some(rest) = line.strip_prefix(&format!("{{{other}}}")) {
                return (other == kind).then_some(rest);
            }
        }
        Some(line)
    };
    let lines: Vec<&str> = SKYARCHS.split_inclusive('\n').filter_map(its).collect();
    ("write-skyarch-skill", lines.concat())
}

/// The first words. The person's own come after them. `change` is the ID of the one that they chose to have changed.
pub fn words(kind: SkillKind, change: Option<&str>) -> String {
    let (name, _) = guide(kind);
    let what = match kind {
        SkillKind::System => {
            "a system skill: one that the system agent, which uses their desktop for them, follows by itself when a \
             request fits"
        }
        SkillKind::Workflow => {
            "a workflow: one that they start themselves with / and its name, and that no agent follows by itself"
        }
        SkillKind::Developer => {
            "a developer skill: one for the developer agents that they start from their desktop, as you are one"
        }
    };
    let wishes = match change {
        Some(id) => {
            format!("to have {id} changed, in the folder {id} here. It is {what}")
        }
        None => format!("to have {what}"),
    };
    format!(
        "Use the skill {name} (.agents/skills/{name}/SKILL.md): it says how this is done, step by step. This person \
         wishes {wishes}."
    )
}

/// Has `id`, of the kind `kind`, be one of the person's, so that it can be changed: one of a package is copied to theirs,
/// which then counts in its place.
pub fn made_theirs(kind: SkillKind, id: &str) -> Result<(), Error> {
    let found = find();
    let skill = found.get(id).filter(|skill| skill.kind == kind);
    let skill = skill.ok_or_else(|| Error(format!("there is no {} {id}", kind)))?;
    match skill.origin {
        Origin::User => Ok(()),
        Origin::System => {
            let root =
                crate::user_dir(kind).ok_or_else(|| Error("there is no home folder".into()))?;
            add::copy_over(skill, &root)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::Skill;

    fn examples(kind: SkillKind) -> Vec<String> {
        let text = guide(kind).1;
        let blocks = text.split("````").skip(1).step_by(2);
        blocks
            .map(|block| block.split_once('\n').unwrap().1.to_owned())
            .collect()
    }

    #[test]
    fn each_kind_has_a_whole_guide_of_its_own() {
        for kind in SkillKind::ALL {
            let (name, text) = guide(kind);
            assert!(text.starts_with(&format!("---\nname: {name}\n")));
            assert!(words(kind, None).contains(name));
            assert!(!text.contains("{system}") && !text.contains("{workflow}"));
            // Where it goes, that it is off, how it is tried, and where it shows then.
            assert!(
                text.contains(&format!("~/.config/skyarch/{}`", kind.folder())),
                "{kind}"
            );
            for part in [
                "Never turn a skill on",
                "skyarch skills check",
                "Settings, Skills, ",
            ] {
                assert!(text.contains(part), "{kind}: {part}");
            }
            for part in [
                "## Where it goes",
                "## How",
                "## The form",
                "## Programs of its own",
            ] {
                assert!(text.contains(part), "{kind}: {part}");
            }
        }
        let of = |kind| guide(kind).1;
        assert!(!of(SkillKind::System).contains("/<id>"));
        assert!(of(SkillKind::Workflow).contains("`/<id>`"));
    }

    #[test]
    fn the_examples_are_right() {
        let nowhere = Path::new("/nowhere");
        for kind in SkillKind::ALL {
            let examples = examples(kind);
            let ids = ["review-changes", "x"];
            for text in &examples {
                let id = ids[usize::from(kind != SkillKind::Developer)];
                let skill = Skill::parse(id, kind, Origin::User, nowhere, text).unwrap();
                // Its folder isn't there, which is all there is to say.
                for problem in skill.problems() {
                    assert!(problem.starts_with("the directory"), "{kind}: {problem}");
                }
            }
            assert_eq!(
                examples.len(),
                if kind == SkillKind::Developer { 1 } else { 2 }
            );
        }
        let ours = include_str!("../../../config/workflows/morning-routine/SKILL.md");
        assert_eq!(examples(SkillKind::Workflow)[0], ours);
    }

    #[test]
    fn the_first_words_name_the_one_to_change() {
        let words = words(SkillKind::Workflow, Some("news"));
        assert!(words.contains("to have news changed, in the folder news here. It is a workflow"));
    }
}
