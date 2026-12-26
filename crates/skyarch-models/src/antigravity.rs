//! Google's Antigravity CLI (`agy`), kept in a folder of skyarch's own and only ever started
//! confined.
//!
//! Unlike the other harnesses it can't be told to have no tools of its own for certain, it loads
//! whatever lies in its configuration, and it takes the user's keyring for its sign-in when it
//! finds the session bus. So everything about it is under `$XDG_DATA_HOME/skyarch/antigravity`,
//! never `~/.gemini`:
//!
//! - `program/<version>/agy`: the version tried with skyarch, which doesn't update itself;
//! - `home`: its `$HOME`, with its sign-in, which skyarch never reads;
//! - `work`: the empty folder it works in.
//!
//! [`Places::command`] is the only way to start it: with an environment of its own and Landlock's
//! rules (`skyarch_confine`), or not at all.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use serde_json::{Value, json};
use skyarch_confine::Confinement;
use skyarch_model::Effort;

use crate::{Error, Result, agents, own};

/// The agent's ID.
pub const ID: &str = "antigravity";
/// The version skyarch installs and starts: the one it was tried with. What confines it rests on
/// how it behaves, so another is a change to skyarch.
pub const VERSION: &str = if cfg!(target_arch = "aarch64") {
    "1.6.4"
} else {
    "1.6.1"
};
/// The agent file's name, as `--agent` has it.
pub const AGENT: &str = "skyarch";

/// The models it can ask with a key of the person's, and their efforts, as `agy models` names them then (1.6.4).
/// Another one is refused, also as one of its `customModels`: with an address like the gateway's it asks for a
/// path that has the whole address in it.
pub const BY_KEY: [(&str, &[Effort]); 7] = {
    use Effort::{High, Low, Medium, XHigh};
    [
        ("gemini-4-neon", &[Low, Medium, High, XHigh]),
        ("gemini-4-hydrogen", &[Low, Medium, High, XHigh]),
        ("gemini-4-carbon", &[Low, Medium, High]),
        ("gemini-4-argon", &[Low, Medium, High]),
        ("gemini-3.8-flash", &[Low, Medium, High]),
        ("gemini-3.7-flash", &[Low, Medium, High]),
        ("gemini-3.6-flash", &[Low, Medium, High]),
    ]
};

/// What its files in `/proc`, `/sys` and `/etc` say of the computer, which its runtime reads.
const RUNTIME_READS: [&str; 6] = [
    "/etc/ca-certificates",
    "/dev/zero",
    "/proc/meminfo",
    "/proc/cpuinfo",
    "/proc/stat",
    "/sys/devices/system/cpu",
];
const HTTPS: u16 = 443;

/// Its folders.
#[derive(Debug, Clone)]
pub struct Places {
    root: PathBuf,
    /// The user's: it is only started if they have it so ([`agents::program`]).
    users: bool,
    /// A stand-in's programs, in tests; then it is confined as far as the kernel can.
    #[cfg(feature = "stand-in")]
    stand_in: Option<Vec<PathBuf>>,
}

/// What a start of it is for, and so what it may reach besides its own folder and Google.
#[derive(Debug, Clone, Copy)]
pub enum Purpose<'a> {
    /// Asking it something itself answers: its version, models, limits.
    Ask,
    /// A conversation, with skyarch's tools: `skyarch` relays them to the daemon's `socket`.
    Converse { skyarch: &'a Path, socket: &'a Path },
    /// The same with one of the person's own models, asked at this port of this computer: it needs no other
    /// address then, and Google's aren't open to it.
    ConverseAt {
        skyarch: &'a Path,
        socket: &'a Path,
        port: u16,
    },
    /// The user's own sign-in, in the terminal it is started from.
    SignIn,
}

/// Whether this computer's kernel can confine it, without which it isn't started.
pub fn can_be_confined() -> Result<()> {
    Confinement::new().map(|_| ()).map_err(unconfined)
}

fn unconfined(e: impl std::fmt::Display) -> Error {
    invalid(format!("Antigravity only runs confined, and can't be: {e}"))
}

