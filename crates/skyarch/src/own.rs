//! `skyarch own`: a build of your own beside the official one (docs/own-builds.md). It is always the official
//! `skyarch` that does this, whichever runs otherwise.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use clap::Subcommand;
use skyarch_hypr::{Instance, lua_string};
use skyarch_own::features::{self, Stands};
use skyarch_own::source::{Source, Update};
use skyarch_own::{Build, Places, Runs, SERVICES, build, uptime};
use skyarch_tools::control::{Call, Client};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedObjectPath;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// How long an own build has to show that it works, after a login or a switch.
const TO_START: Duration = Duration::from_secs(40);
/// How long it has to go on working then.
const TO_STAY: Duration = Duration::from_secs(5);
const LOOK: Duration = Duration::from_millis(500);
/// The unit that watches the start ([`OwnCommand::Watch`]).
const WATCH: &str = "skyarch-own.service";
/// The shell's name on the session bus.
const SHELL: &str = "ai.skyarch.Shell";

#[derive(Debug, Subcommand)]
pub enum OwnCommand {
    /// Get the source of the installed version, to change it with a developer agent of your choice.
    Source,
    /// Build your changes. Nothing is switched.
    Build,
    /// Use your own build. The shell asks you to confirm, with a key press or a click.
    On {
        /// Which one; the latest if not given.
        build: Option<String>,
    },
    /// Use the official version again, at once.
    Off,
    /// Which features you had made, and which are on. With an option it switches them: it builds the version with those
    /// that are on, unless there is one, and uses it once you confirmed that in the shell.
    Features {
        /// Switch this one on. May be given several times, like the next.
        #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
        on: Vec<String>,
        /// Switch this one off. It is kept, and goes along through updates.
        #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
        off: Vec<String>,
        /// Use the version with those that are on now.
        #[arg(long)]
        apply: bool,
    },
    /// Put your changes on the installed version, after an update.
    Update,
    /// Leave out the change that doesn't fit, and go on with the others. It isn't lost.
    SetAside,
    /// Go back to the official version unless the own build starts properly (skyarch-own.service).
    #[command(hide = true)]
    Watch,
    /// A service ended, which systemd says more of in the environment (the services' ExecStopPost).
    #[command(hide = true)]
    Ended {
        /// The service's unit.
        unit: String,
    },
}

pub fn run(out: &mut impl Write, command: Option<OwnCommand>) -> Result {
    let places = Places::user().ok_or("no home folder")?;
    match command {
        None => status(out, &places)?,
        Some(OwnCommand::Source) => {
            let official = places.official()?;
            let source = Source::get(&places, &official)?;
            writeln!(out, "The source is in {}", source.folder().display())?;
            if source.base()? != official.commit {
                writeln!(
                    out,
                    "It is of another version than the installed one: skyarch own update"
                )?;
            }
            writeln!(
                out,
                "Start your developer agent there and say what you want to have different. What it has to know is in \
                 .agents/skills/customize-skyarch/SKILL.md."
            )?;
        }
        Some(OwnCommand::Build) => {
            let source = Source::open(&places)?;
            source.check(&places.official()?)?;
            let missing = build::missing();
            if !missing.is_empty() {
                let missing = missing.join(" ");
                return Err(format!(
                    "building needs more packages: sudo pacman -S --needed {missing}"
                )
                .into());
            }
            build::room(&places)?;
            let off = places.off()?;
            let build = build::build(&places, &source, &off)?;
            writeln!(out, "Built {}, with {}:", build.id, build.count())?;
            list(out, &build)?;
            left_out(out, &off)?;
            writeln!(out, "To use it: skyarch own on")?;
        }
        Some(OwnCommand::Features { on, off, apply }) => {
            let switches = on.into_iter().map(|name| (name, true));
            let switches: Vec<_> = switches
                .chain(off.into_iter().map(|name| (name, false)))
                .collect();
            if switches.is_empty() && !apply {
                return list_features(out, &places);
            }
            switch(out, &places, &switches)?;
        }
        Some(OwnCommand::On { build }) => on(out, &places, build)?,
        Some(OwnCommand::Off) => {
            if official(&places)? {
                writeln!(
                    out,
                    "The official version runs. Your own is kept: skyarch own on"
                )?;
            } else {
                writeln!(out, "The official version runs already")?;
            }
        }
        Some(OwnCommand::Update) => {
            let official = places.official()?;
            told(
                out,
                &official.version,
                Source::open(&places)?.update(&official)?,
            )?;
        }
        Some(OwnCommand::SetAside) => {
            let official = places.official()?;
            told(
                out,
                &official.version,
                Source::open(&places)?.set_aside(&official)?,
            )?;
        }
        Some(OwnCommand::Watch) => watch(&places)?,
        Some(OwnCommand::Ended { unit }) => ended(&places, &unit)?,
    }
    Ok(())
}

