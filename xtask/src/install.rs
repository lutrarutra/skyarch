//! Where `deploy` puts what the packages bring, for the user alone: beside the packages, or without
//! them. systemd, GTK and the others look there first. [`UNDO`] takes it away again.

use crate::Result;

/// Hyprland's configuration as skyarch-config installs it.
const SYSTEM_HYPRLAND: &str = "/etc/xdg/hypr/hyprland.lua";

/// Shell commands that install what is in the folder `$programs` and the source's other files, from the
/// source's folder, and start them. `before_restart` is run before the daemon starts.
pub fn script(before_restart: &str) -> Result<String> {
    let awake = never_idle();
    let setup = setup_done(setup_version()?, disclaimer_version()?);
    let units = built_units(&["skyarchd", "skyarch-shell"]);
    Ok(format!(
        "\
# The Hyprland module goes where the package puts it, but under XDG_DATA_HOME, replaced in one
# rename: Hyprland watches it and reloads on change, and must never see it missing.
mkdir -p ~/.local/share/skyarch/hypr
cp config/hypr/skyarch.lua ~/.local/share/skyarch/hypr/.skyarch.lua.new
mv -f ~/.local/share/skyarch/hypr/.skyarch.lua.new ~/.local/share/skyarch/hypr/skyarch.lua
# And the configuration that loads it, for development.lua below. Hyprland watches this one as well.
cp config/hypr/hyprland.lua ~/.local/share/skyarch/hypr/.hyprland.lua.new
mv -f ~/.local/share/skyarch/hypr/.hyprland.lua.new ~/.local/share/skyarch/hypr/hyprland.lua
# The look of libadwaita's apps; the shell links to it.
mkdir -p ~/.local/share/skyarch/gtk-4.0
cp config/gtk-4.0/skyarch.css ~/.local/share/skyarch/gtk-4.0/
# And that of GTK 3's programs. The shell uses it where the package adw-gtk-theme is installed.
mkdir -p ~/.local/share/themes
cp -r config/themes/. ~/.local/share/themes/
# The sets of app icons that come with skyarch. The person's own are in another folder, skyarch/icons.
mkdir -p ~/.local/share/skyarch/icon-sets
for set in config/icon-sets/*/; do
  rm -rf ~/.local/share/skyarch/icon-sets/\"$(basename \"$set\")\"
  cp -r \"$set\" ~/.local/share/skyarch/icon-sets/
done
# The default applications, also under XDG_DATA_HOME (the package puts them in /usr/share).
mkdir -p ~/.local/share/applications
cp config/applications/hyprland-mimeapps.list ~/.local/share/applications/
# The shell's settings schema (the package puts it in /usr/share, where pacman compiles it);
# GSettings reads compiled schemas under XDG_DATA_HOME too.
mkdir -p ~/.local/share/glib-2.0/schemas
cp config/glib-2.0/ai.skyarch.*.gschema.xml ~/.local/share/glib-2.0/schemas/
glib-compile-schemas ~/.local/share/glib-2.0/schemas
# The shell's desktop entry and its app icon (the package puts them in /usr/share), for the bar
# and the dock.
mkdir -p ~/.local/share/icons/hicolor/scalable/apps
cp branding/skyarch.svg ~/.local/share/icons/hicolor/scalable/apps/ai.skyarch.Shell.svg
# The settings have an entry for the window and one for each page. All run the development build.
rm -f ~/.local/share/applications/ai.skyarch.*.desktop
cp config/applications/ai.skyarch.*.desktop ~/.local/share/applications/
sed -i -e \"s|^Exec=skyarch-|Exec=$programs/skyarch-|\" \\
  -e \"s|^Exec=skyarch |Exec=$programs/skyarch |\" \\
  -e \"s|^TryExec=skyarch-|TryExec=$programs/skyarch-|\" \\
  ~/.local/share/applications/ai.skyarch.*.desktop
cp branding/skyarch-settings.svg ~/.local/share/icons/hicolor/scalable/apps/ai.skyarch.Settings.svg
# The default terminal (the package puts it in /usr/share/xdg-terminal-exec, which the
# specification reads but XDG_DATA_HOME isn't searched), unless the user has their own list.
mkdir -p ~/.config
if [ ! -e ~/.config/hyprland-xdg-terminals.list ] || grep -q \"^# skyarch's default terminal\" ~/.config/hyprland-xdg-terminals.list; then
  cp config/xdg-terminal-exec/hyprland-xdg-terminals.list ~/.config/
fi
# zsh's settings, which kitty's shell.py finds there (the package puts them in /usr/share/skyarch/zsh).
mkdir -p ~/.local/share/skyarch/zsh
cp config/zsh/zsh config/zsh/.zshenv config/zsh/.zshrc config/zsh/*.zsh ~/.local/share/skyarch/zsh/
# kitty's settings (the package puts them in /etc/xdg/kitty), unless the user has their own, and but for files
# of ours that they changed. What was put there last is kept beside, to tell. Before that was kept, a file that is
# in the source's history is ours.
kept=~/.local/share/skyarch/kitty
mkdir -p ~/.config/kitty $kept
if [ ! -e ~/.config/kitty/kitty.conf ] || head -1 ~/.config/kitty/kitty.conf | grep -q \"^# skyarch's kitty\"; then
  for file in config/kitty/*; do
    name=${{file##*/}}
    there=~/.config/kitty/$name
    if [ -e \"$there\" ] && ! cmp -s \"$there\" \"$file\" &&
      if [ -e \"$kept/$name\" ]; then ! cmp -s \"$there\" \"$kept/$name\"
      elif git rev-parse HEAD >/dev/null 2>&1; then ! git cat-file -e \"$(git hash-object \"$there\")\" 2>/dev/null
      else false; fi; then
      echo \"~/.config/kitty/$name has changes of yours and stays as it is. skyarch's is $file\"
      continue
    fi
    cp \"$file\" ~/.config/kitty/
    cp \"$file\" $kept/
  done
fi
# The portal backends for screenshots and the accent and their route (the package puts them in /usr/share and /etc/xdg),
# unless the user has their own: ours would come before their portals.conf in the same folder. The portal
# reads them when it starts.
backends=~/.local/share/xdg-desktop-portal/portals
routes=~/.config/xdg-desktop-portal
mkdir -p $backends $routes
portals=
for backend in skyarch skyarch-shell; do
  if ! cmp -s config/xdg-desktop-portal/$backend.portal $backends/$backend.portal; then
    cp config/xdg-desktop-portal/$backend.portal $backends/
    portals=changed
  fi
done
if [ ! -e $routes/hyprland-portals.conf ] || head -1 $routes/hyprland-portals.conf | grep -q \"^# skyarch's portals\"; then
  if [ -e $routes/portals.conf ]; then
    if [ -e $routes/hyprland-portals.conf ]; then
      rm $routes/hyprland-portals.conf
      portals=changed
    fi
  elif ! cmp -s config/xdg-desktop-portal/hyprland-portals.conf $routes/hyprland-portals.conf; then
    cp config/xdg-desktop-portal/hyprland-portals.conf $routes/
    portals=changed
  fi
fi
if [ -n \"$portals\" ]; then
  XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user try-restart xdg-desktop-portal.service 2>/dev/null || true
fi
{before_restart}
export XDG_RUNTIME_DIR=/run/user/$(id -u)
# A virtual machine for development is set up already: the window of the first login doesn't open over its
# next session.
if systemd-detect-virt --quiet --vm; then
{setup}
fi
# The daemon's and the shell's units, running the development build.
{units}
# The local model server's unit (skyarchd starts it when the active model is local), and the
# folder its models go in.
cp config/systemd/skyarch-llama.service ~/.config/systemd/user/
# What an idle computer does, and the lock screen (hyprlock, from the repositories).
sed \"s|^ExecStart=/usr/bin/skyarch-idle|ExecStart=$programs/skyarch-idle|\" \\
  config/systemd/skyarch-idle.service > ~/.config/systemd/user/skyarch-idle.service
# Its condition too: it locks all the same where that can't be run, but then also when it shouldn't.
sed \"/^ExecCondition=/s|/usr/bin/skyarch-idle|$programs/skyarch-idle|\" \\
  config/systemd/skyarch-lock.service > ~/.config/systemd/user/skyarch-lock.service
mkdir -p ~/.config/hypr
if [ ! -e ~/.config/hypr/hyprlock.conf ] || head -1 ~/.config/hypr/hyprlock.conf | grep -q \"^# skyarch's lock screen\"; then
  cp config/hypr/hyprlock.conf ~/.config/hypr/
fi
# Nobody touches a virtual machine while a test or a benchmark works on it. A real computer locks and
# suspends as its user chose.
if systemd-detect-virt --quiet --vm; then
{awake}
fi
# With the packages' Hyprland configuration, Hyprland has to be told of the development build: it lets
# programs capture the screen by their path, and its keys run the shell. A configuration of the user's own
# stays as it is.
if [ -e {SYSTEM_HYPRLAND} ] && {{ [ ! -e ~/.config/hypr/hyprland.lua ] ||
  head -1 ~/.config/hypr/hyprland.lua | grep -q \"^-- skyarch's development build\"; }}; then
  if ! cmp -s config/hypr/development.lua ~/.config/hypr/hyprland.lua; then
    cp config/hypr/development.lua ~/.config/hypr/hyprland.lua
    echo 'Log out and in once: only then may the development build see the screen.'
  fi
fi
mkdir -p ~/.local/share/skyarch/models
systemctl --user daemon-reload 2>/dev/null || true
# A running daemon picks up the new build and its unit.
systemctl --user try-restart skyarchd.service 2>/dev/null || true
echo \"skyarchd: $(systemctl --user is-active skyarchd.service 2>/dev/null || true)\"
systemctl --user enable skyarch-shell.service 2>/dev/null || true
# Without its lock screen it would only turn the screens off.
if command -v hyprlock >/dev/null; then
  systemctl --user enable skyarch-idle.service 2>/dev/null || true
else
  echo 'skyarch-idle: hyprlock is missing (pacman -S hyprlock), so it is not enabled'
fi
if systemctl --user is-active --quiet graphical-session.target 2>/dev/null; then
  systemctl --user restart skyarch-shell.service || true
  systemctl --user is-enabled --quiet skyarch-idle.service && systemctl --user restart skyarch-idle.service || true
fi
echo \"skyarch-shell: $(systemctl --user is-active skyarch-shell.service 2>/dev/null || true)\""
    ))
}

/// Shell commands that remove what [`script`] installed, where the packages are there to go back to.
/// What is the user's own stays, and so do their choices and models. Every file is named in full.
pub const UNDO: &str = r#"
if [ ! -x /usr/bin/skyarchd ]; then
  echo "skyarch's packages aren't installed here: there is nothing to go back to" >&2
  exit 1
fi
export XDG_RUNTIME_DIR=/run/user/$(id -u)
systemctl --user disable skyarch-shell.service skyarch-idle.service 2>/dev/null || true
rm -f ~/.config/systemd/user/skyarchd.service ~/.config/systemd/user/skyarch-shell.service \
  ~/.config/systemd/user/skyarch-llama.service ~/.config/systemd/user/skyarch-idle.service \
  ~/.config/systemd/user/skyarch-lock.service
# The shell's link to it: the package's shell makes its own.
if [ "$(readlink ~/.config/gtk-4.0/gtk.css)" = "$HOME/.local/share/skyarch/gtk-4.0/skyarch.css" ]; then
  rm -f ~/.config/gtk-4.0/gtk.css
fi
for accent in "" -adwaita -teal -green -yellow -orange -red -pink -purple -slate; do
  rm -rf ~/.local/share/themes/skyarch$accent ~/.local/share/themes/skyarch$accent-dark
done
rm -rf ~/.local/share/skyarch/icon-sets/skyarch-glass
rm -f ~/.local/share/applications/ai.skyarch.*.desktop ~/.local/share/applications/hyprland-mimeapps.list
rm -f ~/.local/share/icons/hicolor/scalable/apps/ai.skyarch.*.svg
rm -f ~/.local/share/xdg-desktop-portal/portals/skyarch.portal \
  ~/.local/share/xdg-desktop-portal/portals/skyarch-shell.portal
rm -f ~/.local/share/glib-2.0/schemas/ai.skyarch.*.gschema.xml
if ls ~/.local/share/glib-2.0/schemas/*.xml >/dev/null 2>&1; then
  glib-compile-schemas ~/.local/share/glib-2.0/schemas
else
  rm -f ~/.local/share/glib-2.0/schemas/gschemas.compiled
fi
# Files that may also be the user's own: ours say so at the top.
ours() { [ -e "$1" ] && head -3 "$1" | grep -q "$2"; }
if ours ~/.config/hyprland-xdg-terminals.list "^# skyarch's default terminal"; then
  rm -f ~/.config/hyprland-xdg-terminals.list
fi
# But not with changes of the user's.
kept=~/.local/share/skyarch/kitty
if ours ~/.config/kitty/kitty.conf "^# skyarch's kitty"; then
  for name in kitty.conf dark-theme.auto.conf light-theme.auto.conf no-preference-theme.auto.conf shell.py; do
    if [ ! -e "$kept/$name" ] || cmp -s ~/.config/kitty/$name "$kept/$name"; then
      rm -f ~/.config/kitty/$name
    fi
  done
fi
rm -f $kept/kitty.conf $kept/dark-theme.auto.conf $kept/light-theme.auto.conf \
  $kept/no-preference-theme.auto.conf $kept/shell.py
rm -f ~/.local/share/skyarch/zsh/zsh ~/.local/share/skyarch/zsh/.zshenv ~/.local/share/skyarch/zsh/.zshrc \
  ~/.local/share/skyarch/zsh/skyarch.zsh ~/.local/share/skyarch/zsh/agent.zsh \
  ~/.local/share/skyarch/zsh/from-bash.zsh
if ours ~/.config/xdg-desktop-portal/hyprland-portals.conf "^# skyarch's portals"; then
  rm -f ~/.config/xdg-desktop-portal/hyprland-portals.conf
fi
if ours ~/.config/hypr/hyprlock.conf "^# skyarch's lock screen"; then
  rm -f ~/.config/hypr/hyprlock.conf
fi
if ours ~/.config/hypr/hyprland.lua "^-- skyarch's development build"; then
  rm -f ~/.config/hypr/hyprland.lua
fi
# After the file that loads them: Hyprland reads its configuration again at each change.
rm -f ~/.local/share/skyarch/hypr/hyprland.lua ~/.local/share/skyarch/hypr/skyarch.lua \
  ~/.local/share/skyarch/gtk-4.0/skyarch.css
systemctl --user daemon-reload 2>/dev/null || true
systemctl --user try-restart xdg-desktop-portal.service skyarchd.service skyarch-shell.service \
  skyarch-idle.service 2>/dev/null || true
echo "Back to the installed packages. Log out and in once: only then may they see the screen."
"#;

/// The version of the setup window that people have gone through, from the crate that counts it.
fn setup_version() -> Result<u32> {
    version_in(include_str!("../../crates/skyarch-setup/src/first.rs"))
}

/// The version of the disclaimer, which whoever deploys to a machine of theirs has read.
fn disclaimer_version() -> Result<u32> {
    version_in(include_str!("../../crates/skyarch-setup/src/disclaimer.rs"))
}

fn version_in(source: &str) -> Result<u32> {
    source
        .lines()
        .find_map(|line| line.strip_prefix("pub const VERSION: u32 = "))
        .and_then(|number| number.trim_end_matches(';').parse().ok())
        .ok_or_else(|| "a file of skyarch-setup's has no VERSION".into())
}

/// Shell commands that bring the whole units of `services` from the source, with every program of
/// skyarch's in them from the development build: what is tested is what is shipped, also where the
/// package that is installed is older. systemd takes them before the package's; a drop-in still
/// counts.
fn built_units(services: &[&str]) -> String {
    let services = services.join(" ");
    format!(
        "mkdir -p ~/.config/systemd/user
for service in {services}; do
  sed \"s|^\\(Exec[A-Za-z]*=[-+!:@]*\\)/usr/bin/skyarch|\\1$programs/skyarch|\" \\
    \"config/systemd/$service.service\" > ~/.config/systemd/user/\"$service.service\"
done"
    )
}

/// Shell commands that say, once for each version, that the setup was gone through, so that
/// resetting it to 0, to try the window, stays. The marker holds the version, and is written only
/// when the setting reads back: a deploy that was cut short, or had no session to ask, is made up
/// for by the next.
fn setup_done(version: u32, agreed: u32) -> String {
    format!(
        "setup_marker=~/.local/state/skyarch/setup-deployed
setup_deployed=$(cat \"$setup_marker\" 2>/dev/null || true)
if [ \"${{setup_deployed:-0}}\" -lt {version} ]; then
  export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
  if gsettings set ai.skyarch.Setup agreed {agreed} &&
    gsettings set ai.skyarch.Setup finished {version} &&
    [ \"$(gsettings get ai.skyarch.Setup finished)\" = \"uint32 {version}\" ]; then
    mkdir -p ~/.local/state/skyarch
    echo {version} > \"$setup_marker\"
  else
    echo 'The setup window could not be marked as done: the next deploy tries again.'
  fi
fi"
    )
}

/// The version of [`never_idle`]: a higher one does it once more.
const NEVER_IDLE: u32 = 1;

/// The times of a machine that never turns its screen off, locks or suspends by itself.
const NEVER: &str = r#"{"battery": {"screen": 0, "lock": 0, "suspend": 0}, "plugged": {"screen": 0, "lock": 0, "suspend": 0}}"#;

/// Shell commands that choose [`NEVER`].
pub fn choose_never() -> String {
    format!(
        "mkdir -p ~/.config/skyarch
echo '{NEVER}' > ~/.config/skyarch/.idle.json.new
mv ~/.config/skyarch/.idle.json.new ~/.config/skyarch/idle.json"
    )
}

/// Where [`keep_times`] puts what was chosen, beside it.
pub const KEPT_TIMES: &str = "~/.config/skyarch/idle.json.before-bench";

/// Shell commands that keep what was chosen before [`choose_never`] for a benchmark, or that nothing was: for
/// whoever keeps the VM as a run left it. What is there from a run before stays only while that
/// run's [`NEVER`] is chosen still.
pub fn keep_times() -> String {
    format!(
        "mkdir -p ~/.config/skyarch
if [ ! -e {KEPT_TIMES} ] || [ \"$(cat ~/.config/skyarch/idle.json 2>/dev/null)\" != '{NEVER}' ]; then
  if [ -e ~/.config/skyarch/idle.json ]; then
    cp ~/.config/skyarch/idle.json {KEPT_TIMES} || exit 1
  else
    echo '{{}}' > {KEPT_TIMES} || exit 1
  fi
fi"
    )
}

/// Shell commands that choose, once for each version, that the machine never turns its screen off,
/// locks or suspends by itself. What was chosen there before stays, and so does what is chosen
/// afterwards: a tester switches the times on, or deletes the file for the usual ones.
fn never_idle() -> String {
    let never = choose_never();
    format!(
        "idle_marker=~/.local/state/skyarch/idle-deployed
idle_deployed=$(cat \"$idle_marker\" 2>/dev/null || true)
if [ \"${{idle_deployed:-0}}\" -lt {NEVER_IDLE} ]; then
  mkdir -p ~/.local/state/skyarch
  if [ ! -e ~/.config/skyarch/idle.json ]; then
    {never}
  fi
  echo {NEVER_IDLE} > \"$idle_marker\"
fi"
    )
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use skyarch_system::idle::{After, AfterChoice, Choice};

    use super::*;
    use crate::workspace_root;

    #[test]
    fn the_setup_is_marked_as_done_once_a_version_and_only_when_that_worked() {
        let home = env::temp_dir().join(format!("skyarch-xtask-setup-{}", std::process::id()));
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        // Stands in for the settings: a file, and no session while that can't be written.
        let gsettings = bin.join("gsettings");
        fs::write(
            &gsettings,
            "#!/bin/sh\nf=$HOME/value\ncase $1 in\n  set) [ -e \"$HOME/session\" ] || exit 1; \
             echo \"uint32 $4\" > \"$f\";;\n  get) cat \"$f\";;\nesac\n",
        )
        .unwrap();
        fs::set_permissions(&gsettings, fs::Permissions::from_mode(0o755)).unwrap();
        let version = setup_version().unwrap();
        let deploy = |version| {
            let done = Command::new("sh")
                .arg("-c")
                .arg(format!("set -eu\n{}\n", setup_done(version, 1)))
                .env("HOME", &home)
                .env("XDG_RUNTIME_DIR", &home)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .stdout(Stdio::null())
                .status()
                .unwrap();
            assert!(done.success(), "a deploy goes on without it");
            fs::read_to_string(home.join("value")).unwrap_or_default()
        };
        assert_eq!(deploy(version), "", "no session yet");
        fs::write(home.join("session"), "").unwrap();
        assert_eq!(
            deploy(version),
            format!("uint32 {version}\n"),
            "tried again"
        );
        // Reset to try the window: the next deploy leaves it.
        fs::write(home.join("value"), "uint32 0\n").unwrap();
        assert_eq!(deploy(version), "uint32 0\n");
        // A new version of the setup is gone through too, and an empty marker is of none.
        let next = version + 1;
        assert_eq!(deploy(next), format!("uint32 {next}\n"));
        let marker = home.join(".local/state/skyarch/setup-deployed");
        assert_eq!(fs::read_to_string(&marker).unwrap(), format!("{next}\n"));
        fs::write(&marker, "").unwrap();
        fs::write(home.join("value"), "uint32 0\n").unwrap();
        assert_eq!(deploy(next), format!("uint32 {next}\n"));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_vm_is_never_idle_unless_that_is_chosen_there() {
        let home = env::temp_dir().join(format!("skyarch-xtask-idle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let file = home.join(".config/skyarch/idle.json");
        let marker = home.join(".local/state/skyarch/idle-deployed");
        let deploy = || {
            let done = Command::new("sh")
                .arg("-c")
                .arg(format!("set -eu\n{}\n", never_idle()))
                .env("HOME", &home)
                .status()
                .unwrap();
            assert!(done.success());
            assert_eq!(
                fs::read_to_string(&marker).unwrap(),
                format!("{NEVER_IDLE}\n")
            );
        };
        deploy();
        // As the service reads it: nothing is left to its defaults.
        let chosen: Choice = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let never = After::default();
        let usual = After {
            screen: 5,
            lock: 10,
            suspend: 15,
        };
        for times in [chosen.battery, chosen.plugged] {
            assert_ne!(times, AfterChoice::default());
            assert_eq!(times.over(usual), never);
        }
        // A benchmark's own desktop has it whatever was chosen, which stays beside it.
        let kept = home.join(KEPT_TIMES.trim_start_matches("~/"));
        let short = r#"{"plugged": {"screen": 1, "lock": 1}}"#;
        let bench = || {
            let chosen = Command::new("sh")
                .args([
                    "-c",
                    &format!("set -u\n{}\n{}", keep_times(), choose_never()),
                ])
                .env("HOME", &home)
                .status()
                .unwrap();
            assert!(chosen.success());
            let chosen: Choice = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(chosen.plugged.over(usual), never);
            fs::read_to_string(&kept).unwrap()
        };
        fs::write(&file, short).unwrap();
        assert_eq!(bench(), short);
        // Another run in a VM that was kept as the first left it.
        assert_eq!(bench(), short);
        // Something else was chosen since, or nothing.
        let other = r#"{"battery": {"screen": 3}}"#;
        fs::write(&file, other).unwrap();
        assert_eq!(bench(), other);
        fs::remove_file(&file).unwrap();
        let none: Choice = serde_json::from_str(&bench()).unwrap();
        assert_eq!(none.plugged.over(usual), usual);
        // Switched on for a test, or left to the defaults: the next deploy leaves it.
        fs::write(&file, "{}").unwrap();
        deploy();
        assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
        fs::remove_file(&file).unwrap();
        deploy();
        assert!(!file.exists());
        // Nor is what was there before the first one overwritten.
        fs::write(&file, "{}").unwrap();
        fs::write(&marker, "").unwrap();
        deploy();
        assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_deploy_brings_whole_units_that_run_the_development_build() {
        let home = env::temp_dir().join(format!("skyarch-xtask-units-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let services = ["skyarchd", "skyarch-shell"];
        let done = Command::new("sh")
            .arg("-c")
            .arg(format!("set -eu\n{}\n", built_units(&services)))
            .current_dir(workspace_root())
            .env("HOME", &home)
            .env("programs", "/build/release")
            .status()
            .unwrap();
        assert!(done.success());
        for service in services {
            let name = format!("{service}.service");
            let ours = workspace_root().join("config/systemd").join(&name);
            let ours = fs::read_to_string(ours).unwrap();
            let theirs = fs::read_to_string(home.join(".config/systemd/user").join(&name)).unwrap();
            // Nothing else differs, and nothing runs the installed package.
            assert_eq!(
                theirs,
                ours.replace("/usr/bin/skyarch", "/build/release/skyarch")
            );
            assert!(theirs.contains(&format!("\nExecStart=/build/release/{service}\n")));
        }
        let daemon = home.join(".config/systemd/user/skyarchd.service");
        assert!(
            fs::read_to_string(daemon)
                .unwrap()
                .contains("\nExecStopPost=-/build/release/skyarchd --put-back\n"),
            "a display layout being tried goes back"
        );
        fs::remove_dir_all(&home).unwrap();
    }

    /// Every file under `folder`, from there.
    fn files(folder: &Path) -> Vec<String> {
        let mut all = Vec::new();
        let mut folders = vec![folder.to_path_buf()];
        while let Some(next) = folders.pop() {
            for entry in fs::read_dir(next).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let path = path.strip_prefix(folder).unwrap();
                    all.push(path.to_str().unwrap().to_owned());
                }
            }
        }
        all.sort();
        all
    }

    #[test]
    fn the_development_build_comes_beside_the_packages_and_goes_again() {
        let root = tempfile::tempdir().unwrap();
        let (home, bin) = (root.path().join("home"), root.path().join("bin"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&bin).unwrap();
        // Stand-ins, so that nothing here reaches this computer's own session.
        for (name, does) in [
            ("systemctl", "exit 1"),
            ("systemd-detect-virt", "[ -e \"$HOME/../vm\" ]"),
            ("glib-compile-schemas", "touch \"$1/gschemas.compiled\""),
            ("gsettings", "exit 1"),
        ] {
            let file = bin.join(name);
            fs::write(&file, format!("#!/bin/sh\n{does}\n")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let system = root.path().join("system.lua");
        fs::write(&system, "").unwrap();
        let sh = |script: &str| {
            let script = script
                .replace(SYSTEM_HYPRLAND, system.to_str().unwrap())
                .replace("[ ! -x /usr/bin/skyarchd ]", "false");
            let out = Command::new("sh")
                .args(["-c", &format!("set -eu\n{script}")])
                .current_dir(workspace_root())
                .env("HOME", &home)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("programs", "/build/release")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        };
        let install = script("").unwrap();
        let hyprland = home.join(".config/hypr/hyprland.lua");
        let idle = home.join(".config/skyarch/idle.json");

        // A computer that nobody made for tests: it locks as before, and Hyprland is told of the build.
        assert!(sh(&install).contains("Log out and in once"));
        assert!(!idle.exists());
        let told = fs::read_to_string(&hyprland).unwrap();
        assert!(told.starts_with("-- skyarch's development build"));
        assert!(files(&home).len() > 20, "{:?}", files(&home));
        // Again, with nothing new for Hyprland.
        assert!(!sh(&install).contains("Log out and in once"));
        sh(UNDO);
        assert_eq!(files(&home), Vec::<String>::new());

        // What is the user's own stays, both ways.
        let own = [".config/hypr/hyprland.lua", ".config/kitty/kitty.conf"];
        for file in own {
            fs::write(home.join(file), "-- mine\n").unwrap();
        }
        sh(&install);
        sh(UNDO);
        assert_eq!(files(&home), own);

        // A file of ours that they changed stays too, and the others are renewed.
        for file in own {
            fs::remove_file(home.join(file)).unwrap();
        }
        sh(&install);
        let (dark, light) = (
            home.join(".config/kitty/dark-theme.auto.conf"),
            home.join(".config/kitty/light-theme.auto.conf"),
        );
        fs::write(&dark, "background #000000\n").unwrap();
        // As if an older one had been put there.
        for folder in [".config/kitty", ".local/share/skyarch/kitty"] {
            fs::write(home.join(folder).join("light-theme.auto.conf"), "old\n").unwrap();
        }
        assert!(sh(&install).contains("dark-theme.auto.conf has changes of yours"));
        assert_eq!(fs::read_to_string(&dark).unwrap(), "background #000000\n");
        assert!(
            fs::read_to_string(&light)
                .unwrap()
                .starts_with("# Paper light")
        );
        // Before that was kept beside: known by the source's history.
        fs::remove_dir_all(home.join(".local/share/skyarch/kitty")).unwrap();
        assert!(sh(&install).contains("dark-theme.auto.conf has changes of yours"));
        fs::write(
            home.join(".local/share/skyarch/kitty/dark-theme.auto.conf"),
            "",
        )
        .unwrap();
        sh(UNDO);
        assert_eq!(files(&home), [".config/kitty/dark-theme.auto.conf"]);
        fs::remove_file(&dark).unwrap();

        // A virtual machine is never idle.
        fs::write(root.path().join("vm"), "").unwrap();
        sh(&install);
        assert!(idle.exists());
    }
}
