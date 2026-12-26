//! Codex (<https://learn.chatgpt.com/docs>), in folders of skyarch's own.
//!
//! It is OpenAI's program as they publish it, which skyarch neither changes nor passes on: the user
//! has skyarch download it. Another that they install for their own work has its own version, account,
//! settings and history, and neither knows of the other.
//!
//! - `$XDG_DATA_HOME/skyarch/codex`: `program/<version>`; `config`, its `CODEX_HOME`, with its sign-in
//!   and the providers the user added in skyarch;
//! - `$XDG_RUNTIME_DIR/skyarch/codex`: all else, in memory: its database, logs, home, working and
//!   temporary folder.
//!
//! skyarch reads none of its sign-ins. The settings an administrator has for every Codex on the
//! computer (`/etc/codex`) hold for this one too.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;

use crate::own::{self, Archive, Passing, Program, Sums};
use crate::{Error, Result, agents};

/// The agent's ID.
pub const ID: &str = "codex";

/// The program: what <https://releases.openai.com/codex/channels/latest> named on 2026-12-23. OpenAI has
/// no other channel for finished versions.
pub const PROGRAM: Program = Program {
    name: "Codex",
    version: "0.180.0",
    release: "https://releases.openai.com/codex/releases/0.180.0",
    sums: Sums::List("codex-package_SHA256SUMS"),
    archives: &[
        Archive {
            arch: "x86_64",
            file: "codex-package-x86_64-unknown-linux-musl.tar.gz",
            sha256: "2cb8bcc392ab7d5a18e767bbd7350fbd88d499ada25d6ba7baaf33dc10b70cb2",
        },
        Archive {
            arch: "aarch64",
            file: "codex-package-aarch64-unknown-linux-musl.tar.gz",
            sha256: "bb96fb69894e0047233cb116a231cb14048c48245dd3a78cc4133925e5c580d8",
        },
    ],
    path: "bin/codex",
};

/// What it can be signed out of, as skyarch names it.
pub const ACCOUNT: &str = "openai";

/// The way to sign in with a code, typed in on another device.
pub const DEVICE: &str = "device";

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

    /// Codex's own command `args` (`app-server`, `login status`) with nothing of the user's
    /// environment, in the folder `passing`. The only way to start it. What asks one of the providers they
    /// added is given that one's key ([`Places::give_key`]).
    pub fn command(&self, passing: &Passing, args: &[&str]) -> Result<Command> {
        let program = self.to_start()?;
        let config = self.root.join("config");
        // It doesn't start without.
        own::folder(&config)?;
        let (home, temporary) = (passing.folder("home")?, passing.folder("tmp")?);
        let mut command = own::command(&program, &home, &temporary);
        command
            .current_dir(passing.folder("work")?)
            .env("CODEX_HOME", &config)
            .env("CODEX_SQLITE_HOME", passing.folder("state")?)
            .args(args);
        let log = serde_json::Value::from(passing.folder("log")?.display().to_string());
        // Over what any file says.
        for setting in [
            // A keyring has one entry for all of a user's.
            "cli_auth_credentials_store=\"file\"".to_owned(),
            "mcp_oauth_credentials_store=\"file\"".to_owned(),
            // Another version is a change to `PROGRAM`.
            "check_for_update_on_startup=false".to_owned(),
            "history.persistence=\"none\"".to_owned(),
            format!("log_dir={log}"),
        ] {
            command.args(["-c", &setting]);
        }
        Ok(command)
    }

    /// The user's own configuration; empty without one, and for one that can't be read: Codex says itself
    /// what is wrong with it.
    fn configured(&self) -> Result<toml::Table> {
        let text = match fs::read_to_string(self.root.join("config/config.toml")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(toml::Table::new()),
            text => text?,
        };
        Ok(text.parse().unwrap_or_default())
    }

    /// The provider that answers where a model names none, if the configuration sets one.
    pub fn provider(&self) -> Option<String> {
        let config = self.configured().ok()?;
        Some(config.get("model_provider")?.as_str()?.to_owned())
    }

    /// Gives `command` the key of the provider `id`, which the conversation it is for asks: Codex sends it there
    /// itself, so what runs in it could read it.
    pub fn give_key(&self, command: &mut Command, id: &str) -> Result<()> {
        if let Some(name) = self.key_of(id)?
            && let Some(key) = std::env::var_os(&name)
        {
            command.env(name, key);
        }
        Ok(())
    }

    /// The variable with the key that its configuration names for the provider `id`. One that skyarch wouldn't
    /// have taken is none.
    fn key_of(&self, id: &str) -> Result<Option<String>> {
        let config = self.configured()?;
        let provider = config.get("model_providers").and_then(|all| all.get(id));
        let name = provider.and_then(|provider| provider.get("env_key")?.as_str());
        Ok(name
            .filter(|name| key_variable(name).is_ok())
            .map(str::to_owned))
    }

    /// Its own sign-in: for the user, in a terminal. What they type goes to it alone. `way`: none for
    /// the browser, or [`DEVICE`]; with `api_key` it reads a key.
    pub fn sign_in(&self, passing: &Passing, way: Option<&str>, api_key: bool) -> Result<Command> {
        let args: &[&str] = match (way, api_key) {
            (None, false) => &["login"],
            (None, true) => &["login", "--with-api-key"],
            (Some(DEVICE), false) => &["login", "--device-auth"],
            (Some(other), _) => {
                return Err(Error::Invalid(format!(
                    "Codex has no sign-in {other:?}: it has {DEVICE}, or --api-key"
                )));
            }
        };
        let mut command = self.command(passing, args)?;
        own::in_terminal(&mut command);
        Ok(command)
    }

    /// Its own sign-out, which asks nothing.
    pub fn sign_out(&self, passing: &Passing) -> Result<Command> {
        self.command(passing, &["logout"])
    }
}

