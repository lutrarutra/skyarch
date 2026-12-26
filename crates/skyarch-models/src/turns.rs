//! Developer agents in the person's terminal telling when their own turn is over, for the logos in the bar
//! (docs/architecture.md, "How developer agents stand"): Claude Code and OpenCode, which say to the terminal only that they
//! work for as long as a helper or a command of theirs does. In a terminal that keeps no reports also that they wait for
//! the person, or stopped with an error.
//!
//! Each reads what the system has for all its users: skyarch's package puts hooks for Claude Code into
//! `/etc/claude-code/managed-settings.d` and a plugin for OpenCode into `/etc/opencode/plugins` (config/claude-code,
//! config/opencode), and takes them away with itself. Nothing is written into the person's own settings. They start
//! `skyarch agent turn` with one of [`WORDS`], which says all: that program reads nothing of what it is handed, which are
//! the person's words and the answer.
//!
//! Before that a switch put the two hooks into the person's own settings of Claude Code. [`take_back`] takes them out
//! again, as text: every other byte stays, and a file that isn't as it should be is left alone.

use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{Catalog, Error, Paths, Result};

/// What `skyarch agent turn` is given: its own turn goes `on`, is `over`, or `failed`; with `-more` something else of it
/// still runs, where it tells that.
///
/// The last four are for terminals that keep no reports, and count only there: it `waits` for the person, `goes` on after
/// that, `rests` with nothing to read, or its turn `broke` off with an error.
pub const WORDS: [&str; 9] = [
    "on",
    "over",
    "over-more",
    "failed",
    "failed-more",
    "waits",
    "goes",
    "rests",
    "broke",
];
/// Claude Code's events, and the word for each.
const EVENTS: [(&str, &str); 2] = [("Stop", "over"), ("UserPromptSubmit", "on")];
/// Those that only the package has, and never a switch in the person's settings.
#[cfg(test)]
const ELSEWHERE: [(&str, &str); 3] = [
    ("SessionStart", "rests"),
    ("StopFailure", "broke"),
    ("PermissionRequest", "waits"),
];
/// Where the package has them for every Claude Code. The first there, so that any other wins.
const FOR_ALL: &str = "/etc/claude-code/managed-settings.d/00-skyarch.json";

/// Around the program's path in the command. It says nothing and is never an error, whatever became of skyarch: a hook of
/// `Stop` that fails in a certain way would have Claude Code go on.
const BEFORE: &str = "[ ! -x ";
const BETWEEN: &str = " ] || ";
const AFTER: &str = " >/dev/null 2>&1 || :";

fn command(program: &str, turn: &str) -> String {
    format!("{BEFORE}{program}{BETWEEN}{program} agent turn {turn}{AFTER}")
}

/// Whether a hook is one of skyarch's, wherever that was installed then.
fn is_ours(hook: &Value) -> bool {
    let Some(text) = hook["command"].as_str() else {
        return false;
    };
    let program = text.strip_prefix(BEFORE).and_then(|rest| {
        let (program, _) = rest.split_once(BETWEEN)?;
        Some(program)
    });
    program.is_some_and(|program| {
        EVENTS
            .iter()
            .any(|(_, turn)| text == command(program, turn))
    })
}

