//! The source an own build is made from, and the person's changes in it: a Git repository whose branch
//! [`BRANCH`] is the installed version's commit with one commit more for each change. A commit's first line is the
//! change's name and the rest says what it is for.
//!
//! Git does the work: a shallow fetch of exactly that commit, a rebase to put the changes on a newer one. A change
//! that doesn't fit stops the rebase in the usual way, for whoever solves it with the usual commands.

use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::features::{self, Clash};
use crate::{Change, Official, Places, Result};

/// The person's changes.
pub const BRANCH: &str = "mine";
/// Changes that were set aside, each a branch below this.
const WAITING: &str = "waiting";
/// The commit that the changes are on, in the repository's own configuration.
const BASE: &str = "skyarch.base";
/// What a commit's message says at its end of the feature that it is a part of: `Feature: The week in the clock`.
const FEATURE: &str = "Feature";
/// The list of other people's code that is built in.
const LOCK: &str = "Cargo.lock";
/// What a file is for that keeps the person safe (.gitattributes).
const GUARD: &str = "skyarch-guard";
/// Where the two skills for a developer agent are in the source, and where agents look for such.
const SKILLS: &str = "config/own-builds/skills";
const LOOKED_FOR: [&str; 2] = [".agents/skills", ".claude/skills"];

/// The source's folder.
#[derive(Debug, Clone)]
pub struct Source(PathBuf);

/// How it went to put the changes on another version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Update {
    /// The changes that are on the installed version now.
    pub fit: Vec<String>,
    /// Those that it has already.
    pub had: Vec<String>,
    /// The first that doesn't fit; nothing goes on before that is solved or set aside.
    pub stuck: Option<Stuck>,
    /// The new version's skills say something else than those that the agent may just be following.
    pub skills: bool,
}

/// A change that doesn't fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stuck {
    pub name: String,
    pub why: String,
    /// The files where both changed the same.
    pub files: Vec<String>,
}

impl Source {
    /// The person's, where there is one.
    pub fn open(places: &Places) -> Result<Source> {
        let folder = places.source();
        if folder.join(".git").exists() {
            Ok(Source(folder))
        } else {
            Err("there is no source yet: skyarch own source".into())
        }
    }