fn invalid(e: impl std::fmt::Display) -> Error {
    Error::Invalid(e.to_string())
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
            users: false,
            #[cfg(feature = "stand-in")]
            stand_in: None,
        }
    }

    /// Those of a stand-in in a test, which may also run and read `programs`.
    #[cfg(feature = "stand-in")]
    pub fn of_stand_in(root: PathBuf, programs: &[&str]) -> Places {
        Places {
            root,
            users: false,
            stand_in: Some(programs.iter().map(PathBuf::from).collect()),
        }
    }

    /// Where the program is, once installed.
    pub fn program(&self) -> PathBuf {
        self.root.join("program").join(VERSION).join("agy")
    }

    /// The program for a start of it, asked for each time.
    fn to_start(&self) -> Result<PathBuf> {
        if self.users {
            return agents::users_program(ID);
        }
        Some(self.program())
            .filter(|program| program.is_file())
            .ok_or_else(|| invalid("Antigravity isn't installed"))
    }

    /// Its `$HOME`.
    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn temporary(&self) -> PathBuf {
        self.home().join("tmp")
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// Its state: its sign-in, conversations and settings. All of its home it may change, with
    /// the temporary folder.
    fn state(&self) -> PathBuf {
        self.home().join(".gemini/antigravity-cli")
    }

    /// Its configuration, which it only reads: the agent and the MCP server.
    fn config(&self) -> PathBuf {
        self.home().join(".gemini/config")
    }

    /// Where it notes the folder it works in as a "project", which 1.6.4 does before a conversation: all of its
    /// configuration that it may change.
    fn projects(&self) -> PathBuf {
        self.config().join("projects")
    }

    pub fn settings(&self) -> PathBuf {
        self.state().join("settings.json")
    }

    /// Its settings where it asks Gemini with a key of the person's, not with its sign-in
    /// (<https://antigravity.google/docs/settings>): written for that, beside the others, and given with
    /// `--settings`.
    pub fn settings_by_key(&self) -> Result<PathBuf> {
        let at = self.state().join("settings-key.json");
        let mut all: Value =
            serde_json::from_str(&settings(&self.pictures(), &self.work())).map_err(invalid)?;
        all["modelProvider"] = json!("gemini");
        own::write(&at, &all.to_string())?;
        Ok(at)
    }

    /// Where it keeps the pictures skyarch's tools give it, by conversation.
    fn pictures(&self) -> PathBuf {
        self.state().join("brain")
    }

    /// Whether `path` is in the folder with the pictures of `conversation`, links followed: also when
    /// that folder is itself behind one, and Antigravity names it as it is.
    pub fn is_picture_of(&self, conversation: &str, path: &Path) -> bool {
        let plain = path.is_absolute() && !path.components().any(|p| p == Component::ParentDir);
        if !is_id(conversation) || !plain {
            return false;
        }
        let folder = self.pictures().join(conversation);
        let there = folder.canonicalize().ok();
        match (path.canonicalize(), &there) {
            (Ok(path), Some(there)) => path.starts_with(there),
            // One that isn't there can't be read either.
            _ => path.starts_with(&folder) || there.is_some_and(|there| path.starts_with(there)),
        }
    }

    /// Deletes the pictures (screenshots, so what was on the user's screen) of a conversation that
    /// is over, or of all.
    pub fn forget_pictures(&self, conversation: Option<&str>) {
        let folder = match conversation {
            Some(id) if is_id(id) => self.pictures().join(id),
            Some(_) => return,
            None => self.pictures(),
        };
        match fs::remove_dir_all(&folder) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                eprintln!("skyarch: {} stays: {e}", folder.display());
            }
            _ => {}
        }
    }

    /// Makes its folders, for the user only, and writes its settings, which it may have changed.
    fn prepare(&self) -> Result<()> {
        for dir in [
            self.root.clone(),
            self.home(),
            self.temporary(),
            self.state(),
            self.config().join("agents"),
            self.projects(),
            self.work(),
        ] {
            own::folder(&dir)?;
        }
        let settings = settings(&self.pictures(), &self.work());
        Ok(own::write(&self.settings(), &settings)?)
    }

    /// Writes its configuration afresh for a conversation: the agent, with `instructions`, and one
    /// MCP server, `skyarch` with its `tools`. Whatever else lies there (other servers, hooks,
    /// rules, which it would load) is deleted; so is what is in its working folder.
    pub fn configure(
        &self,
        instructions: &str,
        skyarch: &Path,
        runtime: &Path,
        tools: &[String],
        tool_timeout: u64,
    ) -> Result<()> {
        // Conversations start side by side.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        self.prepare()?;
        let agents = self.config().join("agents");
        let agent = format!("{AGENT}.md");
        for (dir, ours) in [
            (
                self.config(),
                &["agents", "projects", "mcp_config.json"][..],
            ),
            (agents.clone(), &[agent.as_str()][..]),
            (self.work(), &[]),
            // Its state and configuration are there, and what it reads for every project.
            (
                self.home().join(".gemini"),
                &["antigravity-cli", "config"][..],
            ),
        ] {
            own::sweep(&dir, |name| ours.iter().any(|our| name == *our))?;
        }
        own::write(&agents.join(agent), &agent_file(instructions))?;
        let servers = servers(skyarch, runtime, tools, tool_timeout);
        let config = self.config().join("mcp_config.json");
        Ok(own::write(&config, &servers)?)
    }

    /// `agy` with nothing of the user's environment, and confined: it reads the system's libraries
    /// and its own folder, changes its state, connects to port 443 and looks names up. Reached
    /// besides is only what `purpose` takes. An error where it can't be confined.
    pub fn command(&self, purpose: Purpose<'_>) -> Result<Command> {
        let program = self.to_start()?;
        self.prepare()?;
        let mut command = Command::new(&program);
        self.confinement(&program, purpose)
            .and_then(|confinement| confinement.on(&mut command))
            .map_err(unconfined)?;
        let user = std::env::var_os("USER").unwrap_or_else(|| "user".into());
        let terminal = matches!(purpose, Purpose::SignIn)
            .then(|| std::env::var_os("TERM"))
            .flatten();
        command
            .current_dir(self.work())
            .env_clear()
            .env("HOME", self.home())
            .env("TMPDIR", self.temporary())
            .env("PATH", "/usr/bin")
            .env("LANG", "C.UTF-8")
            .env("USER", user)
            .env("SHELL", "/bin/bash")
            .env("TERM", terminal.unwrap_or_else(|| "dumb".into()))
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            // Without an address it looks for the bus itself, and with the bus it finds the user's
            // keyring. This one leads nowhere, so it keeps its sign-in in its own home.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        Ok(command)
    }

    fn confinement(
        &self,
        program: &Path,
        purpose: Purpose<'_>,
    ) -> skyarch_confine::Result<Confinement> {
        let mut confinement = self
            .least()?
            .read_own_process()
            .run_program(program)?
            .read(self.config())?
            .read(self.work())?
            .write(self.state())?
            .write(self.projects())?
            .write(self.temporary())?
            .connect_tcp(&[match purpose {
                Purpose::ConverseAt { port, .. } => port,
                _ => HTTPS,
            }])?;
        for path in RUNTIME_READS {
            confinement = confinement.read_if_there(path)?;
        }
        match purpose {
            Purpose::Ask => Ok(confinement),
            Purpose::Converse { skyarch, socket }
            | Purpose::ConverseAt {
                skyarch, socket, ..
            } => confinement.run_program(skyarch)?.socket(socket),
            Purpose::SignIn => confinement.write("/dev/tty"),
        }
    }

    #[cfg(not(feature = "stand-in"))]
    fn least(&self) -> skyarch_confine::Result<Confinement> {
        Confinement::new()
    }

    #[cfg(feature = "stand-in")]
    fn least(&self) -> skyarch_confine::Result<Confinement> {
        let Some(programs) = &self.stand_in else {
            return Confinement::new();
        };
        programs
            .iter()
            .try_fold(Confinement::as_far_as_possible()?, |confinement, path| {
                confinement.run_program(path)
            })
    }

    /// Its own sign-in: it prints an address, and takes the code Google's page gives. For the
    /// user, in a terminal; what they type goes to it alone.
    pub fn sign_in(&self) -> Result<Command> {
        let mut command = self.command(Purpose::SignIn)?;
        command.args(["login", "--no-browser"]);
        Ok(command)
    }
}

