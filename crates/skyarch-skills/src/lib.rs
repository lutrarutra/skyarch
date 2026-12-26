//! Skills: what users and packages teach the agents.
//!
//! A skill is a directory named by its ID, holding a `SKILL.md`: a YAML header between `---`
//! lines, then Markdown instructions. Who uses it is its [`SkillKind`], which is the folder it lies in: those of
//! packages are in `/usr/share/skyarch/<folder>/<id>/`, the user's in `$XDG_CONFIG_HOME/skyarch/<folder>/<id>/`, and
//! one of the user's replaces a package's of the same ID. No two have the same ID, whatever their kinds. Which
//! skills are on, and what the user consented to, is in [`State`]. See "Skills" in `docs/architecture.md`.

// Starting a confined process takes `pre_exec`, `setrlimit` and `kill`: system calls without a
// safe wrapper in std.
mod add;
mod called;
pub mod developer;
pub mod edit;
pub mod guide;
mod kinds;
pub mod links;
mod list;
#[allow(unsafe_code)]
pub mod run;
mod state;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use add::add;
pub use called::{Called, called, typing};
pub use kinds::{SkillKind, become_kind, runs, sort_old};
pub use list::{Listed, list};
pub use state::{Entry, State, Status};

/// The file that makes a directory a skill.
pub const SKILL_FILE: &str = "SKILL.md";
/// The most a skill's directory may hold, all files together.
pub const MAX_SIZE: u64 = 1024 * 1024;
/// The longest name and description, in characters: those of the common form of skills.
const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 1024;
/// The longest a tool may run, in seconds, whatever it declares.
pub const MAX_TIMEOUT: u32 = 120;
/// How long a tool runs when it declares nothing, in seconds.
pub const DEFAULT_TIMEOUT: u32 = 10;

/// Where a skill comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Below `/usr/share/skyarch/`: installed by a package.
    System,
    /// Below `$XDG_CONFIG_HOME/skyarch/`: written by the user, or by the agent for them.
    User,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Origin::System => "package",
            Origin::User => "yours",
        })
    }
}

/// A skill, read from its directory.
#[derive(Debug, Clone)]
pub struct Skill {
    /// The directory's name.
    pub id: String,
    /// Who uses it.
    pub kind: SkillKind,
    pub origin: Origin,
    pub dir: PathBuf,
    pub header: Header,
    /// The instructions: the Markdown after the header.
    pub body: String,
}

/// A skill's header.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    /// What people call it.
    pub name: String,
    /// What it does; decides when the skill is offered.
    pub description: String,
    /// Phrases that load the skill at once when a request says one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<String>,
    /// Desktop IDs: the skill is offered while one of these apps runs or is focused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// Turns and seconds for a request that uses the skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    /// When the skill runs by itself, in systemd's calendar syntax.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// Programs the agent can call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tool>,
    /// What the common form of skills has besides (agentskills.io), which says nothing here: one from elsewhere can
    /// be added as it is.
    #[serde(default, rename = "license", skip_serializing)]
    _license: IgnoredAny,
    #[serde(default, rename = "compatibility", skip_serializing)]
    _compatibility: IgnoredAny,
    #[serde(default, rename = "metadata", skip_serializing)]
    _metadata: IgnoredAny,
    #[serde(default, rename = "allowed-tools", skip_serializing)]
    _allowed_tools: IgnoredAny,
}

/// What skyarch reads of a developer skill's header. The rest is for the developer agent, each of which knows more.
#[derive(Debug, Deserialize)]
struct DeveloperHeader {
    name: Option<String>,
    description: String,
}

impl DeveloperHeader {
    fn whole(self, id: &str) -> Header {
        Header {
            name: self.name.unwrap_or_else(|| id.to_owned()),
            description: self.description,
            triggers: Vec::new(),
            apps: Vec::new(),
            budget: None,
            schedule: None,
            tools: Vec::new(),
            _license: IgnoredAny,
            _compatibility: IgnoredAny,
            _metadata: IgnoredAny,
            _allowed_tools: IgnoredAny,
        }
    }
}

/// A skill's own budget for a request.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub turns: Option<u32>,
    pub seconds: Option<u32>,
}