    /// The source of the installed version, fetched if it isn't there. What is there with changes stays as it is.
    pub fn get(places: &Places, official: &Official) -> Result<Source> {
        let source = Source(places.source());
        fs::create_dir_all(&source.0).map_err(|e| format!("{}: {e}", source.0.display()))?;
        if !source.0.join(".git").exists() {
            source.git(&["init", "--quiet", "--initial-branch", BRANCH])?;
        }
        source.sign()?;
        if source
            .git(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .is_err()
        {
            source.fetch(official)?;
            source.git(&["checkout", "--quiet", "-B", BRANCH, &official.commit])?;
            source.git(&["config", BASE, &official.commit])?;
        }
        source.link_skills()?;
        Ok(source)
    }

    /// As [`Source::get`], and on the installed version, where the person has changed nothing yet: with changes that is
    /// for whoever can solve what doesn't fit.
    pub fn ready(places: &Places, official: &Official) -> Result<Source> {
        let source = Source::get(places, official)?;
        let behind = source.base()? != official.commit;
        if behind && source.changes()?.is_empty() && source.clean().is_ok() {
            source.update(official)?;
            source.link_skills()?;
        }
        Ok(source)
    }

    pub fn folder(&self) -> &Path {
        &self.0
    }

    /// Exactly that commit and nothing of its history. Its name is a hash of all that is in it, so Git takes nothing
    /// else for it.
    fn fetch(&self, official: &Official) -> Result {
        let commit = format!("{}^{{commit}}", official.commit);
        if self.git(&["cat-file", "-e", &commit]).is_ok() {
            return Ok(());
        }
        let from = [&official.repository, &official.commit].map(String::as_str);
        self.git(&["fetch", "--quiet", "--depth", "1", "--", from[0], from[1]])
            .map_err(|e| format!("the source of {} can't be had: {e}", official.version))?;
        // Kept by a name, or Git would tidy it away some day.
        self.git(&[
            "update-ref",
            &format!("refs/official/{}", official.commit),
            &official.commit,
        ])?;
        Ok(())
    }

    /// Commits need a name. Where the person gave Git none, it is one that says nothing of them.
    fn sign(&self) -> Result {
        for (key, value) in [("user.name", "skyarch"), ("user.email", "own@localhost")] {
            if self.git(&["config", key]).is_err() {
                self.git(&["config", "--local", key, value])?;
            }
        }
        Ok(())
    }

    /// Links the skills to where developer agents look, without them counting as a change.
    fn link_skills(&self) -> Result {
        let Ok(skills) = fs::read_dir(self.0.join(SKILLS)) else {
            return Ok(());
        };
        let failed = |e: std::io::Error| format!("can't link the skills: {e}");
        let exclude = self.0.join(".git/info/exclude");
        let mut left_out = fs::read_to_string(&exclude).unwrap_or_default();
        let had = left_out.len();
        for skill in skills.flatten() {
            let name = skill.file_name();
            for folder in LOOKED_FOR {
                let link = self.0.join(folder).join(&name);
                if link.symlink_metadata().is_err() {
                    fs::create_dir_all(self.0.join(folder)).map_err(failed)?;
                    symlink(Path::new("../..").join(SKILLS).join(&name), &link).map_err(failed)?;
                }
                let line = format!("/{folder}/{}", name.to_string_lossy());
                if !left_out.lines().any(|l| l == line) {
                    left_out.push_str(&line);
                    left_out.push('\n');
                }
            }
        }
        if left_out.len() > had {
            fs::create_dir_all(self.0.join(".git/info")).map_err(failed)?;
            fs::write(exclude, left_out).map_err(failed)?;
        }
        Ok(())
    }

    /// The commit of the official version that the changes are on.
    pub fn base(&self) -> Result<String> {
        self.git(&["config", BASE])
            .map_err(|_| "the source doesn't say which version it is of".into())
    }

    /// The commit with all changes.
    pub fn head(&self) -> Result<String> {
        self.git(&["rev-parse", BRANCH])
    }

    /// The changes, oldest first.
    pub fn changes(&self) -> Result<Vec<Change>> {
        let base = self.base()?;
        self.changes_between(&base, BRANCH)
    }

    /// Those that a build of `commit` has, which [`Source::without`] made.
    pub fn changes_in(&self, commit: &str) -> Result<Vec<Change>> {
        self.changes_between(&self.base()?, commit)
    }

    /// The commit with all changes but those of the features `off`. Only Git's store gets something new: no branch and
    /// no file of the source changes. The same choice gives the same commit each time, so its build is found again.
    pub fn without(&self, off: &[String]) -> Result<std::result::Result<String, Clash>> {
        let mut at = self.base()?;
        let range = format!("{at}..{BRANCH}");
        let commits = self.git(&["rev-list", "--reverse", "--topo-order", &range])?;
        // What was left out: the feature, and the files that it changed there.
        let mut left_out: Vec<(String, String)> = Vec::new();
        for commit in commits.lines() {
            let (name, feature, _) = self.words(commit)?;
            let feature = feature.unwrap_or(name);
            if features::has(off, &feature) {
                left_out.push((feature, self.files(commit)?));
                continue;
            }
            let parents = self.git(&["show", "--no-patch", "--format=%P", commit])?;
            if parents == at {
                commit.clone_into(&mut at);
                continue;
            }
            if parents.contains(' ') {
                return Err(format!(
                    "“{feature}” joins two lines of work, so nothing before it can be left out"
                ));
            }
            let merged = self.run(
                &[
                    "merge-tree",
                    "--write-tree",
                    "--no-messages",
                    "--name-only",
                    "-z",
                    &format!("--merge-base={parents}"),
                    &at,
                    commit,
                ],
                "",
                &[],
            )?;
            let mut said = merged.said.split_terminator('\0');
            let tree = said.next().unwrap_or_default();
            match merged.code {
                Some(0) => at = self.commit_again(commit, tree, &at)?,
                Some(1) => {
                    let both: Vec<&str> = said.collect();
                    let touches = |files: &str| files.split('\0').any(|file| both.contains(&file));
                    let mut needs: Vec<String> = Vec::new();
                    let any = left_out.iter().any(|(_, files)| touches(files));
                    for (name, files) in left_out {
                        if (touches(&files) || !any) && !features::has(&needs, &name) {
                            needs.push(name);
                        }
                    }
                    return Ok(Err(Clash { feature, needs }));
                }
                _ => return Err(merged.wrong("merge-tree")),
            }
        }
        Ok(Ok(at))
    }

    /// `commit` with another tree on another parent, and all else as it was, its times too.
    fn commit_again(&self, commit: &str, tree: &str, parent: &str) -> Result<String> {
        let show = |format| {
            self.git(&[
                "show",
                "--no-patch",
                "--date=raw",
                &format!("--format={format}"),
                commit,
            ])
        };
        let said = show("%an%x00%ae%x00@%ad%x00%cn%x00%ce%x00@%cd")?;
        let who: Vec<&str> = said.split('\0').collect();
        let names = [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_AUTHOR_DATE",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "GIT_COMMITTER_DATE",
        ];
        let who: Vec<(&str, &str)> = names.into_iter().zip(who).collect();
        let args = ["commit-tree", tree, "-p", parent, "-F", "-"];
        self.run(&args, &show("%B")?, &who)?.well("commit-tree")
    }

    /// Puts `commit` into `folder`, which is no repository, and leaves the source's own files alone. Of what is there
    /// already only the files that differ are written: by their times cargo knows what to build anew.
    pub fn put_into(&self, folder: &Path, commit: &str) -> Result {
        let index = folder.with_extension("index");
        if !index.exists() {
            let _ = fs::remove_dir_all(folder);
        }
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let git = self.0.join(".git");
        let text = |path: &Path| path.to_str().map(str::to_owned);
        let paths = (text(&git), text(folder), text(&index));
        let (Some(git), Some(tree), Some(index)) = paths else {
            return Err("a folder's name isn't text".into());
        };
        let there = [
            ("GIT_DIR", git.as_str()),
            ("GIT_WORK_TREE", &tree),
            ("GIT_INDEX_FILE", &index),
        ];
        self.run(&["read-tree", "--reset", "-u", commit], "", &there)?
            .well("read-tree")?;
        Ok(())
    }

    fn changes_between(&self, base: &str, to: &str) -> Result<Vec<Change>> {
        let range = format!("{base}..{to}");
        let commits = self.git(&["rev-list", "--reverse", &range])?;
        commits
            .lines()
            .map(|commit| self.change(base, commit))
            .collect()
    }

    fn change(&self, base: &str, commit: &str) -> Result<Change> {
        let (name, feature, why) = self.words(commit)?;
        let files = self.files(commit)?;
        let mut files: Vec<&str> = files.split_terminator('\0').collect();
        if files.contains(&LOCK) && !self.brings_code(commit)? {
            files.retain(|&file| file != LOCK);
        }
        let files: String = files.iter().map(|file| format!("{file}\0")).collect();
        Ok(Change {
            name,
            feature,
            why,
            guards: self.guards(base, &files)?,
        })
    }

    /// The files that `commit` changed, each ended by a zero; both names of one that moved.
    fn files(&self, commit: &str) -> Result<String> {
        self.git(&[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "--no-renames",
            "-r",
            "-z",
            commit,
        ])
    }

    /// Whether other people's code is new in `commit`, or in another version: each has a line that says where it is from,
    /// and one with its checksum. A crate that begins to use what is there already changes the file without them.
    fn brings_code(&self, commit: &str) -> Result<bool> {
        let diff = self.git(&[
            "diff-tree",
            "--no-commit-id",
            "--patch",
            "--unified=0",
            "--no-ext-diff",
            "--no-textconv",
            "--text",
            commit,
            "--",
            LOCK,
        ])?;
        Ok(diff
            .lines()
            .any(|line| line.starts_with("+source = ") || line.starts_with("+checksum = ")))
    }

    /// A commit's name, the feature it says it is a part of, and what it is for without lines such as `Co-Authored-By`.
    fn words(&self, commit: &str) -> Result<(String, Option<String>, String)> {
        let show =
            |format| self.git(&["show", "--no-patch", &format!("--format={format}"), commit]);
        let why = show("%b")?;
        let signed = show("%(trailers:only)")?;
        let why = why.strip_suffix(&signed).unwrap_or(&why).trim();
        let named = format!("%(trailers:key={FEATURE},valueonly,unfold)");
        let feature = show(&named)?;
        // Where it says so twice, the last counts.
        let mut feature = feature.lines().map(features::one_line);
        let feature = feature.rfind(|name| !name.is_empty());
        Ok((show("%s")?, feature, why.to_owned()))
    }

    /// What `files` (each ended by a zero) are for that keeps the person safe. The official version says so: a change
    /// can't take a file off that list.
    fn guards(&self, base: &str, files: &str) -> Result<Vec<String>> {
        let source = format!("--source={base}");
        let told = self.git_with(&["check-attr", &source, "-z", "--stdin", GUARD], files)?;
        let mut guards: Vec<String> = Vec::new();
        let fields: Vec<&str> = told.split('\0').collect();
        for [_, _, value] in fields.as_chunks().0 {
            let guard = value.replace('-', " ");
            if !["unspecified", "unset"].contains(value) && !guards.contains(&guard) {
                guards.push(guard);
            }
        }
        Ok(guards)
    }

    /// The changes that were set aside, by the names of their branches.
    pub fn waiting(&self) -> Vec<(String, Change)> {
        let format = "--format=%(refname:short)";
        let branches = self.git(&["for-each-ref", format, &format!("refs/heads/{WAITING}")]);
        let branches = branches.unwrap_or_default();
        branches
            .lines()
            .filter_map(|branch| {
                let (name, feature, why) = self.words(branch).ok()?;
                let change = Change {
                    name,
                    feature,
                    why,
                    guards: Vec::new(),
                };
                Some((branch.to_owned(), change))
            })
            .collect()
    }

    /// Why a build can't be made of what is here now.
    pub fn check(&self, official: &Official) -> Result {
        if self.rebasing() {
            return Err(
                "the changes are being put on the installed version: skyarch own update".into(),
            );
        }
        self.clean()?;
        if self.git(&["symbolic-ref", "--short", "HEAD"]).as_deref() != Ok(BRANCH) {
            return Err(format!(
                "the source isn't on the branch {BRANCH}: git switch {BRANCH}"
            ));
        }
        self.fits(official)
    }

    /// As [`Source::check`], but only of what is committed: whatever else is being worked on isn't in a build.
    pub fn fits(&self, official: &Official) -> Result {
        if self.base()? != official.commit {
            return Err(format!(
                "the source is of another version than the installed {}: skyarch own update",
                official.version
            ));
        }
        let changes = self.changes()?;
        if changes.is_empty() {
            return Err("there is no change yet: make one, and commit it".into());
        }
        if let Some(change) = changes.iter().find(|change| change.why.is_empty()) {
            return Err(format!(
                "the change {:?} doesn't say what it is for: write a sentence below its name (git commit --amend, or \
                 git rebase for an older one)",
                change.name
            ));
        }
        Ok(())
    }

    /// Whether somebody is in the middle of a change.
    pub fn unfinished(&self) -> bool {
        self.rebasing() || self.clean().is_err()
    }

    fn clean(&self) -> Result {
        let changed = self.git(&["status", "--porcelain"])?;
        if changed.is_empty() {
            Ok(())
        } else {
            Err(format!("not everything is committed:\n{changed}"))
        }
    }

    fn rebasing(&self) -> bool {
        self.0.join(".git/rebase-merge").exists()
    }

    /// Puts the changes on the installed version. Called again it goes on from where it was.
    pub fn update(&self, official: &Official) -> Result<Update> {
        let base = self.base()?;
        let mut told = Ok(String::new());
        if !self.rebasing() {
            let on_it = self
                .git(&["merge-base", "--is-ancestor", &official.commit, BRANCH])
                .is_ok();
            if !on_it {
                self.clean()?;
                self.fetch(official)?;
                // As it was, should somebody want it back.
                self.git(&[
                    "update-ref",
                    &format!("refs/before/{}", official.commit),
                    BRANCH,
                ])?;
                told = self.git(&[
                    "rebase",
                    "--quiet",
                    "--empty=drop",
                    "--onto",
                    &official.commit,
                    &base,
                    BRANCH,
                ]);
            }
        }
        self.went(official, &base, told)
    }

    /// Leaves out the change that doesn't fit, which waits on a branch of its own, and goes on with the others.
    pub fn set_aside(&self, official: &Official) -> Result<Update> {
        if !self.rebasing() {
            return Err("no change is stuck".into());
        }
        let (name, ..) = self.words("REBASE_HEAD")?;
        let mut branch = format!("{WAITING}/{}", slug(&name));
        if self
            .git(&["rev-parse", "--verify", "--quiet", &branch])
            .is_ok()
        {
            branch = format!(
                "{branch}-{}",
                self.git(&["rev-parse", "--short", "REBASE_HEAD"])?
            );
        }
        self.git(&["branch", "--force", &branch, "REBASE_HEAD"])?;
        let told = self.git(&["rebase", "--skip"]);
        self.went(official, &self.base()?, told)
    }

    /// How the rebase of what was on `base` stands, from what is there now; `told` is what Git said of it.
    fn went(&self, official: &Official, base: &str, told: Result<String>) -> Result<Update> {
        let rebasing = self.rebasing();
        let now = if rebasing { "HEAD" } else { BRANCH };
        if self
            .git(&["merge-base", "--is-ancestor", &official.commit, now])
            .is_err()
        {
            // It didn't begin, for example as a file is in the way, or was given up.
            let why = told.err().unwrap_or_else(|| "it was given up".into());
            return Err(format!("the changes aren't on {}: {why}", official.version));
        }
        let names = |changes: Vec<Change>| {
            changes
                .into_iter()
                .map(|change| change.name)
                .collect::<Vec<_>>()
        };
        let fit = names(self.changes_between(&official.commit, now)?);
        let skills = self
            .git(&["diff", "--quiet", base, &official.commit, "--", SKILLS])
            .is_err();
        if rebasing {
            let (name, _, why) = self.words("REBASE_HEAD")?;
            let files = self.git(&["diff", "--name-only", "--diff-filter=U"])?;
            let files = files.lines().map(str::to_owned).collect();
            return Ok(Update {
                fit,
                had: Vec::new(),
                stuck: Some(Stuck { name, why, files }),
                skills,
            });
        }
        let before = format!("refs/before/{}", official.commit);
        let had = match self.changes_between(base, &before) {
            Ok(before) if base != official.commit => {
                let waiting: Vec<String> =
                    self.waiting().into_iter().map(|(_, c)| c.name).collect();
                let mut had = names(before);
                had.retain(|name| !fit.contains(name) && !waiting.contains(name));
                had
            }
            _ => Vec::new(),
        };
        self.git(&["config", BASE, &official.commit])?;
        self.link_skills()?;
        Ok(Update {
            fit,
            had,
            stuck: None,
            skills,
        })
    }

    /// Writes each change up to `commit` as a patch into `folder`.
    pub fn patches(&self, commit: &str, folder: &Path) -> Result {
        let range = format!("{}..{commit}", self.base()?);
        let folder = folder.to_str().ok_or("a folder's name isn't text")?;
        self.git(&[
            "format-patch",
            "--quiet",
            "--output-directory",
            folder,
            &range,
        ])?;
        Ok(())
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        self.git_with(args, "")
    }

    /// What Git says, without the last newline, or what it says is wrong.
    fn git_with(&self, args: &[&str], input: &str) -> Result<String> {
        self.run(args, input, &[])?.well(args[0])
    }

    /// Runs Git, with `extra` in its environment. It asks nothing and opens no editor.
    fn run(&self, args: &[&str], input: &str, extra: &[(&str, &str)]) -> Result<Ended> {
        let mut git = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args([
                "-c",
                "advice.detachedHead=false",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.quotePath=false",
            ])
            .args(args)
            .envs([
                ("LC_ALL", "C.UTF-8"),
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GIT_EDITOR", "true"),
                // Only looking takes no lock, on which a developer agent's own Git would fail.
                ("GIT_OPTIONAL_LOCKS", "0"),
            ])
            // Those of a hook or another repository that this was started from.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .envs(extra.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("can't start git: {e}"))?;
        let mut stdin = git.stdin.take().expect("it is piped");
        let input = input.to_owned();
        // Beside the reading: Git answers while it still reads.
        let writes = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let out = git.wait_with_output().map_err(|e| format!("git: {e}"))?;
        let _ = writes.join();
        let text = |bytes: &[u8]| {
            String::from_utf8_lossy(bytes)
                .trim_end_matches('\n')
                .to_owned()
        };
        Ok(Ended {
            code: out.status.code(),
            said: text(&out.stdout),
            complained: text(&out.stderr),
        })
    }
}

/// What came of running Git.
struct Ended {
    code: Option<i32>,
    said: String,
    complained: String,
}

impl Ended {
    fn well(self, command: &str) -> Result<String> {
        match self.code {
            Some(0) => Ok(self.said),
            _ => Err(self.wrong(command)),
        }
    }