/// Checks that `name` may be the variable of the user's environment that has a provider's key: it is
/// the one thing of theirs that Codex is given, so it can't be one that means something else to it.
pub fn key_variable(name: &str) -> Result<()> {
    let refused = |why: &str| Err(Error::Invalid(format!("{name:?} {why}")));
    let mut bytes = name.bytes();
    let named = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !named {
        return refused("isn't the name of a variable");
    }
    let upper = name.to_ascii_uppercase();
    let own = ["CODEX_", "OPENAI_", "CLAUDE_", "ANTHROPIC_", "LD_"];
    let set = ["HOME", "PATH", "LANG", "TMPDIR", "TERM", "BROWSER"];
    if own.iter().any(|prefix| upper.starts_with(prefix)) || set.contains(&&*upper) {
        return refused(
            "isn't passed on to Codex, which would take it for a setting of its own: have the key \
             in a variable of another name",
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_with_nothing_of_the_users() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        // `env` itself would take the settings for its own.
        let stand_in = root.path().join("stand-in");
        fs::write(&stand_in, "#!/bin/sh\nexec /usr/bin/env\n").unwrap();
        fs::set_permissions(&stand_in, fs::Permissions::from_mode(0o755)).unwrap();
        let places = Places::under(root.path().join("codex")).with_program(stand_in);
        let passing = Passing::under(&root.path().join("run")).unwrap();
        let mut command = places.command(&passing, &["login", "status"]).unwrap();
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(args[..2], ["login", "status"]);
        for forced in [
            "cli_auth_credentials_store=\"file\"",
            "check_for_update_on_startup=false",
            "history.persistence=\"none\"",
        ] {
            assert!(args.iter().any(|arg| arg == forced), "{args:?}");
        }
        let said = String::from_utf8(command.output().unwrap().stdout).unwrap();
        let mut names: Vec<&str> = Vec::new();
        for line in said.lines() {
            let (name, value) = line.split_once('=').unwrap();
            // The shell's.
            if ["PWD", "SHLVL", "_", "OLDPWD"].contains(&name) {
                continue;
            }
            names.push(name);
            // Only its sign-in and providers stay.
            if value.starts_with('/') && name != "PATH" {
                let within = if name == "CODEX_HOME" {
                    root.path().join("codex")
                } else {
                    passing.path().to_owned()
                };
                assert!(value.starts_with(within.to_str().unwrap()), "{line}");
            }
        }
        names.sort_unstable();
        let expected = "CODEX_HOME CODEX_SQLITE_HOME HOME LANG PATH TMPDIR";
        assert_eq!(names.join(" "), expected);
    }

    #[test]
    fn only_the_key_of_the_provider_that_is_asked_is_passed_on() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("codex"));
        assert_eq!(places.key_of("a").unwrap(), None);
        own::folder(&root.path().join("codex/config")).unwrap();
        let config = root.path().join("codex/config/config.toml");
        let text = "model = \"x\"\n[model_providers.a]\nname = \"A\"\nenv_key = \"GATEWAY_KEY\"\n\
                    [model_providers.b]\nenv_key = \"OPENAI_API_KEY\"\n[model_providers.c]\n";
        fs::write(&config, text).unwrap();
        assert_eq!(places.key_of("a").unwrap().unwrap(), "GATEWAY_KEY");
        for other in ["b", "c", "openai", "skyarch"] {
            assert_eq!(places.key_of(other).unwrap(), None);
        }
        assert_eq!(places.provider(), None);
        fs::write(&config, format!("model_provider = \"a\"\n{text}")).unwrap();
        assert_eq!(places.provider().as_deref(), Some("a"));
        fs::write(&config, "cut o").unwrap();
        assert_eq!(places.key_of("a").unwrap(), None);
        for bad in [
            "",
            "A B",
            "1A",
            "A=B",
            "PATH",
            "home",
            "CODEX_HOME",
            "LD_PRELOAD",
        ] {
            assert!(key_variable(bad).is_err(), "{bad}");
        }
        assert!(key_variable("Gateway_Key2").is_ok());
    }

    #[test]
    fn every_way_to_sign_in_is_its_own() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("codex"));
        let passing = Passing::under(&root.path().join("run")).unwrap();
        let args = |way, key| -> Vec<String> {
            let command = places.sign_in(&passing, way, key).unwrap();
            let args = command.get_args().map(|a| a.to_str().unwrap().to_owned());
            args.take_while(|a| a != "-c").collect()
        };
        assert_eq!(args(None, false), ["login"]);
        assert_eq!(args(None, true), ["login", "--with-api-key"]);
        assert_eq!(args(Some("device"), false), ["login", "--device-auth"]);
        assert!(places.sign_in(&passing, Some("--x"), false).is_err());
    }
}