/// A program a skill offers the agent.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    /// How the model names it: letters, digits, `-` and `_`.
    pub name: String,
    /// What it does and returns, for the model.
    pub description: String,
    /// A program in `/usr`, then fixed arguments; an argument naming a file of the skill is
    /// relative to its directory.
    pub run: Vec<String>,
    /// What the model fills in, by name, given to the program as one JSON object on its standard
    /// input.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Kind>,
    /// Directories under home the program may read, besides the skill's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    /// Directories under home the program may write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<String>,
    /// TCP and UDP ports it may connect to, anywhere; DNS comes with any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub net: Vec<u16>,
    /// It changes nothing, so calling it needs no approval.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// Seconds before it is stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u32>,
}

impl Tool {
    /// What it is for and what it may reach, in words: `unread: The unread messages. It runs …`.
    pub fn about(&self) -> String {
        let mut reach = vec![format!("runs {}", self.run.join(" "))];
        if !self.reads.is_empty() {
            reach.push(format!("reads {}", self.reads.join(", ")));
        }
        if !self.writes.is_empty() {
            reach.push(format!("writes {}", self.writes.join(", ")));
        }
        if !self.net.is_empty() {
            let ports: Vec<String> = self.net.iter().map(u16::to_string).collect();
            reach.push(format!(
                "can connect to the internet (ports {})",
                ports.join(", ")
            ));
        }
        reach.push(
            if self.read_only {
                "changes nothing, so it runs without asking"
            } else {
                "asks you before each run"
            }
            .into(),
        );
        format!(
            "{}: {} It {}",
            self.name,
            self.description,
            reach.join("; ")
        )
    }
}

/// The type of a tool's parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    String,
    Number,
    Boolean,
}

/// Why a skill couldn't be read.
#[derive(Debug, Clone)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// Whether `id` can name a skill: ASCII letters, digits, `.`, `-` and `_`, starting with a
/// letter or digit, at most 64 characters. Reverse-DNS IDs such as `org.gnome.Evolution` fit.
pub fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Whether `id` is a name that every developer agent takes: small letters, digits and single hyphens.
fn is_portable(id: &str) -> bool {
    let plain = |word: &str| {
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        !word.is_empty() && word.chars().all(plain)
    };
    id.split('-').all(plain)
}

/// Splits a `SKILL.md` into its header and its body.
fn split(text: &str) -> Result<(&str, &str), Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
        .ok_or_else(|| Error("SKILL.md must start with a `---` line, then the header".into()))?;
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Ok((&rest[..at], &rest[at + line.len()..]));
        }
        at += line.len();
    }
    Err(Error("the header has no closing `---` line".into()))
}