/// Has the official version run; whether another was chosen.
fn official(places: &Places) -> Result<bool> {
    let was = places.runs();
    let chosen = places.choose_official()?;
    if chosen && let Ok(hyprland) = Instance::find() {
        // The shell may still say that a login is needed. There is none at the login screen.
        let word = format!("hl.dsp.event({})", lua_string(skyarch_own::CHOSEN));
        let _ = hyprland.dispatch(&word);
    }
    if chosen && matches!(was, Runs::Own(_)) {
        restart(&SERVICES)?;
    }
    Ok(chosen)
}

fn left_out(out: &mut impl Write, off: &[String]) -> Result {
    if !off.is_empty() {
        writeln!(out, "Left out, as switched off: {}", features::quoted(off))?;
    }
    Ok(())
}

fn list_features(out: &mut impl Write, places: &Places) -> Result {
    let look = features::look(places, &[])?;
    if look.features.is_empty() {
        writeln!(out, "There are none yet")?;
    }
    for feature in &look.features {
        let stands = match feature {
            f if f.runs && f.on => "on, in use",
            f if f.runs => "off, but still in use",
            f if f.building => "being built",
            f if f.fixed && f.set_aside => "set aside, as it doesn't fit",
            f if f.on => "on, not in use",
            _ => "off",
        };
        writeln!(out, "{} ({stands}): {}", feature.name, feature.what)?;
    }
    if let Stands::Clash(clash) = &look.stands {
        writeln!(out, "{}", clash.words())?;
    }
    if let Some(why) = &look.failed {
        writeln!(out, "The last try to switch came to nothing. {why}")?;
    }
    Ok(())
}

/// Switches features, and uses the version with those that are on then. What the person had stays until all is ready:
/// which are off is kept only then. The errors are read in Settings too.
fn switch(out: &mut impl Write, places: &Places, switches: &[(String, bool)]) -> Result {
    let source = Source::open(places)?;
    let installed = places.official()?;
    if source.base()? != installed.commit {
        return Err(
            "skyarch was updated, and your features have to be brought to the new version first"
                .into(),
        );
    }
    let (off, commit) = features::choose(places, &source, switches)?;
    if commit == installed.commit {
        places.keep_off(off)?;
        official(places)?;
        writeln!(out, "All are off: the official version runs")?;
        return Ok(());
    }
    let id = build::id(&commit);
    if places.read(&id).is_err() {
        if !build::missing().is_empty() {
            return Err("What builds a version isn't installed. Say to skyarch “install the build tools for my own \
                        skyarch”, and then try again"
                .into());
        }
        build::room(places)?;
        if let Some(change) = source
            .changes_in(&commit)?
            .iter()
            .find(|change| change.why.is_empty())
        {
            return Err(format!(
                "“{}” doesn't say what it is for, which you are to read before you use it. Have your developer agent add \
                 that",
                change.feature()
            )
            .into());
        }
        if let Err(why) = build::build(places, &source, &off) {
            let why = match why == build::DOESNT_BUILD {
                true => not_built(switches),
                false => why,
            };
            places.note_not_built(&why);
            return Err(why.into());
        }
    } else {
        // Makes it the latest again.
        build::build(places, &source, &off)?;
    }
    places.keep_off(off)?;
    if places.runs().chosen().is_some_and(|chosen| chosen.id == id) {
        writeln!(out, "That version is chosen already")?;
        return Ok(());
    }
    on(out, places, Some(id))
}