/// The person's settings file of Claude Code.
pub fn file() -> Option<PathBuf> {
    let some = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let folder = some("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let folder = folder.or_else(|| Some(PathBuf::from(some("HOME")?).join(".claude")))?;
    Some(folder.join("settings.json"))
}

/// Takes the entries out of the person's settings of Claude Code that the switch put there, once those for all are in
/// place: so nothing is told twice. Returns whether it did. An error says why not, and then nothing was changed.
pub fn take_back(paths: &Paths) -> Result<bool> {
    if !Catalog::load(paths)?.tells_turns || !are_for_all(Path::new(FOR_ALL)) {
        return Ok(false);
    }
    let file = file().ok_or_else(|| Error::Invalid("HOME isn't set".into()))?;
    change(&file)?;
    Catalog::change(paths, |catalog| {
        catalog.tells_turns = false;
        Ok(())
    })?;
    Ok(true)
}

/// Whether `file` has both hooks: whoever looks after the computer may have changed it.
fn are_for_all(file: &Path) -> bool {
    let read = |file| serde_json::from_slice::<Value>(&fs::read(file).ok()?).ok();
    read(file).is_some_and(|all| {
        EVENTS.iter().all(|(event, _)| {
            let groups = all["hooks"][event].as_array().into_iter().flatten();
            let mut hooks = groups.flat_map(|g| g["hooks"].as_array().into_iter().flatten());
            hooks.any(is_ours)
        })
    })
}

fn change(file: &Path) -> Result<()> {
    let shown = file.display();
    let link = fs::symlink_metadata(file);
    if link.as_ref().is_ok_and(|file| !file.is_file()) {
        return Err(Error::Invalid(format!(
            "{shown} is a link or no plain file, so something else may manage it. Nothing was changed."
        )));
    }
    let (bytes, about) = match (fs::read(file), link) {
        (Ok(bytes), Ok(about)) => (bytes, about),
        (Err(e), _) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        (Err(e), _) | (_, Err(e)) => {
            return Err(Error::Invalid(format!("{shown} can't be read: {e}.")));
        }
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| broken())
        .and_then(|text| Ok((text, without(text)?)));
    let (text, new) =
        text.map_err(|e| Error::Invalid(format!("{shown} {e}. Nothing was changed.")))?;
    if text == new {
        return Ok(());
    }
    if about.permissions().mode() & 0o200 == 0 {
        return Err(Error::Invalid(format!(
            "{shown} may not be written to. Nothing was changed."
        )));
    }
    write(file, &new, &bytes, &about)
}

/// Writes `text` whole or not at all: as the file was, if `before` is what is still there.
fn write(file: &Path, text: &str, before: &[u8], about: &fs::Metadata) -> Result<()> {
    let new = file.with_file_name(format!(".skyarch-{}.json", std::process::id()));
    let _ = fs::remove_file(&new);
    let written = (|| {
        let mut open = fs::OpenOptions::new();
        let mut to = open.create_new(true).write(true).mode(0o600).open(&new)?;
        to.write_all(text.as_bytes())?;
        to.set_permissions(about.permissions())?;
        let is = to.metadata()?;
        if (is.uid(), is.gid()) != (about.uid(), about.gid()) {
            std::os::unix::fs::fchown(&to, Some(about.uid()), Some(about.gid()))?;
        }
        to.sync_all()?;
        // Claude Code writes it too.
        if fs::read(file)? != before {
            return Err(io::Error::other("it changed at the same moment"));
        }
        fs::rename(&new, file)
    })();
    written.map_err(|e| {
        let _ = fs::remove_file(&new);
        let file = file.display();
        Error::Invalid(format!(
            "{file} couldn't be written, and is as it was: {e}."
        ))
    })
}

fn broken() -> Error {
    Error::Invalid("isn't valid JSON".into())
}

fn strange() -> Error {
    Error::Invalid("has its hooks written in a way skyarch doesn't know".into())
}

/// `text` without skyarch's entries. All else in it stays, to the byte.
fn without(text: &str) -> Result<String> {
    let was: Value = serde_json::from_str(text).map_err(|_| broken())?;
    if !was.is_object() {
        return Err(strange());
    }
    taken_out(text.to_owned())
}

/// `text` without skyarch's entries, nor what only they were in.
fn taken_out(mut text: String) -> Result<String> {
    while let Some(shorter) = one_out(&text)? {
        text = shorter;
    }
    Ok(text)
}

fn one_out(text: &str) -> Result<Option<String>> {
    let top = whole(text);
    let Some(hooks) = member(text, top.clone(), "hooks")? else {
        return Ok(None);
    };
    for (event, _) in EVENTS {
        let Some(groups) = member(text, hooks.clone(), event)? else {
            continue;
        };
        for (at, group) in children(text, &groups).iter().enumerate() {
            let Some(list) = member(text, group.value.clone(), "hooks")? else {
                continue;
            };
            let ours = children(text, &list).iter().position(|hook| {
                serde_json::from_str(&text[hook.value.clone()]).is_ok_and(|hook| is_ours(&hook))
            });
            let Some(ours) = ours else { continue };
            // The outermost of what holds nothing else goes.
            let alone = |container: &Range<usize>| children(text, container).len() == 1;
            let named = |container: &Range<usize>, name: &str| {
                let all = children(text, container);
                all.iter()
                    .position(|child| child.name.as_deref() == Some(name))
            };
            let (container, at) = if !alone(&list) {
                (list, Some(ours))
            } else if !alone(&groups) {
                (groups, Some(at))
            } else if !alone(&hooks) {
                let at = named(&hooks, event);
                (hooks, at)
            } else {
                let at = named(&top, "hooks");
                (top, at)
            };
            return Ok(at.map(|at| cut(text, &container, at)));
        }
    }
    Ok(None)
}

// What follows works on text that is valid JSON.

/// Something in a list or an object of `text`.
struct Child {
    /// Of an object's.
    name: Option<String>,
    /// Where it begins, with its name.
    start: usize,
    value: Range<usize>,
}

fn blank(text: &str, at: usize) -> usize {
    let rest = text.as_bytes()[at..].iter();
    at + rest.take_while(|b| b.is_ascii_whitespace()).count()
}

/// The value of the whole text.
fn whole(text: &str) -> Range<usize> {
    let start = blank(text, 0);
    start..end(text, start)
}

/// Where the value ends that begins at `start`.
fn end(text: &str, start: usize) -> usize {
    let (mut depth, mut quoted, mut escaped) = (0, false, false);
    for (at, byte) in text.bytes().enumerate().skip(start) {
        if quoted {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => quoted = false,
                _ => continue,
            }
            if quoted || depth > 0 {
                continue;
            }
            return at + 1;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => depth += 1,
            // The end of what holds a number or a word.
            b'}' | b']' | b',' if depth == 0 => return at,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            _ if depth == 0 && byte.is_ascii_whitespace() => return at,
            _ => {}
        }
    }
    text.len()
}