impl Skill {
    /// Reads the skill in `dir`, whose name is its ID.
    pub fn read(dir: &Path, kind: SkillKind, origin: Origin) -> Result<Skill, Error> {
        let id = dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|id| valid_id(id))
            .ok_or_else(|| Error(format!("{}: not a skill's ID", dir.display())))?;
        let text = std::fs::read_to_string(dir.join(SKILL_FILE))
            .map_err(|e| Error(format!("{SKILL_FILE}: {e}")))?;
        Skill::parse(id, kind, origin, dir, &text)
    }

    /// Parses a `SKILL.md`'s text.
    pub fn parse(
        id: &str,
        kind: SkillKind,
        origin: Origin,
        dir: &Path,
        text: &str,
    ) -> Result<Skill, Error> {
        let (header, body) = split(text)?;
        let header = match kind {
            SkillKind::Developer => {
                serde_saphyr::from_str(header).map(|header: DeveloperHeader| header.whole(id))
            }
            SkillKind::System | SkillKind::Workflow => serde_saphyr::from_str(header),
        };
        let header = header.map_err(|e| Error(format!("in the header: {e}")))?;
        Ok(Skill {
            id: id.to_string(),
            kind,
            origin,
            dir: dir.to_path_buf(),
            header,
            body: body.trim().to_string(),
        })
    }

    /// What is wrong with the skill beyond its syntax, for `skyarch skills check` and before it
    /// can be turned on. Empty when it is fine.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let h = &self.header;
        if h.name.trim().is_empty() || h.name.chars().count() > MAX_NAME {
            problems.push(format!("name: 1 to {MAX_NAME} characters"));
        }
        if self.kind == SkillKind::Developer && !(is_portable(&self.id) && h.name == self.id) {
            // Some agents leave out one that isn't so.
            problems.push(format!(
                "name: that of its folder, {:?}, in small letters, digits and single hyphens",
                self.id
            ));
        }
        if h.description.trim().is_empty() || h.description.chars().count() > MAX_DESCRIPTION {
            problems.push(format!("description: 1 to {MAX_DESCRIPTION} characters"));
        }
        for trigger in &h.triggers {
            if trigger.split_whitespace().next().is_none() || trigger.chars().count() > 60 {
                problems.push(format!("trigger {trigger:?}: 1 to 60 characters"));
            }
        }
        if let Some(Budget { turns, seconds }) = h.budget {
            if turns.is_some_and(|t| !(1..=50).contains(&t)) {
                problems.push("budget: turns from 1 to 50".into());
            }
            if seconds.is_some_and(|s| !(1..=900).contains(&s)) {
                problems.push("budget: seconds from 1 to 900".into());
            }
        }
        if let Some(schedule) = &h.schedule
            && (schedule.trim().is_empty() || schedule.contains(['\n', '\r']))
        {
            problems.push("schedule: one line of systemd's calendar syntax".into());
        }
        if self.kind == SkillKind::System && h.schedule.is_some() && h.triggers.is_empty() {
            problems.push("schedule: a scheduled skill needs a trigger, which its runs say".into());
        }
        let mut names = Vec::new();
        for tool in &h.tools {
            if names.contains(&tool.name.as_str()) {
                problems.push(format!("tool {}: two tools have this name", tool.name));
            }
            names.push(&tool.name);
            problems.extend(
                self.tool_problems(tool)
                    .into_iter()
                    .map(|p| format!("tool {}: {p}", tool.name)),
            );
        }
        match self.size() {
            Ok(size) if size > MAX_SIZE => problems.push(format!(
                "the directory holds {size} bytes; at most {MAX_SIZE}"
            )),
            Ok(_) => {}
            Err(e) => problems.push(format!("the directory: {e}")),
        }
        problems
    }

    fn tool_problems(&self, tool: &Tool) -> Vec<String> {
        let mut problems = Vec::new();
        let named = |s: &str| {
            !s.is_empty()
                && s.len() <= 40
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        };
        if !named(&tool.name) {
            problems.push("its name: letters, digits, - and _, at most 40".into());
        }
        if tool.description.trim().is_empty() || tool.description.chars().count() > 300 {
            problems.push("description: 1 to 300 characters".into());
        }
        match tool.run.first() {
            None => problems.push("run: a program, then its arguments".into()),
            Some(program) if !Path::new(program).starts_with("/usr") => {
                problems.push(format!("run: {program} is not a program in /usr"));
            }
            Some(_) => {}
        }
        for argument in tool.run.iter().skip(1) {
            if argument.starts_with('/') || Path::new(argument).components().any(is_parent) {
                problems.push(format!(
                    "run: {argument}: arguments are the skill's own files or plain words"
                ));
            }
        }
        for name in tool.params.keys() {
            if !named(name) {
                problems.push(format!(
                    "parameter {name:?}: letters, digits, - and _, at most 40"
                ));
            }
        }
        for (what, paths, write) in [
            ("reads", &tool.reads, false),
            ("writes", &tool.writes, true),
        ] {
            for path in paths {
                if let Err(e) = reachable(path, write) {
                    problems.push(format!("{what}: {path}: {e}"));
                }
            }
        }
        if tool.net.contains(&0) {
            problems.push("net: ports from 1 to 65535".into());
        }
        if tool
            .timeout
            .is_some_and(|t| !(1..=MAX_TIMEOUT).contains(&t))
        {
            problems.push(format!("timeout: 1 to {MAX_TIMEOUT} seconds"));
        }
        problems
    }

    /// Everything the user consents to when turning the skill on, in words: what loads it, what
    /// runs by itself, each tool with what it may reach, and the instructions in full.
    pub fn consent(&self) -> String {
        let h = &self.header;
        let from = match self.origin {
            Origin::System => "installed on the system",
            Origin::User => "in your skills",
        };
        let mut text = format!(
            "{} ({}, {from})\n{}\n{}\n",
            h.name,
            self.id,
            h.description,
            self.kind.used()
        );
        if !h.triggers.is_empty() {
            text += &format!("Loaded when you say: {}\n", h.triggers.join("; "));
        }
        if !h.apps.is_empty() {
            text += &format!("Offered with: {}\n", h.apps.join(", "));
        }
        if let Some(schedule) = &h.schedule {
            text += &format!("Runs by itself: {schedule}\n");
        }
        for tool in &h.tools {
            text += &format!("Tool {}.\n", tool.about());
        }
        let programs = self.programs();
        if !programs.is_empty() {
            text += &format!("{}\n", kinds::runs(&programs));
        }
        text += &format!("Instructions:\n{}", self.body);
        text
    }

    /// The systemd user units that run the skill on its schedule, by file name: a timer and the
    /// service it starts, which runs `skyarch` (the program at `skyarch`) with the skill loaded.
    /// None without a schedule.
    pub fn units(&self, skyarch: &Path) -> Option<[(String, String); 2]> {
        let schedule = self.header.schedule.as_deref()?.trim();
        let name = unit_name(&self.id);
        let timer = format!(
            "[Unit]\nDescription=skyarch skill {id}\n\n[Timer]\nOnCalendar={schedule}\n\
             Persistent=true\n\n[Install]\nWantedBy=timers.target\n",
            id = self.id
        );
        let service = format!(
            "[Unit]\nDescription=skyarch skill {id}\n\n[Service]\nType=oneshot\n\
             ExecStart={} ask --skill {id}\n",
            skyarch.display(),
            id = self.id
        );
        Some([
            (format!("{name}.timer"), timer),
            (format!("{name}.service"), service),
        ])
    }

    /// The tool named `name`.
    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.header.tools.iter().find(|t| t.name == name)
    }

    /// Every file of the skill, relative to its directory, sorted; symbolic links included as
    /// links. Hidden files count too: nothing in the directory goes unseen.
    pub fn files(&self) -> std::io::Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        let mut dirs = vec![PathBuf::new()];
        while let Some(rel) = dirs.pop() {
            for entry in std::fs::read_dir(self.dir.join(&rel))? {
                let entry = entry?;
                let path = rel.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    dirs.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        files.sort();
        Ok(files)
    }

    /// The programs in a developer skill's folder, which the developer agent runs by itself. Of the other kinds a program
    /// runs only as one of the `tools`.
    pub fn programs(&self) -> Vec<PathBuf> {
        if self.kind != SkillKind::Developer {
            return Vec::new();
        }
        let mut files = self.files().unwrap_or_default();
        files.retain(|file| kinds::is_program(&self.dir.join(file)));
        files
    }

    fn size(&self) -> std::io::Result<u64> {
        let mut size = 0;
        for file in self.files()? {
            size += std::fs::symlink_metadata(self.dir.join(file))?.len();
        }
        Ok(size)
    }

    /// A hash of everything the skill contributes: every file's name and contents (a link's
    /// target). Consent holds for this hash only.
    pub fn hash(&self) -> std::io::Result<String> {
        let mut hasher = Sha256::new();
        for file in self.files()? {
            let path = self.dir.join(&file);
            let bytes = match std::fs::read_link(&path) {
                Ok(target) => target.into_os_string().into_encoded_bytes(),
                Err(_) => std::fs::read(&path)?,
            };
            let name = file.into_os_string().into_encoded_bytes();
            hasher.update((name.len() as u64).to_le_bytes());
            hasher.update(&name);
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
        Ok(hex(hasher))
    }

    /// The body's headings (`#` to `###`), in order.
    pub fn headings(&self) -> Vec<&str> {
        self.body
            .lines()
            .filter_map(heading)
            .map(|(_, text)| text)
            .collect()
    }

    /// The part of the body under the heading that matches `query`, ignoring case, up to the next
    /// heading of the same or a higher level.
    pub fn section(&self, query: &str) -> Option<String> {
        let query = query.trim().to_lowercase();
        let lines: Vec<&str> = self.body.lines().collect();
        let (start, level) = lines.iter().enumerate().find_map(|(i, line)| {
            heading(line)
                .filter(|(_, text)| text.to_lowercase() == query)
                .map(|(level, _)| (i, level))
        })?;
        let end = lines[start + 1..]
            .iter()
            .position(|line| heading(line).is_some_and(|(l, _)| l <= level))
            .map_or(lines.len(), |i| start + 1 + i);
        Some(lines[start..end].join("\n").trim().to_string())
    }

    /// The body, cut at `max_chars` on a line's end; with the headings after the cut, so the rest
    /// can be asked for by heading.
    pub fn excerpt(&self, max_chars: usize) -> String {
        if self.body.chars().count() <= max_chars {
            return self.body.clone();
        }
        let mut shown = String::new();
        let mut current = None;
        let mut rest = Vec::new();
        for line in self.body.lines() {
            let fits = shown.chars().count() + line.chars().count() < max_chars;
            if rest.is_empty() && fits {
                shown.push_str(line);
                shown.push('\n');
                if let Some((_, text)) = heading(line) {
                    current = Some(text);
                }
                continue;
            }
            if rest.is_empty() {
                // Cut inside a section: its rest is read by its heading.
                rest.extend(current.filter(|_| heading(line).is_none()));
                rest.push("");
            }
            if let Some((_, text)) = heading(line) {
                rest.push(text);
            }
        }
        rest.retain(|h| !h.is_empty());
        if rest.is_empty() {
            format!("{}\n(cut here)", shown.trim_end())
        } else {
            format!(
                "{}\n(cut here; more under: {})",
                shown.trim_end(),
                rest.join("; ")
            )
        }
    }
}

fn is_parent(c: std::path::Component<'_>) -> bool {
    matches!(c, std::path::Component::ParentDir)
}

/// A Markdown heading of level 1 to 3: its level and text.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|&c| c == '#').count();
    let text = line[level..].strip_prefix(' ')?.trim();
    ((1..=3).contains(&level) && !text.is_empty()).then_some((level, text))
}

