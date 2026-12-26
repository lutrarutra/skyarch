//! Claude Code (<https://code.claude.com>), in folders of skyarch's own.
//!
//! It is Anthropic's program as they publish it, which skyarch neither changes nor passes on: the
//! user has skyarch download it. Another that they install for their own work has its own version,
//! account, settings and history, and neither knows of the other.
//!
//! - `$XDG_DATA_HOME/skyarch/claude-code`: `program/<version>`; `config`, its `CLAUDE_CONFIG_DIR`, with
//!   its sign-in and what it notes for itself; `anthropic`, where it keeps a sign-in to the Claude
//!   Console without an API key, which isn't in the former;
//! - `$XDG_RUNTIME_DIR/skyarch/claude-code`: all else, in memory: its home, working and temporary folder.
//!
//! skyarch reads none of its sign-ins. The settings an administrator has for every Claude Code on the
//! computer (`/etc/claude-code`) hold for this one too.

use std::path::PathBuf;
use std::process::Command;

use crate::own::{self, Archive, Passing, Program, Sums};
use crate::{Error, Result, agents};

/// The agent's ID.
pub const ID: &str = "claude-code";

/// The program: what `stable` in <https://downloads.claude.ai/claude-code-releases> named on 2026-12-23.
pub const PROGRAM: Program = Program {
    name: "Claude Code",
    version: "2.1.352",
    release: "https://downloads.claude.ai/claude-code-releases/2.1.352",
    sums: Sums::Manifest("manifest.json"),
    archives: &[
        Archive {
            arch: "x86_64",
            file: "linux-x64/claude",
            sha256: "8bc94a846d365351c589c3e249b3c15de0f4fa7b17e32b903ad137d9cfdfa2fa",
        },
        Archive {
            arch: "aarch64",
            file: "linux-arm64/claude",
            sha256: "c8cb45c2b0d99c8ff8c8d5c82bee3164a367da500de74635afb656278edf8588",
        },
    ],
    path: "claude",
};

/// What it can be signed out of, as skyarch names it.
pub const ACCOUNT: &str = "anthropic";

/// The ways to sign in that `claude auth login` has an option for; it takes the first without one.
pub const WAYS: &[&str] = &["claudeai", "console", "sso"];

/// Its folders.
#[derive(Debug, Clone)]
pub struct Places {
    root: PathBuf,
    /// A stand-in, or a copy installed elsewhere.
    program: Option<PathBuf>,
    /// The user's: it is only started if they have it so ([`agents::program`]).
    users: bool,
}

impl Places {
    /// The user's.
    pub fn user() -> Result<Places> {
        Ok(Places {
            users: true,
            ..Places::under(own::data(ID)?)
        })
    }

    pub fn under(root: PathBuf) -> Places {
        Places {
            root,
            program: None,
            users: false,
        }
    }

    /// The same with another program, for a test.
    pub fn with_program(self, program: PathBuf) -> Places {
        Places {
            program: Some(program),
            users: false,
            ..self
        }
    }

    /// Where its versions are installed.
    pub fn programs(&self) -> PathBuf {
        self.root.join("program")
    }

    /// Where the program is, once installed.
    pub fn program(&self) -> PathBuf {
        self.program
            .clone()
            .unwrap_or_else(|| PROGRAM.at(&self.programs()))
    }

    /// The program for a start of it, asked for each time.
    fn to_start(&self) -> Result<PathBuf> {
        if self.users {
            agents::users_program(ID)
        } else {
            Ok(self.program())
        }
    }

    /// Claude Code with nothing of the user's environment, in the folder `passing`. The only way to
    /// start it.
    pub fn command(&self, passing: &Passing) -> Result<Command> {
        let program = self.to_start()?;
        let folder = |name: &str| {
            let dir = self.root.join(name);
            own::folder(&dir).map(|()| dir)
        };
        let (home, temporary) = (passing.folder("home")?, passing.folder("tmp")?);
        let mut command = own::command(&program, &home, &temporary);
        command
            .current_dir(passing.folder("work")?)
            .env("CLAUDE_CONFIG_DIR", folder("config")?)
            .env("ANTHROPIC_CONFIG_DIR", folder("anthropic")?)
            // What an account has on claude.ai would come with its sign-in.
            .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
        for on in [
            // Another version is a change to `PROGRAM`.
            "DISABLE_UPDATES",
            "DISABLE_AUTOUPDATER",
            "CLAUDE_CODE_SKIP_PROMPT_HISTORY",
            "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
            "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
            "CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL",
        ] {
            command.env(on, "1");
        }
        Ok(command)
    }

    /// Its own sign-in, `way` being one of [`WAYS`]: for the user, in a terminal. What they type goes
    /// to it alone.
    pub fn sign_in(&self, passing: &Passing, way: Option<&str>) -> Result<Command> {
        if let Some(other) = way.filter(|way| !WAYS.contains(way)) {
            return Err(Error::Invalid(format!(
                "Claude Code has no sign-in {other:?}: it has {}",
                WAYS.join(", ")
            )));
        }
        let mut command = self.command(passing)?;
        command.args(["auth", "login"]);
        if let Some(way) = way {
            command.arg(format!("--{way}"));
        }
        own::in_terminal(&mut command);
        Ok(command)
    }

    /// Its own sign-out, which asks nothing.
    pub fn sign_out(&self, passing: &Passing) -> Result<Command> {
        let mut command = self.command(passing)?;
        command.args(["auth", "logout"]);
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_with_nothing_of_the_users() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("claude-code"));
        let places = places.with_program("/usr/bin/env".into());
        let passing = Passing::under(&root.path().join("run")).unwrap();
        let said = places.command(&passing).unwrap().output().unwrap();
        let said = String::from_utf8(said.stdout).unwrap();
        let mut names: Vec<&str> = Vec::new();
        for line in said.lines() {
            let (name, value) = line.split_once('=').unwrap();
            names.push(name);
            // Only its sign-ins stay.
            let stays = ["CLAUDE_CONFIG_DIR", "ANTHROPIC_CONFIG_DIR"].contains(&name);
            if value.starts_with('/') && name != "PATH" {
                let within = if stays {
                    root.path().join("claude-code")
                } else {
                    passing.path().to_owned()
                };
                assert!(value.starts_with(within.to_str().unwrap()), "{line}");
            }
        }
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "ANTHROPIC_CONFIG_DIR",
                "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
                "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
                "CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL",
                "CLAUDE_CODE_SKIP_PROMPT_HISTORY",
                "CLAUDE_CONFIG_DIR",
                "DISABLE_AUTOUPDATER",
                "DISABLE_UPDATES",
                "ENABLE_CLAUDEAI_MCP_SERVERS",
                "HOME",
                "LANG",
                "PATH",
                "TMPDIR",
            ]
        );
    }

    #[test]
    fn every_way_to_sign_in_is_its_own() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("claude-code"));
        let passing = Passing::under(&root.path().join("run")).unwrap();
        let args = |way| -> Vec<String> {
            let command = places.sign_in(&passing, way).unwrap();
            let args = command.get_args();
            args.map(|a| a.to_str().unwrap().to_owned()).collect()
        };
        assert_eq!(args(None), ["auth", "login"]);
        assert_eq!(args(Some("console")), ["auth", "login", "--console"]);
        for bad in ["", "--console", "email"] {
            assert!(places.sign_in(&passing, Some(bad)).is_err(), "{bad}");
        }
    }
}