/// Whether `id` can only be a conversation's: no path.
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Its settings: of its own tools only reading the pictures it saved, never asking for more.
fn settings(pictures: &Path, work: &Path) -> String {
    json!({
        "agentMode": "",
        "toolPermission": "request-review",
        "allowNonWorkspaceAccess": false,
        "enableTerminalSandbox": true,
        "disableSlashCommands": true,
        "trustedWorkspaces": [work],
        "permissions": {
            "allow": ["mcp(skyarch/*)", format!("read_file({})", pictures.display())],
            "deny": [
                "command(*)", "unsandboxed(*)", "write_file(*)", "read_url(*)", "execute_url(*)",
            ],
        },
    })
    .to_string()
}

/// The agent: no tools of its own but `read_file`, for the pictures, and nothing of the user's
/// customizations.
fn agent_file(instructions: &str) -> String {
    format!(
        "---\n\
         name: {AGENT}\n\
         description: Carries out requests on this computer's desktop with skyarch's tools.\n\
         tools: [read_file]\n\
         excludeDefaultComponents: true\n\
         inheritCustomizations: false\n\
         inheritMcp: true\n\
         mainAgent: true\n\
         subagent: false\n\
         commandExecutionPolicy: \"off\"\n\
         ---\n\n\
         # System Prompt\n\
         {instructions}\n"
    )
}