/// Whether a tool may declare `path` to read (or write): a directory under home, given with `~/`,
/// that neither is nor holds a private place. Writes go only to visible directories, never to
/// configuration: a tool that could write a dotfile could make itself run again.
pub fn reachable(path: &str, write: bool) -> Result<PathBuf, String> {
    let inside = Path::new(
        path.strip_prefix("~/")
            .ok_or("give it under home, starting with ~/")?,
    );
    if inside.as_os_str().is_empty()
        || inside
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err("a directory under home, without . or ..".into());
    }
    if skyarch_files::is_private(inside) || skyarch_files::holds_private(inside) {
        return Err("it is or holds a private place".into());
    }
    if write
        && inside
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
    {
        return Err("tools write only to visible directories".into());
    }
    Ok(inside.to_path_buf())
}

/// The systemd unit name that runs skill `id` on its schedule, without the suffix.
pub fn unit_name(id: &str) -> String {
    format!("skyarch-skill-{id}")
}

/// The most a script the agent saves may hold, and how many a skill may have.
pub const MAX_SCRIPT: usize = 64 * 1024;
pub const MAX_SCRIPTS: usize = 8;

/// Whether `name` can name a script the agent saves: a file directly in the skill's directory,
/// not `SKILL.md`, not hidden.
pub fn valid_script_name(name: &str) -> bool {
    valid_id(name) && name != SKILL_FILE && name.len() <= 40
}