/// What is in the list or object `container`; nothing in what is neither.
fn children(text: &str, container: &Range<usize>) -> Vec<Child> {
    let mut all = Vec::new();
    let object = text[container.clone()].starts_with('{');
    if !object && !text[container.clone()].starts_with('[') {
        return all;
    }
    let mut at = blank(text, container.start + 1);
    while at < container.end - 1 {
        let start = at;
        let mut name = None;
        if object {
            let named = end(text, start);
            name = serde_json::from_str(&text[start..named]).ok();
            // Past the colon.
            at = blank(text, blank(text, named) + 1);
        }
        let value = at..end(text, at);
        at = blank(text, value.end);
        if text[at..].starts_with(',') {
            at = blank(text, at + 1);
        }
        all.push(Child { name, start, value });
    }
    all
}

/// The value of `name` in the object `container`. An error where that isn't one, or has it twice.
fn member(text: &str, container: Range<usize>, name: &str) -> Result<Option<Range<usize>>> {
    if !text[container.clone()].starts_with('{') {
        return Err(strange());
    }
    let mut all = children(text, &container).into_iter();
    let mut all = all
        .by_ref()
        .filter(|child| child.name.as_deref() == Some(name));
    let found = all.next().map(|child| child.value);
    match all.next() {
        Some(_) => Err(strange()),
        None => Ok(found),
    }
}

/// `text` without the one at `at` in `container`.
fn cut(text: &str, container: &Range<usize>, at: usize) -> String {
    let all = children(text, container);
    let gone = match (at, all.get(at + 1)) {
        (0, None) => container.start + 1..container.end - 1,
        (0, Some(next)) => all[0].start..next.start,
        _ => all[at - 1].value.end..all[at].value.end,
    };
    format!("{}{}", &text[..gone.start], &text[gone.end..])
}

#[cfg(test)]
mod tests {
    use serde::Serialize;
    use serde_json::json;

    use super::*;
    use crate::terminal;

    const SKYARCH: &str = "/usr/bin/skyarch";