/// Why it wasn't built, as far as `switches` tell.
fn not_built(switches: &[(String, bool)]) -> String {
    let those = |to: bool| -> Vec<String> {
        let those = switches.iter().filter(|(_, on)| *on == to);
        those.map(|(name, _)| name.clone()).collect()
    };
    match (those(false), those(true)) {
        (off, on) if on.is_empty() && !off.is_empty() => format!(
            "It can't be built without {}: probably another feature needs something of that",
            features::quoted(&off)
        ),
        (off, on) if off.is_empty() && !on.is_empty() => {
            format!("It can't be built with {}", features::quoted(&on))
        }
        _ => "Your features can't be built together as they are".to_owned(),
    }
}

fn status(out: &mut impl Write, places: &Places) -> Result {
    let runs = places.runs();
    match &runs {
        Runs::Official => writeln!(out, "The official version runs")?,
        Runs::Own(build) => writeln!(
            out,
            "Your own version runs, {} with {}",
            build.id,
            build.count()
        )?,
        Runs::AfterLogin(build) => writeln!(
            out,
            "The official version runs. Your own, {} with {}, starts when you log in again",
            build.id,
            build.count()
        )?,
        Runs::Outdated(build) => match places.ready() {
            Some(ready) => writeln!(
                out,
                "The official version runs, as your own ({}) was made for {}. For the installed one {} is ready, with \
                 {}: skyarch own on",
                build.id,
                build.version,
                ready.id,
                ready.count()
            )?,
            None => writeln!(
                out,
                "The official version runs, as your own ({}) was made for {}. To put your changes on the installed \
                 one: skyarch own update, then skyarch own build and skyarch own on",
                build.id, build.version
            )?,
        },
    }
    if let Some(went) = places.went_back() {
        writeln!(out, "Your own version {} was left: {}", went.id, went.why)?;
    }
    let listed = match runs {
        Runs::Outdated(_) => places.ready(),
        _ => None,
    };
    if let Some(build) = listed.as_ref().or(runs.chosen()) {
        list(out, build)?;
    }
    let Ok(source) = Source::open(places) else {
        return Ok(());
    };
    writeln!(out, "The source: {}", source.folder().display())?;
    let ready = places
        .official()
        .and_then(|official| source.check(&official))
        .and_then(|()| {
            source
                .without(&places.off()?)?
                .map_err(|clash| clash.words())
        });
    let official = places.official().map(|official| official.commit);
    match ready {
        Ok(commit) if Ok(&commit) == official.as_ref() => {}
        Ok(commit) if places.read(&build::id(&commit)).is_ok() => {}
        Ok(_) => writeln!(out, "What is in it isn't built yet: skyarch own build")?,
        Err(why) => writeln!(out, "It can't be built as it is: {why}")?,
    }
    left_out(out, &places.off().unwrap_or_default())?;
    for (branch, change) in source.waiting() {
        writeln!(
            out,
            "Set aside, on the branch {branch}: {}. {}",
            change.name,
            one_line(&change.why)
        )?;
    }
    for build in places.builds() {
        if runs.chosen().is_none_or(|chosen| chosen.id != build.id) {
            writeln!(
                out,
                "Also there: {}, for {}, with {}",
                build.id,
                build.version,
                build.count()
            )?;
        }
    }
    Ok(())
}