/// Writes a skill into `root`, the user's of the kind `kind`: its `SKILL.md` and its scripts, checked
/// first and swapped in whole, replacing a skill of the same ID there. Gives the skill as saved.
pub fn save(
    kind: SkillKind,
    root: &Path,
    id: &str,
    skill_md: &str,
    scripts: &[(String, String)],
) -> Result<Skill, Error> {
    if !valid_id(id) {
        return Err(Error(format!(
            "{id:?} can't name a skill: letters, digits, ., - and _"
        )));
    }
    if scripts.len() > MAX_SCRIPTS {
        return Err(Error(format!("at most {MAX_SCRIPTS} scripts")));
    }
    for (name, text) in scripts {
        if !valid_script_name(name) {
            return Err(Error(format!("{name:?} can't name a script")));
        }
        if text.len() > MAX_SCRIPT {
            return Err(Error(format!("{name} is longer than {MAX_SCRIPT} bytes")));
        }
    }
    let io = |what: &str, e: std::io::Error| Error(format!("{what}: {e}"));
    std::fs::create_dir_all(root).map_err(|e| io("the skills' directory", e))?;
    let draft = root.join(format!(".{id}.draft"));
    let _ = std::fs::remove_dir_all(&draft);
    std::fs::create_dir(&draft).map_err(|e| io("a draft", e))?;
    let written = (|| {
        std::fs::write(draft.join(SKILL_FILE), skill_md).map_err(|e| io(SKILL_FILE, e))?;
        for (name, text) in scripts {
            std::fs::write(draft.join(name), text).map_err(|e| io(name, e))?;
        }
        let skill = Skill::parse(id, kind, Origin::User, &draft, skill_md)?;
        if let Some(problem) = skill.problems().into_iter().next() {
            return Err(Error(problem));
        }
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&draft);
        return Err(e);
    }
    let dir = root.join(id);
    let old = root.join(format!(".{id}.old"));
    let _ = std::fs::remove_dir_all(&old);
    if dir.exists() {
        std::fs::rename(&dir, &old).map_err(|e| io("the skill there", e))?;
    }
    std::fs::rename(&draft, &dir).map_err(|e| io("the new skill", e))?;
    let _ = std::fs::remove_dir_all(&old);
    Skill::read(&dir, kind, Origin::User)
}