    /// What the switch made of `text`.
    fn on(text: &str) -> String {
        let mut new = text.to_owned();
        for (event, turn) in EVENTS {
            let hook =
                json!({ "type": "command", "command": command(SKYARCH, turn), "timeout": 5 });
            let group = json!({ "hooks": [hook] });
            new = match member(&new, whole(&new), "hooks").unwrap() {
                None => put(&new, whole(&new), Some("hooks"), &json!({ event: [group] })),
                Some(hooks) => match member(&new, hooks.clone(), event).unwrap() {
                    None => put(&new, hooks, Some(event), &json!([group])),
                    Some(groups) => put(&new, groups, None, &group),
                },
            };
        }
        new
    }

    fn off(text: &str) -> String {
        without(text).unwrap()
    }

    /// `text` with `value` as the last thing in `container`, written as what is around it.
    fn put(text: &str, container: Range<usize>, name: Option<&str>, value: &Value) -> String {
        let first = |container: &Range<usize>| -> Option<&str> {
            let child = children(text, container).into_iter().next()?;
            Some(&text[container.start + 1..child.start])
        };
        // What one step in is: two spaces unless the file has it another way.
        let step =
            first(&whole(text)).and_then(|lead| lead.rsplit_once('\n').map(|(_, step)| step));
        let step = step.filter(|step| !step.is_empty()).unwrap_or("  ");
        let name = name.map_or_else(String::new, |name| format!("{}: ", json!(name)));
        let written = |lead: &str| {
            let mut out = Vec::new();
            let format = serde_json::ser::PrettyFormatter::with_indent(step.as_bytes());
            let mut to = serde_json::Serializer::with_formatter(&mut out, format);
            let _ = value.serialize(&mut to);
            let value = String::from_utf8(out).unwrap_or_default();
            // No text in JSON has a line's end in it.
            format!("{lead}{name}{}", value.replace('\n', lead))
        };
        let all = children(text, &container);
        let (at, piece) = match (all.last(), first(&container)) {
            (Some(last), Some(lead)) if lead.contains('\n') => {
                let lead = &lead[lead.rfind('\n').unwrap_or_default()..];
                (
                    last.value.end..last.value.end,
                    format!(",{}", written(lead)),
                )
            }
            (Some(last), _) => (last.value.end..last.value.end, format!(", {name}{value}")),
            (None, _) => {
                let line = text[..container.start].rfind('\n').map_or(0, |at| at + 1);
                let indent = &text[line..blank(text, line).min(container.start)];
                let piece = written(&format!("\n{indent}{step}"));
                let inner = container.start + 1..container.end - 1;
                (inner, format!("{piece}\n{indent}"))
            }
        };
        format!("{}{piece}{}", &text[..at.start], &text[at.end..])
    }

    fn read(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    /// The person's own, among them a hook of theirs with braces and quotes in it.
    const THEIRS: &str = r#"{
    "model": "opus",
    "number": 1.50,  "odd":   [1,2 ],
    "hooks": {
        "Stop": [
            {
                "hooks": [
                    { "type": "command", "command": "echo \"}]\\\" \u00e9\"" }
                ]
            }
        ],
        "PreToolUse": [{"matcher": "Bash", "hooks": []}]
    },
    "env": {}
}
"#;

    #[test]
    fn it_goes_out_again_and_every_other_byte_stays() {
        let all = [
            THEIRS,
            "{}",
            "{}\n",
            "{\n  \"a\": 1\n}\n",
            "{\"a\":1}",
            "{\n\t\"a\": 1,\n\t\"hooks\": {\n\t\t\"Notification\": []\n\t}\n}",
            "{\"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"x\"}]}]}, \"z\": null}",
        ];
        for text in all {
            let with = on(text);
            let has = |event: &str| read(&with)["hooks"][event].to_string().contains(SKYARCH);
            assert!(has("Stop") && has("UserPromptSubmit"), "{with}");
            assert_eq!(off(&with), text);
            assert_eq!(off(&on(&with)), text, "both of two");
            assert_eq!(off(text), text);
        }
    }