fn list(out: &mut impl Write, build: &Build) -> Result {
    for change in &build.changes {
        writeln!(out, "  {}: {}", change.name, one_line(&change.why))?;
        if let Some(feature) = &change.feature
            && *feature != change.name
        {
            writeln!(out, "    a part of “{feature}”")?;
        }
        for guard in &change.guards {
            writeln!(out, "    CAREFUL, this changes {guard}")?;
        }
    }
    Ok(())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn on(out: &mut impl Write, places: &Places, id: Option<String>) -> Result {
    let official = places.official()?;
    let id = match id {
        Some(id) => id,
        None => {
            places
                .builds()
                .into_iter()
                .next()
                .ok_or("there is no build yet: skyarch own build")?
                .id
        }
    };
    let build = places.read(&id)?;
    if build.base != official.commit {
        return Err(format!(
            "{id} was made for {}, and {} is installed: skyarch own update, then skyarch own build",
            build.version, official.version
        )
        .into());
    }
    eprintln!("Confirm in the shell…");
    super::daemon()?.call(Call::OwnBuild { build: id })?;
    if places.session_knows() {
        restart(&SERVICES)?;
        restart(&[WATCH])?;
        writeln!(
            out,
            "Your own version starts. If it doesn't work, the official one comes back by itself"
        )?;
    } else {
        writeln!(
            out,
            "Your own version starts when you log in again: only then may it see the screen"
        )?;
    }
    Ok(())
}

/// What came of putting the changes on `version`.
fn told(out: &mut impl Write, version: &str, update: Update) -> Result {
    for name in &update.fit {
        writeln!(out, "fits: {name}")?;
    }
    for name in &update.had {
        writeln!(out, "in the official version now: {name}")?;
    }
    if update.skills {
        writeln!(
            out,
            "The skills (.agents/skills) are other ones in {version}: read them again before you go on"
        )?;
    }
    let Some(stuck) = update.stuck else {
        writeln!(
            out,
            "Your changes are on {version}. To use them: skyarch own build, then skyarch own on"
        )?;
        return Ok(());
    };
    writeln!(
        out,
        "DOESN'T FIT: {}\n  what it is for: {}",
        stuck.name,
        one_line(&stuck.why)
    )?;
    for file in &stuck.files {
        writeln!(out, "  both changed: {file}")?;
    }
    out.flush()?;
    Err("solve it in these files, then git add them, git rebase --continue, and skyarch own update again. Or leave the \
         change out for now: skyarch own set-aside. The official version runs meanwhile"
        .into())
}

/// The user's systemd manager.
fn systemd(connection: &Connection) -> zbus::Result<Proxy<'_>> {
    Proxy::new(
        connection,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
}

/// Has systemd start `units` anew, without waiting for them.
fn restart(units: &[&str]) -> Result {
    let connection = Connection::session()?;
    let systemd = systemd(&connection)?;
    for unit in units {
        let _: OwnedObjectPath = systemd
            .call("RestartUnit", &(unit, "replace"))
            .map_err(|e| format!("systemd doesn't restart {unit}: {e}"))?;
    }
    Ok(())
}

/// Leaves `build`, says so, and has the official programs started.
fn go_back(places: &Places, build: &Build, why: &str) -> Result {
    places.go_back(build, why)?;
    eprintln!("skyarch: back to the official version: {why}");
    let done = restart(&SERVICES);
    // By Hyprland itself: whether the shell comes up again isn't known yet.
    if let Ok(hyprland) = Instance::find() {
        let _ = hyprland.request(&format!(
            "/notify 0 15000 0 Your own skyarch didn't work, so the official one runs again: {}",
            one_line(why)
        ));
    }
    done
}

/// After every end of one of the services: one that failed too often is left. systemd starts it again by itself, and
/// that is the official one then.
fn ended(places: &Places, unit: &str) -> Result {
    let Runs::Own(build) = places.runs() else {
        return Ok(());
    };
    let result = std::env::var("SERVICE_RESULT").unwrap_or_default();
    if result != "success" && places.failed(uptime()) {
        eprintln!("skyarch: {unit} ended once too often: {result}");
        let what = match unit.starts_with("skyarchd") {
            true => "its agent",
            false => "its bar and chat",
        };
        go_back(places, &build, &format!("{what} failed again and again"))?;
    }
    Ok(())
}

/// Watches the start of an own build: the daemon has to answer and the shell to draw something, both of this build,
/// and to stay.
fn watch(places: &Places) -> Result {
    let Runs::Own(build) = places.runs() else {
        return Ok(());
    };
    let programs = places.build(&build.id).ok_or("no build")?.join("bin");
    let connection = Connection::session()?;
    let until = Instant::now() + TO_START;
    let mut since: Option<(Instant, [i64; 2])> = None;
    loop {
        // Left meanwhile, by the person or as it failed again and again.
        if places.runs() != Runs::Own(build.clone()) {
            return Ok(());
        }
        let now = daemon_works(&connection, &programs)
            .and_then(|daemon| Ok([daemon, shell_works(&connection, &programs)?]));
        match (now, since) {
            (Ok(now), Some((at, was))) if now == was => {
                if at.elapsed() >= TO_STAY {
                    println!("the own build {} works", build.id);
                    return Ok(());
                }
            }
            (Ok(now), _) => since = Some((Instant::now(), now)),
            (Err(why), _) if Instant::now() >= until => return go_back(places, &build, &why),
            (Err(_), _) => since = None,
        }
        thread::sleep(LOOK);
    }
}

/// The process of the daemon, if it answers and is the build's; 0 if the person stopped it.
fn daemon_works(connection: &Connection, programs: &Path) -> std::result::Result<i64, String> {
    if stopped(connection, SERVICES[0]) {
        return Ok(0);
    }
    let says = Client::connect("cli")
        .and_then(|mut daemon| daemon.call(Call::Hello))
        .map_err(|e| {
            eprintln!("skyarch: {e}");
            "its agent doesn't answer".to_owned()
        })?;
    let pid = says["pid"].as_i64().unwrap_or_default();
    of_build(pid, programs, "skyarchd")
}

/// The process of the shell, if it has its name on the bus, draws something and is the build's.
fn shell_works(connection: &Connection, programs: &Path) -> std::result::Result<i64, String> {
    let bus = zbus::blocking::fdo::DBusProxy::new(connection).map_err(|e| e.to_string())?;
    let name = SHELL.try_into().expect("it is a name");
    let pid = bus
        .get_connection_unix_process_id(name)
        .map_err(|_| "its bar and chat don't start".to_owned())?;
    let layers = Instance::find()
        .and_then(|hyprland| hyprland.layers())
        .map_err(|e| e.to_string())?;
    if !layers.iter().any(|layer| layer.pid == i64::from(pid)) {
        return Err("nothing of its bar and chat shows".into());
    }
    of_build(pid.into(), programs, "skyarch-shell")
}

fn of_build(pid: i64, programs: &Path, program: &str) -> std::result::Result<i64, String> {
    let exe: PathBuf = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_default();
    if exe == programs.join(program) {
        Ok(pid)
    } else {
        // The official one runs in its place, or one that started before.
        Err(format!("its {program} doesn't start"))
    }
}

/// Whether somebody stopped the service, as the kill switch does: it didn't end by itself.
fn stopped(connection: &Connection, unit: &str) -> bool {
    let ask = || -> zbus::Result<bool> {
        let path: OwnedObjectPath = systemd(connection)?.call("LoadUnit", &(unit,))?;
        let on = |interface| Proxy::new(connection, "org.freedesktop.systemd1", &path, interface);
        let state: String = on("org.freedesktop.systemd1.Unit")?.get_property("ActiveState")?;
        let service = on("org.freedesktop.systemd1.Service")?;
        let result: String = service.get_property("Result")?;
        // How waitid(2) says that a signal ended it.
        let code: i32 = service.get_property("ExecMainCode")?;
        Ok(state == "inactive" && result == "success" && code == 2)
    };
    ask().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_which_switch_keeps_it_from_being_built() {
        let one = |on: bool| ("Week".to_owned(), on);
        let fox = |on: bool| ("Fox".to_owned(), on);
        assert!(not_built(&[one(false)]).contains("without “Week”"));
        assert!(not_built(&[one(true), fox(true)]).contains("with “Week” and “Fox”"));
        for neither in [vec![], vec![one(true), fox(false)]] {
            assert!(not_built(&neither).contains("together"));
        }
    }
}