/// A directory that skills are found in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub kind: SkillKind,
    pub origin: Origin,
    pub path: PathBuf,
}

/// The directories skills are found in, those of packages first.
pub fn roots() -> Vec<Root> {
    let below = |origin: Origin, dir: &Path| {
        SkillKind::ALL.map(|kind| Root {
            kind,
            origin,
            path: dir.join(kind.folder()),
        })
    };
    let packages = below(Origin::System, Path::new("/usr/share/skyarch"));
    let users = config_dir().map(|dir| below(Origin::User, &dir));
    packages
        .into_iter()
        .chain(users.into_iter().flatten())
        .collect()
}

/// `$XDG_CONFIG_HOME/skyarch`, or `~/.config/skyarch`.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| skyarch_files::home().map(|home| home.join(".config")))
        .map(|config| config.join("skyarch"))
}

/// Where the user's skills of the kind `kind` are.
pub fn user_dir(kind: SkillKind) -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(kind.folder()))
}

/// The skills found, and the directories that looked like skills but couldn't be read.
#[derive(Debug, Default)]
pub struct Found {
    /// Sorted by ID; one of the user's replaces a package's of the same ID, of whatever kind.
    pub skills: Vec<Skill>,
    pub broken: Vec<Broken>,
}

/// One that couldn't be read.
#[derive(Debug)]
pub struct Broken {
    pub id: String,
    pub root: Root,
    pub why: Error,
}

impl Found {
    /// The skill with this ID.
    pub fn get(&self, id: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.id == id)
    }
}

/// Every skill installed.
pub fn find() -> Found {
    find_in(&roots())
}

/// Every skill in `roots`, the user's replacing those of packages with the same ID. Where the user has one ID in two
/// kinds, by hand, the first of them counts and the other is told of.
pub fn find_in(roots: &[Root]) -> Found {
    let mut skills: BTreeMap<String, Skill> = BTreeMap::new();
    let mut broken: Vec<Broken> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root.path) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            // Hidden: a skill being saved, or the one it replaces.
            if entry.file_name().to_string_lossy().starts_with('.')
                || !dir.join(SKILL_FILE).is_file()
            {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let twice = skills.get(&id).filter(|there| there.origin == root.origin);
            let read = match twice {
                Some(there) => Err(Error(format!(
                    "there is one with the same ID among the {}",
                    there.kind.named()
                ))),
                None => {
                    skills.remove(&id);
                    broken.retain(|b| b.id != id || b.root.origin == root.origin);
                    Skill::read(&dir, root.kind, root.origin)
                }
            };
            match read {
                Ok(skill) => {
                    skills.insert(id, skill);
                }
                Err(why) => broken.push(Broken {
                    id,
                    root: root.clone(),
                    why,
                }),
            }
        }
    }
    broken.sort_by(|a, b| a.id.cmp(&b.id));
    Found {
        skills: skills.into_values().collect(),
        broken,
    }
}

/// A text's SHA-256, in hex.
pub fn digest(text: &str) -> String {
    hex(Sha256::new_with_prefix(text))
}

