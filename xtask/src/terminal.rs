//! What kitty starts, by `config/kitty/shell.py`, and that zsh can read skyarch's settings where it is installed.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use super::workspace_root;

/// What it says for a home folder and programs of its own.
fn told(root: &Path, login: &str) -> String {
    let home = root.join("home");
    let out = Command::new("/usr/bin/python3")
        .arg("-B")
        .arg(workspace_root().join("config/kitty/shell.py"))
        .env_clear()
        .env("HOME", &home)
        .env("PATH", root.join("bin"))
        .env("SHELL", login)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let said = String::from_utf8(out.stdout).unwrap();
    said.trim().replace(home.to_str().unwrap(), "~")
}

fn program(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn kitty_starts_zsh_where_bash_was_and_nothing_was_chosen() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let start = root.join("home/.local/share/skyarch/zsh/zsh");
    program(&start);
    program(&root.join("bin/fish"));
    // skyarch's shell keeps its own settings under that name, which are nobody's choice.
    let panel = root.join("home/.config/skyarch/shell");
    fs::create_dir_all(panel.parent().unwrap()).unwrap();
    fs::write(panel, "[Conversation]\nPlace=506;322\n").unwrap();
    // Without zsh it is the login shell.
    assert_eq!(told(root, "/bin/bash"), "");
    program(&root.join("bin/zsh"));
    let ours = "shell ~/.local/share/skyarch/zsh/zsh";
    for login in ["/bin/bash", "/bin/sh", "/usr/bin/zsh"] {
        assert_eq!(told(root, login).replace('\'', ""), ours, "{login}");
    }
    assert_eq!(told(root, "/usr/bin/fish"), "");
    // Their choice, also of one that isn't there.
    let choice = root.join("home/.config/skyarch/terminal-shell");
    fs::create_dir_all(choice.parent().unwrap()).unwrap();
    for (chosen, login, says) in [
        ("fish\n", "/bin/bash", root.join("bin/fish")),
        ("zsh", "/usr/bin/fish", start),
    ] {
        fs::write(&choice, chosen).unwrap();
        let says = says
            .to_str()
            .unwrap()
            .replace(root.join("home").to_str().unwrap(), "~");
        assert_eq!(told(root, login).replace('\'', ""), format!("shell {says}"));
    }
    fs::write(&choice, "nosuch").unwrap();
    assert_eq!(told(root, "/bin/bash"), "");
}

/// Only where zsh is installed, which a build doesn't need.
#[test]
fn zsh_understands_its_settings() {
    let folder = workspace_root().join("config/zsh");
    for file in [
        ".zshenv",
        ".zshrc",
        "skyarch.zsh",
        "agent.zsh",
        "from-bash.zsh",
    ] {
        assert!(folder.join(file).is_file(), "{file}");
        if let Ok(read) = Command::new("zsh")
            .arg("-n")
            .arg(folder.join(file))
            .output()
        {
            assert!(read.status.success(), "{file}: {read:?}");
        }
    }
    let mode = fs::metadata(folder.join("zsh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "kitty runs it");
}

/// Neither what bash exports nor the completions are kept in a file that a new terminal would run: the agent could write it.
#[test]
fn a_new_terminal_runs_no_file_that_skyarch_made() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let session = root.path().join("run");
    for folder in [
        home.join(".cache/skyarch"),
        session.join("skyarch-zsh"),
        home.join("some-folder"),
    ] {
        fs::create_dir_all(folder).unwrap();
    }
    let bashrc = "export GREETING=\"it's \\$(me)\" PATH=~/bin:$PATH\n";
    fs::write(home.join(".bashrc"), bashrc).unwrap();
    let zsh = |script: &str| {
        let ran = Command::new("zsh")
            .args(["-f", "-c", script])
            .env_clear()
            .env("PATH", "/usr/bin")
            .env("HOME", &home)
            .env("TERM", "xterm")
            .env("LANG", "C.UTF-8")
            .env("XDG_RUNTIME_DIR", &session)
            .env("OURS", workspace_root().join("config/zsh"))
            .current_dir(&home)
            .output();
        ran.ok()
            .map(|ran| String::from_utf8_lossy(&ran.stdout).trim().to_owned())
    };
    let Some(version) = zsh("print $ZSH_VERSION") else {
        return;
    };
    // Newer than all that they are made of.
    let planted = [
        session.join("skyarch-zsh/exports.zsh"),
        home.join(format!(".cache/skyarch/zcompdump-{version}")),
    ];
    for file in &planted {
        fs::write(file, "print ran >> ~/marker\n").unwrap();
    }
    // A terminal of its own, in which Tab is pressed.
    let said = zsh(r#"
        zmodload zsh/zpty
        zpty -b terminal "ZDOTDIR=${(q)OURS} zsh -i"
        until_there() {
          local all part; integer tries=200
          while (( tries-- )); do
            zpty -r -t terminal part && all+=$part || sleep 0.05
            [[ $all == *$1* ]] && return
          done
          print "no $1 in ${(V)all}"
        }
        until_there '❯'
        zpty -w -n terminal 'compdef _directories greet; print -r -- some-f'$'\t'
        zpty -w terminal '$GREETING $path[1] $_comps[greet] > ~/said; print over'
        until_there $'\nover'
        zpty -w terminal 'exit'
        cat ~/said"#);
    let bin = home.join("bin");
    let expected = format!("some-folder/it's $(me) {} _directories", bin.display());
    assert_eq!(said, Some(expected));
    assert!(!home.join("marker").exists(), "a planted file was run");
}