/// Its MCP servers: skyarch's alone. A tool is offered at once, not looked up first, when it is
/// `eager`.
fn servers(skyarch: &Path, runtime: &Path, tools: &[String], timeout: u64) -> String {
    let tools: serde_json::Map<String, Value> = tools
        .iter()
        .map(|name| (name.clone(), json!({ "eager": true })))
        .collect();
    json!({ "mcpServers": { "skyarch": {
        "command": skyarch,
        "args": ["mcp"],
        "env": { "XDG_RUNTIME_DIR": runtime },
        "tools": tools,
        "timeoutSeconds": timeout,
    } } })
    .to_string()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// Places in a temporary folder with `script` as the program.
    fn stand_in(script: &str) -> (tempfile::TempDir, Places) {
        let dir = tempfile::tempdir().unwrap();
        let places = Places::of_stand_in(
            dir.path().join("antigravity"),
            &["/usr/bin/sh", "/usr/bin/env", "/usr/bin/cat"],
        );
        let program = places.program();
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        (dir, places)
    }

    fn configure(places: &Places) {
        let tools = ["observe".to_owned(), "activate".to_owned()];
        places
            .configure(
                "Do it.",
                Path::new("/opt/skyarch"),
                Path::new("/run/user/7"),
                &tools,
                600,
            )
            .unwrap();
    }

    #[test]
    fn it_isnt_started_where_it_cant_be_confined() {
        // The real places, as skyarchd has them: all of the confinement, or nothing.
        let dir = tempfile::tempdir().unwrap();
        let places = Places::under(dir.path().join("antigravity"));
        assert!(places.command(Purpose::Ask).is_err(), "not installed");
        let program = places.program();
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, "").unwrap();
        let started = places.command(Purpose::Ask);
        if can_be_confined().is_ok() {
            assert!(started.is_ok());
        } else {
            let e = started.unwrap_err().to_string();
            assert!(e.contains("only runs confined"), "{e}");
        }
    }

    #[test]
    fn it_gets_an_environment_of_its_own() {
        let (dir, places) = stand_in("#!/usr/bin/sh\nexec /usr/bin/env\n");
        let output = places.command(Purpose::Ask).unwrap().output().unwrap();
        let told = String::from_utf8(output.stdout).unwrap();
        let home = dir.path().join("antigravity/home");
        for line in [
            &format!("HOME={}", home.display()),
            "DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent",
            "AGY_CLI_DISABLE_AUTO_UPDATE=true",
            "TERM=dumb",
        ] {
            assert!(told.lines().any(|l| l == line), "{line} in {told}");
        }
        // Nothing of ours: no runtime folder, no keys.
        for name in ["XDG_RUNTIME_DIR", "CARGO", "WAYLAND_DISPLAY"] {
            assert!(!told.lines().any(|l| l.starts_with(name)), "{told}");
        }
        let mode = home.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn it_reaches_its_own_folder_and_nothing_else() {
        // The program it may not run is none of coreutils: those can all be one file (Ubuntu's),
        // and then it may run each of them, as it may run cat.
        let (dir, places) = stand_in(
            "#!/usr/bin/sh\n\
             echo x > \"$HOME/.gemini/antigravity-cli/state\" && echo state\n\
             echo x > \"$TMPDIR/x\" && echo temporary\n\
             cat ../home/.gemini/config/mcp_config.json > /dev/null && echo configuration\n\
             echo x > \"$HOME/.gemini/config/hooks.json\" && echo hooks\n\
             echo x > \"$HOME/x\" && echo home\n\
             echo x > x && echo work\n\
             echo x > ../program/x && echo program\n\
             cat ../../user && echo user\n\
             cat /etc/passwd && echo system\n\
             /usr/bin/sed --version > /dev/null && echo ran\n\
             exit 0\n",
        );
        fs::write(dir.path().join("user"), "the user's").unwrap();
        configure(&places);
        let output = places.command(Purpose::Ask).unwrap().output().unwrap();
        let told = String::from_utf8(output.stdout).unwrap();
        assert_eq!(told, "state\ntemporary\nconfiguration\n");
    }

    #[test]
    fn its_configuration_is_skyarchs_alone_each_time() {
        let (_dir, places) = stand_in("");
        configure(&places);
        let (config, work) = (places.config(), places.work());
        fs::write(config.join("hooks.json"), "{}").unwrap();
        fs::create_dir(config.join("rules")).unwrap();
        fs::write(config.join("agents/other.md"), "").unwrap();
        fs::write(
            config.join("mcp_config.json"),
            "{\"mcpServers\":{\"x\":{}}}",
        )
        .unwrap();
        fs::write(places.home().join(".gemini/GEMINI.md"), "").unwrap();
        fs::write(work.join("AGENTS.md"), "").unwrap();
        fs::write(places.settings(), "{}").unwrap();
        fs::write(places.state().join("sign-in"), "kept").unwrap();
        configure(&places);
        let names = |dir: &Path| {
            let mut names: Vec<String> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(&config), ["agents", "mcp_config.json", "projects"]);
        assert_eq!(names(&config.join("agents")), ["skyarch.md"]);
        assert_eq!(
            names(&places.home().join(".gemini")),
            ["antigravity-cli", "config"]
        );
        assert!(names(&work).is_empty());
        assert_eq!(names(&places.state()), ["settings.json", "sign-in"]);
        let read =
            |path: PathBuf| -> Value { serde_json::from_slice(&fs::read(path).unwrap()).unwrap() };
        let servers = &read(config.join("mcp_config.json"))["mcpServers"];
        assert_eq!(servers.as_object().unwrap().len(), 1);
        assert_eq!(servers["skyarch"]["args"], json!(["mcp"]));
        assert_eq!(servers["skyarch"]["tools"]["observe"]["eager"], true);
        let settings = read(places.settings());
        let allowed = settings["permissions"]["allow"].as_array().unwrap();
        assert_eq!(allowed.len(), 2);
        assert!(
            allowed[1]
                .as_str()
                .unwrap()
                .ends_with("antigravity-cli/brain)")
        );
        assert_eq!(settings["toolPermission"], "request-review");
    }

    #[test]
    fn a_picture_is_known_by_where_it_really_is() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap().join("disk");
        fs::create_dir(&real).unwrap();
        let data = dir.path().join("data");
        std::os::unix::fs::symlink(&real, &data).unwrap();
        let places = Places::of_stand_in(data.join("antigravity"), &[]);
        let there = Places::of_stand_in(real.join("antigravity"), &[]);
        let secret = real.join("secret");
        fs::write(&secret, "").unwrap();
        let is = |places: &Places, name: &str| {
            let path = places.pictures().join(name);
            [&places, &&there].map(|places| places.is_picture_of("one-1", &path))
        };
        // Nothing is there yet: only by its name.
        assert_eq!(is(&places, "one-1/a"), [true, false]);
        fs::create_dir_all(places.pictures().join("one-1")).unwrap();
        fs::create_dir_all(places.pictures().join("two-2")).unwrap();
        for (name, target) in [("link", &secret), ("linked", &real)] {
            let link = places.pictures().join("one-1").join(name);
            std::os::unix::fs::symlink(target, link).unwrap();
        }
        for (name, picture) in [("one-1/a", true), ("two-2/a", false)] {
            fs::write(places.pictures().join(name), "").unwrap();
            // Named with the link or without it.
            assert_eq!(is(&places, name), [picture; 2], "{name}");
            assert_eq!(is(&there, name), [picture; 2], "{name}");
        }
        // Links that lead out of it, however they are named.
        for name in ["one-1/link", "one-1/linked/secret"] {
            assert_eq!(is(&places, name), [false; 2], "{name}");
            assert_eq!(is(&there, name), [false; 2], "{name}");
        }
        assert!(!places.is_picture_of("one-1", Path::new("a")));
        assert!(!places.is_picture_of("one-1", &secret));
    }

    #[test]
    fn pictures_go_with_their_conversation() {
        let (_dir, places) = stand_in("");
        places.prepare().unwrap();
        for id in ["one-1", "two-2"] {
            fs::create_dir_all(places.pictures().join(id)).unwrap();
        }
        places.forget_pictures(Some("one-1"));
        places.forget_pictures(Some(".."));
        assert!(places.settings().exists());
        assert!(!places.pictures().join("one-1").exists());
        assert!(places.pictures().join("two-2").exists());
        places.forget_pictures(None);
        assert!(!places.pictures().exists());
    }
}