    #[test]
    fn only_skyarchs_own_are_taken_out_wherever_they_are() {
        // The person put one of theirs beside it, and skyarch was somewhere else then.
        let old = command("'/opt/it'\\''s/skyarch'", "over");
        let text = json!({ "hooks": { "Stop": [{ "matcher": "", "hooks": [
            { "type": "command", "command": old },
            { "type": "command", "command": "skyarch agent turn over" },
        ] }] } });
        let left = read(&off(&text.to_string()));
        let hooks = left["hooks"]["Stop"][0]["hooks"].as_array().unwrap();
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0]["command"], "skyarch agent turn over");
    }

    #[test]
    fn what_isnt_as_it_should_be_is_refused() {
        for text in [
            "",
            "{",
            "// mine\n{}",
            "[]",
            "3",
            r#"{"hooks": []}"#,
            r#"{"hooks": {}, "hooks": {}}"#,
        ] {
            assert!(without(text).is_err(), "{text}");
        }
    }

    #[test]
    fn the_command_is_quiet_and_never_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("sky arch's");
        let run = || {
            let text = command(&terminal::quoted(&program).unwrap(), "over");
            let mut sh = std::process::Command::new("sh");
            sh.arg("-c").arg(text).output().unwrap()
        };
        let quiet = |out: std::process::Output| {
            assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty());
        };
        // It isn't there; then it is, and doesn't know the word.
        quiet(run());
        let said = folder.path().join("said");
        let script = format!(
            "#!/bin/sh\necho \"$@\" | tee '{}'\nexit 2\n",
            said.display()
        );
        let made = folder.path().join("made");
        fs::write(&made, script).unwrap();
        fs::set_permissions(&made, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(&made, &program).unwrap();
        quiet(run());
        assert_eq!(fs::read_to_string(said).unwrap(), "agent turn over\n");
    }

    #[test]
    fn the_file_keeps_its_rights_and_what_is_managed_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.json");
        change(&file).unwrap();
        assert!(!file.exists());

        fs::write(&file, on(THEIRS)).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        change(&file).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o640);
        assert_eq!(fs::read_to_string(&file).unwrap(), THEIRS);

        fs::write(&file, on(THEIRS)).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(change(&file).is_err());
        let link = folder.path().join("link.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let why = change(&link).unwrap_err().to_string();
        assert!(why.contains("is a link"), "{why}");
        assert_eq!(fs::read_to_string(&file).unwrap(), on(THEIRS));
        fs::remove_file(&file).unwrap();
        fs::write(&file, "{ oops").unwrap();
        let why = change(&file).unwrap_err().to_string();
        assert!(
            why.ends_with("isn't valid JSON. Nothing was changed."),
            "{why}"
        );
        // Nothing of skyarch's is left behind.
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn the_packages_hooks_are_as_they_should_be() {
        let text = include_str!("../../../config/claude-code/00-skyarch.json");
        let all = read(text);
        for (event, turn) in EVENTS {
            let hook = &all["hooks"][event][0]["hooks"][0];
            assert_eq!(hook["command"], command(SKYARCH, turn));
            assert!(WORDS.contains(&turn));
        }
        for (event, word) in ELSEWHERE {
            let hook = &all["hooks"][event][0]["hooks"][0];
            assert_eq!(hook["command"], command(SKYARCH, word));
            assert!(WORDS.contains(&word));
        }
        // Claude Code takes nothing from one that runs beside it, so this can't decide anything.
        let asks = &all["hooks"]["PermissionRequest"][0]["hooks"][0];
        assert_eq!(asks["async"], true);
        // A version that doesn't know an event would say so in a dialog at every start.
        assert_eq!(all["hooks"].as_object().unwrap().len(), 5);

        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("00-skyarch.json");
        assert!(!are_for_all(&file));
        fs::write(&file, text).unwrap();
        assert!(are_for_all(&file));
        fs::write(&file, "{}").unwrap();
        assert!(!are_for_all(&file));

        let plugin = include_str!("../../../config/opencode/skyarch/tui.js");
        assert!(plugin.contains(&format!("\"{SKYARCH}\"")));
        for word in ["on", "over", "failed", "-more", "waits", "goes", "rests"] {
            assert!(plugin.contains(&format!("\"{word}\"")), "{word}");
        }
    }
}