fn hex(hasher: Sha256) -> String {
    let hash = hasher.finalize();
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MORNING: &str = "---
name: Morning routine
description: Summarizes the unread mail and today's calendar.
triggers: [morning routine, good morning]
apps: [org.gnome.Evolution]
budget: { turns: 20, seconds: 180 }
schedule: Mon..Fri 08:00
tools:
  - name: unread
    description: The unread messages in a mail folder, newest first.
    run: [/usr/bin/python3, unread.py]
    params: { folder: string }
    reads: [~/.local/share/evolution/mail]
    read_only: true
---

1. Open the default mail app.

## Grouping

Needs an answer today, can wait, newsletters.

### Newsletters

Count them only.

## Answer

At most three lines each.
";

    fn at(kind: SkillKind, origin: Origin, path: &Path) -> Root {
        Root {
            kind,
            origin,
            path: path.to_owned(),
        }
    }

    fn morning() -> Skill {
        Skill::parse(
            "morning-routine",
            SkillKind::System,
            Origin::User,
            Path::new("/nowhere"),
            MORNING,
        )
        .unwrap()
    }

    #[test]
    fn a_skill_has_a_header_and_a_body() {
        let skill = morning();
        assert_eq!(skill.header.name, "Morning routine");
        assert_eq!(skill.header.triggers, ["morning routine", "good morning"]);
        assert_eq!(skill.header.budget.unwrap().turns, Some(20));
        let tool = skill.tool("unread").unwrap();
        assert_eq!(tool.params["folder"], Kind::String);
        assert!(tool.read_only);
        assert!(skill.body.starts_with("1. Open"));
        assert_eq!(skill.headings(), ["Grouping", "Newsletters", "Answer"]);
    }

    #[test]
    fn a_broken_header_says_where() {
        let parse =
            |text: &str| Skill::parse("x", SkillKind::System, Origin::User, Path::new("/"), text);
        assert!(parse("name: x\n").unwrap_err().0.contains("start with"));
        assert!(parse("---\nname: x\n").unwrap_err().0.contains("closing"));
        let unknown = parse("---\nname: x\ndescription: y\ncolour: red\n---\n").unwrap_err();
        assert!(unknown.0.contains("unknown field `colour`"), "{unknown}");
        let missing = parse("---\nname: x\n---\nbody").unwrap_err();
        assert!(missing.0.contains("description"), "{missing}");
        let crlf = parse("---\r\nname: x\r\ndescription: y\r\n---\r\nbody\r\n").unwrap();
        assert_eq!(crlf.body, "body");
    }

    #[test]
    fn sections_are_read_by_heading() {
        let skill = morning();
        let grouping = skill.section("grouping").unwrap();
        assert!(grouping.starts_with("## Grouping"));
        assert!(
            grouping.contains("Count them only."),
            "a subsection belongs to it"
        );
        assert!(!grouping.contains("Answer"));
        assert_eq!(
            skill.section("Answer").unwrap(),
            "## Answer\n\nAt most three lines each."
        );
        assert!(skill.section("nothing").is_none());
        let cut = skill.excerpt(40);
        assert!(cut.starts_with("1. Open the default mail app."), "{cut}");
        assert!(
            cut.ends_with("more under: Grouping; Newsletters; Answer)"),
            "{cut}"
        );
        assert_eq!(skill.excerpt(1000), skill.body);
    }

    #[test]
    fn what_a_tool_may_reach_is_checked() {
        assert!(reachable("~/Documents/notes", true).is_ok());
        assert!(reachable("~/.local/share/evolution/mail", false).is_ok());
        assert!(reachable("~/.local/share/evolution/mail", true).is_err());
        assert!(reachable("~", false).is_err());
        assert!(reachable("~/", false).is_err());
        assert!(reachable("~/.ssh", false).is_err());
        assert!(
            reachable("~/.config", false).is_err(),
            "holds browser profiles"
        );
        assert!(reachable("~/.local", false).is_err(), "holds keyrings");
        assert!(reachable("~/Documents/../.ssh", false).is_err());
        assert!(reachable("/etc", false).is_err());
    }

    #[test]
    fn problems_are_listed() {
        assert!(morning().problems().iter().all(|p| p.contains("directory")));
        let bad = Skill::parse(
            "bad",
            SkillKind::System,
            Origin::User,
            Path::new("/nowhere"),
            "---
name: ''
description: d
budget: { turns: 99 }
tools:
  - name: get thing
    description: d
    run: [/bin/sh, -c, ../../x]
    net: [0]
    writes: [~/.config/autostart]
  - name: get thing
    description: d
    run: []
    timeout: 600
---
",
        )
        .unwrap();
        let problems = bad.problems().join("\n");
        for expected in [
            "name: 1 to 64",
            "budget: turns",
            "tool get thing: its name",
            "two tools have this name",
            "not a program in /usr",
            "../../x",
            "net: ports",
            "writes: ~/.config/autostart",
            "run: a program",
            "timeout: 1 to 120",
        ] {
            assert!(problems.contains(expected), "{expected} in:\n{problems}");
        }
    }

    #[test]
    fn consent_says_everything_a_skill_does() {
        let consent = morning().consent();
        for expected in [
            "Morning routine (morning-routine, in your skills)",
            "Loaded when you say: morning routine; good morning",
            "Runs by itself: Mon..Fri 08:00",
            "Tool unread: The unread messages in a mail folder, newest first. It runs \
             /usr/bin/python3 unread.py; reads ~/.local/share/evolution/mail; changes nothing",
            "Instructions:\n1. Open the default mail app.",
            "At most three lines each.",
        ] {
            assert!(consent.contains(expected), "{expected:?} in:\n{consent}");
        }
    }

    #[test]
    fn a_saved_skill_is_checked_then_swapped_in_whole() {
        let root = std::env::temp_dir().join(format!("skyarch-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let md = "---\nname: Focus\ndescription: d\n---\nClose Slack.\n";
        let saved = save(SkillKind::System, &root, "focus", md, &[]).unwrap();
        assert_eq!(saved.body, "Close Slack.");
        // A broken one leaves the old one as it was.
        let bad = "---\nname: Focus\n---\n";
        assert!(save(SkillKind::System, &root, "focus", bad, &[]).is_err());
        let with_tool = "---\nname: Focus\ndescription: d\ntools:\n  - name: t\n    \
                         description: d\n    run: [/usr/bin/python3, t.py]\n    \
                         reads: [~/.ssh]\n---\n";
        let e = save(
            SkillKind::System,
            &root,
            "focus",
            with_tool,
            &[("t.py".into(), "print(1)".into())],
        );
        assert!(e.unwrap_err().0.contains("private place"));
        assert_eq!(
            Skill::read(&root.join("focus"), SkillKind::System, Origin::User)
                .unwrap()
                .body,
            "Close Slack."
        );
        assert!(
            save(
                SkillKind::System,
                &root,
                "focus",
                md,
                &[("../x".into(), String::new())]
            )
            .is_err()
        );
        assert!(
            save(
                SkillKind::System,
                &root,
                "focus",
                md,
                &[("SKILL.md".into(), String::new())]
            )
            .is_err()
        );
        assert!(save(SkillKind::System, &root, "../focus", md, &[]).is_err());
        // A new version replaces the old, files and all.
        save(
            SkillKind::System,
            &root,
            "focus",
            md,
            &[("notes.txt".into(), "x".into())],
        )
        .unwrap();
        save(SkillKind::System, &root, "focus", md, &[]).unwrap();
        let files = find_in(&[at(SkillKind::System, Origin::User, &root)]).skills[0]
            .files()
            .unwrap();
        assert_eq!(files, [PathBuf::from("SKILL.md")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_schedule_is_a_timer_and_a_service() {
        let [(timer_name, timer), (service_name, service)] =
            morning().units(Path::new("/usr/bin/skyarch")).unwrap();
        assert_eq!(timer_name, "skyarch-skill-morning-routine.timer");
        assert!(timer.contains("OnCalendar=Mon..Fri 08:00\nPersistent=true"));
        assert_eq!(service_name, "skyarch-skill-morning-routine.service");
        assert!(service.contains("ExecStart=/usr/bin/skyarch ask --skill morning-routine\n"));
        let untriggered = Skill::parse(
            "x",
            SkillKind::System,
            Origin::User,
            Path::new("/nowhere"),
            "---\nname: X\ndescription: d\nschedule: daily\n---\n",
        )
        .unwrap();
        assert!(
            untriggered
                .problems()
                .iter()
                .any(|p| p.contains("needs a trigger"))
        );
    }

    #[test]
    fn ids() {
        assert!(valid_id("morning-routine"));
        assert!(valid_id("org.gnome.Evolution"));
        assert!(!valid_id(".hidden"));
        assert!(!valid_id("a/b"));
        assert!(!valid_id(""));
    }

    #[test]
    fn user_skills_replace_system_ones_and_the_hash_sees_every_file() {
        let base = std::env::temp_dir().join(format!("skyarch-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let write = |path: &str, text: &str| {
            let path = base.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let skill = |name: &str| format!("---\nname: {name}\ndescription: d\n---\nbody\n");
        write("system/a/SKILL.md", &skill("A from the system"));
        write("system/b/SKILL.md", &skill("B"));
        write("user/a/SKILL.md", &skill("A of the user"));
        write("user/c/SKILL.md", "no header");
        write("user/not-a-skill/notes.md", "");
        let roots = [
            at(SkillKind::System, Origin::System, &base.join("system")),
            at(SkillKind::System, Origin::User, &base.join("user")),
        ];
        let found = find_in(&roots);
        let names: Vec<_> = found
            .skills
            .iter()
            .map(|s| s.header.name.as_str())
            .collect();
        assert_eq!(names, ["A of the user", "B"]);
        assert_eq!(found.get("a").unwrap().origin, Origin::User);
        assert_eq!(found.broken.len(), 1);
        assert_eq!(found.broken[0].id, "c");

        let a = found.get("a").unwrap();
        let before = a.hash().unwrap();
        write("user/a/scripts/tool.py", "print(1)");
        assert_ne!(a.hash().unwrap(), before, "a new script changes the hash");
        assert_eq!(
            a.files().unwrap(),
            [PathBuf::from("SKILL.md"), PathBuf::from("scripts/tool.py")]
        );
        std::fs::remove_dir_all(&base).unwrap();
    }
}