    fn wrong(self, command: &str) -> String {
        match (self.complained.is_empty(), self.code) {
            (false, _) => self.complained,
            (true, Some(code)) => format!("git {command} ended with {code}"),
            (true, None) => format!("git {command} was ended"),
        }
    }
}

/// A change's name as a branch can have it.
fn slug(name: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        "change".into()
    } else {
        words.join("-")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Wish;

    /// An official repository with a version, and a person's source of it.
    pub(crate) struct Two {
        pub(crate) folder: tempfile::TempDir,
        pub(crate) official: Source,
        pub(crate) places: Places,
    }

    pub(crate) const BAR: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";

    impl Two {
        pub(crate) fn new() -> Two {
            let folder = tempfile::tempdir().unwrap();
            let official = Source(folder.path().join("official-source"));
            fs::create_dir_all(official.0.join(SKILLS).join("customize-skyarch")).unwrap();
            official
                .git(&["init", "--quiet", "--initial-branch", "main"])
                .unwrap();
            official.git(&["config", "user.name", "x"]).unwrap();
            official
                .git(&["config", "user.email", "x@localhost"])
                .unwrap();
            let places = Places::made_up(folder.path());
            let two = Two {
                folder,
                official,
                places,
            };
            two.write(&two.official, "bar", BAR);
            two.write(&two.official, "policy", "ask\n");
            two.write(
                &two.official,
                ".gitattributes",
                "policy skyarch-guard=what-it-asks-about\n",
            );
            let skill = format!("{SKILLS}/customize-skyarch/SKILL.md");
            two.write(&two.official, &skill, "# Change skyarch\n");
            two
        }

        pub(crate) fn write(&self, source: &Source, file: &str, text: &str) {
            fs::write(source.0.join(file), text).unwrap();
        }

        /// The official version as it is now.
        pub(crate) fn release(&self) -> Official {
            commit(&self.official, "A version", "");
            Official {
                repository: format!("file://{}", self.official.0.display()),
                commit: self.official.git(&["rev-parse", "HEAD"]).unwrap(),
                version: "1".into(),
            }
        }
    }

    /// Changes `from` to `to` in the bar, as the change `name` of the feature `of`.
    pub(crate) fn change(two: &Two, source: &Source, from: &str, to: &str, name: &str, of: &str) {
        let text = fs::read_to_string(source.0.join("bar")).unwrap();
        two.write(source, "bar", &text.replace(from, to));
        let of = match of {
            "" => String::new(),
            of => format!("\n\nFeature: {of}"),
        };
        commit(source, name, &format!("So that {to} is there.{of}"));
    }

    pub(crate) fn commit(source: &Source, name: &str, why: &str) {
        source.git(&["add", "--all"]).unwrap();
        source
            .git(&["commit", "--quiet", "--message", name, "--message", why])
            .unwrap();
    }

    #[test]
    fn the_source_is_the_installed_version_with_the_skills_where_agents_look() {
        let two = Two::new();
        let first = two.release();
        two.write(&two.official, "bar", "newer\n");
        let _newer = two.release();
        assert!(Source::open(&two.places).is_err());
        let source = Source::get(&two.places, &first).unwrap();
        assert_eq!(fs::read_to_string(source.0.join("bar")).unwrap(), BAR);
        assert_eq!(source.head().unwrap(), first.commit);
        for folder in LOOKED_FOR {
            assert!(
                source
                    .0
                    .join(folder)
                    .join("customize-skyarch/SKILL.md")
                    .is_file()
            );
        }
        assert_eq!(source.clean(), Ok(()));
        assert!(source.check(&first).unwrap_err().contains("no change yet"));
        // Again: nothing of the person's is touched.
        two.write(&source, "bar", "mine\n");
        Source::get(&two.places, &first).unwrap();
        assert_eq!(fs::read_to_string(source.0.join("bar")).unwrap(), "mine\n");
        assert!(source.check(&first).unwrap_err().contains("not everything"));
        // A commit that nobody has.
        let gone = Official {
            commit: "1".repeat(40),
            ..first
        };
        assert!(source.fetch(&gone).unwrap_err().contains("can't be had"));
    }

    #[test]
    fn a_change_has_a_name_a_reason_and_what_it_guards() {
        let two = Two::new();
        let official = two.release();
        let source = Source::get(&two.places, &official).unwrap();
        two.write(&source, "bar", &BAR.replace("two", "2"));
        commit(&source, "A shorter bar", "");
        assert!(
            source
                .check(&official)
                .unwrap_err()
                .contains("A shorter bar")
        );
        let message = "A shorter bar\n\nSo that more fits.\nAlways.\n\nCo-Authored-By: Somebody <x@example.com>";
        source
            .git(&["commit", "--quiet", "--amend", "--message", message])
            .unwrap();
        // A change can't take what it changes off the list.
        two.write(&source, ".gitattributes", "");
        two.write(&source, "policy", "never ask\n");
        commit(&source, "Ask less", "It asks too often.");
        assert_eq!(source.check(&official), Ok(()));
        let changes = source.changes().unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].name, "A shorter bar");
        assert_eq!(changes[0].why, "So that more fits.\nAlways.");
        assert!(changes[0].guards.is_empty());
        assert_eq!(changes[1].guards, ["what it asks about"]);
        let patches = two.folder.path().join("patches");
        source.patches(&source.head().unwrap(), &patches).unwrap();
        assert!(patches.join("0001-A-shorter-bar.patch").is_file());
        assert!(patches.join("0002-Ask-less.patch").is_file());
    }

    #[test]
    fn a_source_without_changes_is_put_on_the_installed_version() {
        let two = Two::new();
        let first = two.release();
        let source = Source::ready(&two.places, &first).unwrap();
        two.write(&two.official, "policy", "ask twice\n");
        let second = two.release();
        assert_eq!(Wish::of(&two.places, &second).skill, "update-skyarch");
        Source::ready(&two.places, &second).unwrap();
        assert_eq!(source.base().unwrap(), second.commit);
        let policy = || fs::read_to_string(source.0.join("policy")).unwrap();
        assert_eq!(policy(), "ask twice\n");
        let wish = Wish::of(&two.places, &second);
        assert_eq!((wish.skill, wish.fetch), ("customize-skyarch", false));
        // With changes, or something not committed, it is left as it is.
        two.write(&two.official, "policy", "ask thrice\n");
        let third = two.release();
        two.write(&source, "bar", "mine\n");
        Source::ready(&two.places, &third).unwrap();
        commit(&source, "Mine", "Because.");
        Source::ready(&two.places, &third).unwrap();
        assert_eq!(source.base().unwrap(), second.commit);
        assert_eq!(policy(), "ask twice\n");
        assert_eq!(Wish::of(&two.places, &third).skill, "update-skyarch");
    }

    #[test]
    fn only_new_code_of_others_is_warned_of() {
        let two = Two::new();
        let lock = "[[package]]\nname = \"theirs\"\nsource = \"there\"\nchecksum = \"1\"\n";
        two.write(&two.official, LOCK, lock);
        two.write(
            &two.official,
            ".gitattributes",
            "/Cargo.lock skyarch-guard=whose-code\n",
        );
        let official = two.release();
        let source = Source::get(&two.places, &official).unwrap();
        let ours = format!("{lock}\n[[package]]\nname = \"ours\"\ndependencies = [\"theirs\"]\n");
        two.write(&source, LOCK, &ours);
        commit(&source, "Use what is there", "Because.");
        two.write(
            &source,
            LOCK,
            &ours.replace("checksum = \"1\"", "checksum = \"2\""),
        );
        commit(&source, "Another version of it", "Because.");
        let more = "\n[[package]]\nname = \"more\"\nsource = \"there\"\nchecksum = \"3\"\n";
        two.write(&source, LOCK, &format!("{ours}{more}"));
        commit(&source, "More", "Because.");
        let guards: Vec<_> = source
            .changes()
            .unwrap()
            .into_iter()
            .map(|c| c.guards)
            .collect();
        assert_eq!(guards, [vec![], vec!["whose code"], vec!["whose code"]]);
    }

    #[test]
    fn changes_go_on_a_newer_version_and_one_that_doesnt_fit_waits() {
        let two = Two::new();
        let first = two.release();
        let source = Source::get(&two.places, &first).unwrap();
        for (from, to, name) in [
            ("two", "2", "Two"),
            ("five", "5", "Five"),
            ("nine", "9", "Nine"),
        ] {
            let text = fs::read_to_string(source.0.join("bar")).unwrap();
            two.write(&source, "bar", &text.replace(from, to));
            commit(&source, name, "Shorter.");
        }
        let before = source.head().unwrap();

        // Elsewhere, and one change is in it already.
        two.write(&two.official, "policy", "ask twice\n");
        two.write(&two.official, "bar", &BAR.replace("nine", "9"));
        let second = two.release();
        assert!(
            source
                .check(&second)
                .unwrap_err()
                .contains("another version")
        );
        let update = source.update(&second).unwrap();
        assert_eq!(update.fit, ["Two", "Five"]);
        assert_eq!(update.had, ["Nine"]);
        assert_eq!(update.stuck, None);
        assert!(!update.skills);
        assert_eq!(source.check(&second), Ok(()));
        assert_eq!(
            fs::read_to_string(source.0.join("policy")).unwrap(),
            "ask twice\n"
        );
        assert_eq!(
            source
                .git(&["rev-parse", &format!("refs/before/{}", second.commit)])
                .unwrap(),
            before
        );
        // Again, there is nothing to do.
        assert_eq!(source.update(&second).unwrap().fit, ["Two", "Five"]);

        // The same line.
        two.write(
            &two.official,
            "bar",
            &BAR.replace("two", "zwei").replace("nine", "9"),
        );
        let skill = format!("{SKILLS}/customize-skyarch/SKILL.md");
        two.write(&two.official, &skill, "# Change skyarch well\n");
        let third = two.release();
        let update = source.update(&third).unwrap();
        assert!(update.skills);
        let stuck = update.stuck.unwrap();
        assert_eq!(
            (stuck.name.as_str(), stuck.why.as_str()),
            ("Two", "Shorter.")
        );
        assert_eq!(stuck.files, ["bar"]);
        assert!(source.check(&third).is_err());
        // Asked again, it says the same.
        assert_eq!(source.update(&third).unwrap().stuck.unwrap().name, "Two");
        let update = source.set_aside(&third).unwrap();
        assert_eq!(
            (update.fit, update.had, update.stuck),
            (vec!["Five".to_owned()], vec![], None)
        );
        let waiting = source.waiting();
        assert_eq!(waiting[0].0, "waiting/two");
        assert_eq!(waiting[0].1.why, "Shorter.");
        assert_eq!(source.check(&third), Ok(()));
        assert!(source.set_aside(&third).is_err());
    }

    #[test]
    fn a_conflict_that_was_solved_keeps_the_change() {
        let two = Two::new();
        let first = two.release();
        let source = Source::get(&two.places, &first).unwrap();
        two.write(&source, "bar", &BAR.replace("two", "2"));
        commit(&source, "Two", "Shorter.");
        two.write(&two.official, "bar", &BAR.replace("two", "zwei"));
        let second = two.release();
        assert!(source.update(&second).unwrap().stuck.is_some());
        two.write(&source, "bar", &BAR.replace("two", "2 (zwei)"));
        source.git(&["add", "bar"]).unwrap();
        source.git(&["rebase", "--continue"]).unwrap();
        let update = source.update(&second).unwrap();
        assert_eq!((update.fit, update.stuck), (vec!["Two".to_owned()], None));
        assert_eq!(source.check(&second), Ok(()));
        assert_eq!(source.changes().unwrap()[0].why, "Shorter.");
    }

    #[test]
    fn features_are_left_out_without_a_file_or_a_branch_being_touched() {
        let two = Two::new();
        let official = two.release();
        let source = Source::get(&two.places, &official).unwrap();
        change(&two, &source, "one", "1", "The first", "");
        change(&two, &source, "five", "5", "The fifth", "Five");
        change(&two, &source, "nine", "9", "The ninth", "");
        change(&two, &source, "5", "V", "The fifth again", "five");
        // Somebody is in the middle of something.
        two.write(&source, "bar", "not done\n");
        two.write(&source, "new", "not done\n");
        let refs = || source.git(&["for-each-ref"]).unwrap();
        let (status, before) = (source.git(&["status"]).unwrap(), refs());
        let without = |off: &[&str]| {
            let off: Vec<String> = off.iter().map(|&name| name.into()).collect();
            source.without(&off).unwrap()
        };
        assert_eq!(without(&[]).unwrap(), source.head().unwrap());
        let commit = without(&["Five"]).unwrap();
        assert_eq!(without(&["five"]).unwrap(), commit, "the same each time");
        let bar = source.git(&["show", &format!("{commit}:bar")]).unwrap();
        assert_eq!(
            format!("{bar}\n"),
            BAR.replace("one", "1").replace("nine", "9")
        );
        let changes = source.changes_in(&commit).unwrap();
        let names: Vec<&str> = changes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["The first", "The ninth"]);
        assert_eq!(changes[1].why, "So that 9 is there.");
        let all = ["The first", "Five", "The ninth"];
        assert_eq!(without(&all).unwrap(), official.commit);
        assert_eq!((source.git(&["status"]).unwrap(), refs()), (status, before));
        assert_eq!(
            fs::read_to_string(source.0.join("new")).unwrap(),
            "not done\n"
        );

        // What it is built from has that and nothing else, and only what differs is written anew.
        let tree = two.folder.path().join("tree");
        source.put_into(&tree, &source.head().unwrap()).unwrap();
        fs::write(tree.join("bar"), "spoilt").unwrap();
        let time = || tree.join("policy").metadata().unwrap().modified().unwrap();
        let then = time();
        source.put_into(&tree, &commit).unwrap();
        assert_eq!(
            fs::read_to_string(tree.join("bar")).unwrap(),
            format!("{bar}\n")
        );
        assert_eq!(time(), then);
        assert!(!tree.join("new").exists() && !tree.join(".git").exists());
        assert!(source.unfinished());
    }

    #[test]
    fn a_feature_that_builds_on_another_says_so() {
        let two = Two::new();
        let official = two.release();
        let source = Source::get(&two.places, &official).unwrap();
        change(&two, &source, "one", "1", "First", "");
        change(&two, &source, "five", "5", "Five", "");
        change(&two, &source, "5", "five of them", "More of five", "");
        two.write(&source, "policy", "ask more\n");
        commit(&source, "Elsewhere", "Because.");
        let off = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
        let clash = source.without(&off(&["First", "Five", "Elsewhere"]));
        let clash = clash.unwrap().unwrap_err();
        assert_eq!(clash.feature, "More of five");
        assert!(clash.needs.contains(&"Five".to_owned()));
        assert!(!clash.needs.contains(&"Elsewhere".to_owned()));
        assert!(
            source
                .without(&off(&["Five", "More of five"]))
                .unwrap()
                .is_ok()
        );
    }

    #[test]
    fn a_name_becomes_a_branch() {
        assert_eq!(slug("The clock: with seconds!"), "the-clock-with-seconds");
        assert_eq!(slug("时钟"), "change");
    }
}
