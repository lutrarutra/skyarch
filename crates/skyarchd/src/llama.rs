//! llama.cpp, the program that runs the models on this computer. It isn't part of skyarch, as most people run no model
//! here: Settings, *Local model*, offers it to who wants one, and removes it again.
//!
//! It comes as packages, from the repositories pacman is set up with, and through skyarch-pkgd like all others
//! ([`crate::packages`]), which has the person asked for an administrator's password. Nothing of it is asked of a
//! repository that isn't set up: where none has it, the page says that it isn't offered for this computer.
//!
//! NVIDIA's driver comes the same way ([`crate::nvidia`]).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use skyarch_packages::client::{Packages, Refused, Service, Wish};
use skyarch_packages::config::{Config, PACMAN_CONF};
use skyarch_packages::desk::Answer;
use skyarch_packages::job::{Event, Stage};

use crate::away::KeepsGoing;
use crate::packages::{self, Kit, Undone, Wanted};
use crate::settled::visible;
use crate::software::NO_SERVICE;

/// What skyarch-llama.service runs.
pub const SERVER: &str = "/usr/bin/llama-server";
/// What is installed: the program, and what has it use the graphics processor.
const PACKAGES: [&str; 2] = ["llama-cpp", "ggml-vulkan"];

/// Whether it is there.
pub fn is_here() -> bool {
    Path::new(SERVER).exists()
}

/// How it is with the program, as the settings show it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct State {
    pub installed: bool,
    /// Its packages are installed, so that they can be removed.
    pub removable: bool,
    /// A repository has it.
    pub offered: bool,
    /// What there is to download, in bytes, where that is known.
    pub download: Option<u64>,
    pub busy: Option<Busy>,
    /// What came of what was asked last: told when it ends, and kept while there is something to say of it.
    pub ended: Option<Ended>,
}

/// What is being done.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Busy {
    /// Rather than installed.
    pub removes: bool,
    /// How far it is, in words, and of a hundred where that is known.
    pub words: String,
    pub percent: Option<u8>,
    /// What it comes to, once that is known.
    pub about: String,
    /// It can still be given up.
    pub stops: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Ended {
    pub ok: bool,
    /// The person gave it up.
    pub stopped: bool,
    /// Why it isn't done, or what they have to know though it is.
    pub why: String,
}

/// What it is asked of; another in tests.
#[derive(Debug, Clone)]
pub struct Around {
    pub kit: Kit,
    /// What is installed; the first says whether it is there as packages.
    pub packages: Vec<String>,
    /// There once it is installed.
    pub server: PathBuf,
    pub pacman: PathBuf,
    pub settings: PathBuf,
    /// None where skyarch-pkgd isn't installed.
    pub service: fn() -> Option<Arc<dyn Packages>>,
    /// Has nothing of it run any more.
    pub quiet: fn() -> Result<(), String>,
}

impl Around {
    /// This computer, for what `packages` bring.
    pub fn here(kit: Kit, packages: Vec<String>, server: &str) -> Around {
        Around {
            kit,
            packages,
            server: server.into(),
            pacman: "/usr/bin/pacman".into(),
            settings: PACMAN_CONF.into(),
            service: || Service::find().map(|service| Arc::new(service) as Arc<dyn Packages>),
            quiet: || Ok(()),
        }
    }
}

/// See the module. Clones share it.
#[derive(Debug, Clone)]
pub struct Llama {
    around: Around,
    going: Arc<Mutex<Option<Busy>>>,
    /// What came of the last job, and whether that was to remove it.
    last: Arc<Mutex<Option<(bool, Ended)>>>,
    stop: Arc<AtomicBool>,
}

impl Default for Llama {
    fn default() -> Llama {
        Llama::with(Around {
            quiet: || {
                if let Some(model) = crate::model::local_in_use() {
                    return Err(format!("a chat is working with {model}"));
                }
                skyarch_models::stop_local_server().map_err(|e| e.to_string())
            },
            ..Around::here(Kit::Llama, PACKAGES.map(str::to_owned).to_vec(), SERVER)
        })
    }
}

impl Llama {
    pub fn with(around: Around) -> Llama {
        Llama {
            around,
            going: Arc::default(),
            last: Arc::default(),
            stop: Arc::default(),
        }
    }

    fn going(&self) -> MutexGuard<'_, Option<Busy>> {
        self.going.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn last(&self) -> MutexGuard<'_, Option<(bool, Ended)>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How it is now. It asks pacman, which takes a moment.
    pub fn state(&self) -> State {
        let installed = self.around.server.exists();
        // Not what failed and was done since in a terminal.
        let last = self.last().clone();
        let holds = last.filter(|(removed, ended)| ended.ok || *removed == installed);
        let mut state = State {
            installed,
            removable: installed
                && self
                    .packages()
                    .iter()
                    .any(|name| *name == self.around.packages[0]),
            busy: self.going().clone(),
            ended: holds.map(|(_, ended)| ended),
            ..State::default()
        };
        if !installed && (self.around.service)().is_some() {
            match self.download() {
                Some(bytes) => {
                    state.offered = true;
                    state.download = (bytes > 0).then_some(bytes);
                }
                // A repository that was only just set up has given no list yet; asking for it fetches that.
                None => state.offered = self.awaits_a_list(),
            }
        }
        state
    }

    fn pacman(&self, args: &[&str]) -> (bool, String) {
        let done = Command::new(&self.around.pacman)
            .args(args)
            .args(&self.around.packages)
            .env("LC_ALL", "C")
            .output();
        match done {
            Ok(done) => (
                done.status.success(),
                String::from_utf8_lossy(&done.stdout).into_owned(),
            ),
            Err(_) => (false, String::new()),
        }
    }

    /// Those of its packages that are installed.
    fn packages(&self) -> Vec<String> {
        // One that isn't there makes it fail, and the others are named all the same.
        let (_, said) = self.pacman(&["-Qq"]);
        let named = |line: &&str| self.around.packages.iter().any(|name| name == line);
        said.lines().filter(named).map(str::to_owned).collect()
    }

    /// How much there is to download, as pacman's own lists have it, with what it needs; none if they don't have it.
    fn download(&self) -> Option<u64> {
        let (all, said) = self.pacman(&["-S", "--print", "--needed", "--print-format", "%s"]);
        all.then(|| {
            said.lines()
                .filter_map(|l| l.trim().parse::<u64>().ok())
                .sum()
        })
    }

    /// Whether a repository is set up that pacman has no list of yet.
    fn awaits_a_list(&self) -> bool {
        Config::read(&self.around.settings).is_ok_and(|config| {
            let lists = config.db_path.join("sync");
            let set_up = config.repos.iter().filter(|repo| !repo.servers.is_empty());
            let mut lists = set_up.map(|repo| lists.join(format!("{}.db", repo.name)));
            lists.any(|list| !list.exists())
        })
    }

    pub fn is_busy(&self) -> bool {
        self.going().is_some()
    }

    /// Installs it, or removes it, on a thread of its own, and `tell`s each change.
    pub fn begin(
        &self,
        removes: bool,
        tell: impl Fn(&State) + Send + Sync + 'static,
    ) -> Result<(), String> {
        let service = (self.around.service)().ok_or(NO_SERVICE)?;
        {
            let mut going = self.going();
            if going.is_some() {
                return Err(format!(
                    "{} is being installed or removed already",
                    self.around.kit.name()
                ));
            }
            self.stop.store(false, Ordering::Relaxed);
            *self.last() = None;
            *going = Some(Busy {
                removes,
                words: "Finding out what belongs to it".into(),
                stops: true,
                ..Busy::default()
            });
        }
        let this = self.clone();
        let started = std::thread::Builder::new()
            .name("packages".into())
            .spawn(move || {
                let ended = this.work(service, removes, &tell);
                *this.last() = (!ended.why.is_empty()).then(|| (removes, ended.clone()));
                *this.going() = None;
                tell(&State {
                    ended: Some(ended),
                    ..this.state()
                });
            });
        started.map(drop).map_err(|e| {
            *self.going() = None;
            e.to_string()
        })
    }

    /// Gives it up, as far as it can be.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn work(
        &self,
        service: Arc<dyn Packages>,
        removes: bool,
        tell: &(dyn Fn(&State) + Send + Sync),
    ) -> Ended {
        let kit = self.around.kit;
        // The person may leave meanwhile.
        let keeps = KeepsGoing::start(match removes {
            true => Wanted::NoKit(kit, Vec::new()).does(),
            false => Wanted::Kit(kit, Vec::new()).does(),
        });
        let say = |busy: Busy| {
            tell(&State {
                installed: removes,
                removable: removes,
                offered: !removes,
                busy: Some(busy),
                ..State::default()
            });
        };
        let change = |change: &dyn Fn(&mut Busy)| {
            let mut going = self.going();
            let Some(busy) = going.as_mut() else { return };
            let before = busy.clone();
            change(busy);
            let now = busy.clone();
            drop(going);
            if now != before {
                keeps.gets_on();
                say(now);
            }
        };
        let begun = self.going().clone();
        begun.into_iter().for_each(say);
        let heard = |event: &Event| {
            change(&|busy| match event {
                Event::Progress(progress) => {
                    let known = matches!(progress.stage, Stage::Fetching | Stage::Changing);
                    busy.percent = known.then_some(progress.percent);
                }
                Event::Lists | Event::Changing => busy.stops = false,
                _ => {}
            });
        };
        let service = Heard {
            service: service.as_ref(),
            heard: &heard,
        };
        let says = |words: String| change(&|busy| busy.words.clone_from(&words));
        let over = || self.stop.load(Ordering::Relaxed);
        let not = |stopped: bool, why: String| Ended {
            ok: false,
            stopped,
            why,
        };

        let wanted = match removes {
            true => {
                // What runs isn't removed.
                if let Err(why) = (self.around.quiet)() {
                    return not(false, format!("{} isn't removed: {why}", kit.name()));
                }
                Wanted::NoKit(kit, self.packages())
            }
            false => Wanted::Kit(kit, self.around.packages.clone()),
        };
        let offer = match packages::offer(&service, wanted, &says, &over) {
            Ok(Some(offer)) => offer,
            Ok(None) => {
                return Ended {
                    ok: true,
                    ..Ended::default()
                };
            }
            Err(_) if over() => return not(true, String::new()),
            Err(end) => return not(false, visible(&end.why)),
        };
        change(&|busy| busy.about = offer.brief());
        match packages::carry_out(&service, &offer, &says, &over) {
            Ok(applied) => Ended {
                ok: true,
                stopped: false,
                why: offer.beside(&applied).unwrap_or_default(),
            },
            Err(Undone::Stopped) => not(true, String::new()),
            Err(Undone::Changed { why, .. } | Undone::Failed(why) | Undone::Declined(why)) => {
                not(false, offer.wanted.not_done(&why).why)
            }
            Err(Undone::Ended(end)) => not(false, end.why),
        }
    }
}

/// The service, and who hears all it tells: how far a job is, in more than words.
pub struct Heard<'a> {
    pub service: &'a dyn Packages,
    pub heard: &'a (dyn Fn(&Event) + Sync),
}

impl std::fmt::Debug for Heard<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.service.fmt(f)
    }
}

impl Packages for Heard<'_> {
    fn ask(
        &self,
        wish: &Wish,
        news: &mut dyn FnMut(&Event),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Answer, Refused> {
        let mut both = |event: &Event| {
            (self.heard)(event);
            news(event);
        };
        self.service.ask(wish, &mut both, stopped)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc;
    use std::time::Duration;

    use skyarch_packages::job::{Applied, Failed, Progress};
    use skyarch_packages::plan::{Change, Package, Plan, Removal};

    use super::*;
    use crate::packages::tests::Fake;

    /// A computer with a pacman that says what the test wants.
    struct Made(PathBuf);

    impl Made {
        /// `lists`: what pacman prints of the repositories, or nothing if none has it.
        fn new(name: &str, installed: &str, lists: Option<&str>) -> Made {
            let root =
                std::env::temp_dir().join(format!("skyarch-llama-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("db/sync")).unwrap();
            fs::write(root.join("db/sync/extra.db"), "").unwrap();
            let conf = format!(
                "[options]\nDBPath = {}\nArchitecture = aarch64\n[extra]\nServer = file:///none\n",
                root.join("db").display()
            );
            fs::write(root.join("pacman.conf"), conf).unwrap();
            let offers = match lists {
                Some(sizes) => format!("printf '{sizes}'"),
                None => "echo 'error: target not found: llama-cpp' >&2; exit 1".into(),
            };
            let pacman = format!(
                "#!/bin/sh\ncase $1 in -Qq) printf '{installed}'; exit 1;; *) {offers};; esac\n"
            );
            fs::write(root.join("pacman"), pacman).unwrap();
            fs::set_permissions(root.join("pacman"), fs::Permissions::from_mode(0o755)).unwrap();
            if !installed.is_empty() {
                fs::write(root.join("llama-server"), "").unwrap();
            }
            Made(root)
        }

        fn llama(&self, service: fn() -> Option<Arc<dyn Packages>>) -> Llama {
            Llama::with(Around {
                kit: Kit::Llama,
                packages: PACKAGES.map(str::to_owned).to_vec(),
                server: self.0.join("llama-server"),
                pacman: self.0.join("pacman"),
                settings: self.0.join("pacman.conf"),
                service,
                quiet: || Ok(()),
            })
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Does it, and gives all that was told.
    fn told(llama: &Llama, removes: bool) -> Vec<State> {
        let (sender, heard) = mpsc::channel();
        let tell = move |state: &State| sender.send(state.clone()).unwrap();
        llama.begin(removes, tell).unwrap();
        let mut all: Vec<State> = Vec::new();
        while all.last().is_none_or(|state| state.ended.is_none()) {
            all.push(heard.recv_timeout(Duration::from_secs(20)).unwrap());
        }
        all
    }

    fn change(name: &str, from: Option<&str>) -> Change {
        Change {
            package: Package {
                name: name.into(),
                version: "1-1".into(),
                repo: "extra".into(),
                sha256: String::new(),
            },
            from: from.map(str::to_owned),
            named: from.is_none(),
            size: 60_000_000,
            size_before: 0,
        }
    }

    fn installs() -> Answer {
        Answer::Plan {
            id: "7".into(),
            plan: Plan {
                names: PACKAGES.map(str::to_owned).to_vec(),
                changes: vec![
                    change("llama-cpp", None),
                    change("ggml-vulkan", None),
                    change("ggml", None),
                    change("linux", Some("0-1")),
                ],
                download: 31_000_000,
                ..Plan::default()
            },
        }
    }

    #[test]
    fn where_no_repository_has_it_it_isnt_offered() {
        let service = || Some(Arc::new(Fake::default()) as Arc<dyn Packages>);
        let made = Made::new("none", "", None);
        assert_eq!(made.llama(service).state(), State::default());

        // Nor where nothing could install it.
        let made = Made::new("alone", "", Some("30\n"));
        assert_eq!(made.llama(|| None).state(), State::default());
        assert!(made.llama(|| None).begin(false, |_| {}).is_err());
    }

    #[test]
    fn where_a_repository_has_it_its_size_is_told() {
        let service = || Some(Arc::new(Fake::default()) as Arc<dyn Packages>);
        let made = Made::new("offers", "", Some("30000000\\n1000000\\n"));
        let state = made.llama(service).state();
        assert!(state.offered && !state.installed);
        assert_eq!(state.download, Some(31_000_000));
    }

    #[test]
    fn a_repository_that_was_only_just_set_up_may_have_it() {
        let service = || Some(Arc::new(Fake::default()) as Arc<dyn Packages>);
        let made = Made::new("new", "", None);
        fs::remove_file(made.0.join("db/sync/extra.db")).unwrap();
        let state = made.llama(service).state();
        assert!(state.offered);
        assert_eq!(state.download, None);
    }

    #[test]
    fn installing_it_tells_how_far_it_is_and_what_comes_along() {
        let service = || {
            let answers = vec![Ok(installs()), Ok(Answer::Applied(Applied::default()))];
            Some(Arc::new(Fake {
                tells: vec![
                    Event::Lists,
                    Event::Progress(Progress {
                        stage: Stage::Changing,
                        percent: 70,
                    }),
                ],
                ..Fake::answering(answers)
            }) as Arc<dyn Packages>)
        };
        let made = Made::new("installs", "", Some("31000000\\n"));
        let all = told(&made.llama(service), false);
        let busy: Vec<&Busy> = all.iter().filter_map(|state| state.busy.as_ref()).collect();
        let last = busy.last().unwrap();
        assert_eq!((last.percent, last.stops), (Some(70), false));
        assert_eq!(last.words, "Installing packages: 70%");
        assert_eq!(
            last.about,
            "Downloads 31\u{a0}MB. Upgrades 1 package of the system along with it."
        );
        assert!(busy[0].stops && busy[0].about.is_empty());
        let ended = all.last().unwrap();
        assert!(ended.busy.is_none());
        assert_eq!(
            ended.ended,
            Some(Ended {
                ok: true,
                ..Ended::default()
            })
        );
    }

    #[test]
    fn what_went_wrong_is_told_in_words() {
        let made = Made::new("fails", "", Some("1\\n"));
        let ends = |service| {
            let llama = made.llama(service);
            let ended = told(&llama, false).pop().unwrap().ended.unwrap();
            assert!(!ended.ok);
            // It can be tried again.
            assert!(llama.going().is_none());
            ended.why
        };
        let no_password = ends(|| {
            let refused = Refused::NotAllowed("the password wasn't given".into());
            Some(Arc::new(Fake::answering(vec![
                Ok(installs()),
                Err(refused),
            ])))
        });
        assert_eq!(
            no_password,
            "llama.cpp isn't installed: the password wasn't given"
        );
        let not_there = ends(|| {
            let failed = Failed::new("no repository has llama-cpp");
            Some(Arc::new(Fake::answering(vec![Ok(Answer::Failed(failed))])))
        });
        assert_eq!(
            not_there,
            "llama.cpp isn't installed: no repository has llama-cpp"
        );
    }

    #[test]
    fn it_is_removed_with_the_packages_that_are_there() {
        static ASKED: Mutex<Vec<Wish>> = Mutex::new(Vec::new());
        #[derive(Debug)]
        struct Keeps(Fake);
        impl Packages for Keeps {
            fn ask(
                &self,
                wish: &Wish,
                news: &mut dyn FnMut(&Event),
                stopped: &dyn Fn() -> bool,
            ) -> Result<Answer, Refused> {
                ASKED.lock().unwrap().push(wish.clone());
                self.0.ask(wish, news, stopped)
            }
        }
        let service = || {
            let plan = Plan {
                remove: true,
                names: vec!["llama-cpp".into()],
                removals: vec![Removal {
                    name: "llama-cpp".into(),
                    version: "1-1".into(),
                    by: None,
                    size: 60_000_000,
                }],
                ..Plan::default()
            };
            let id = "8".into();
            let answers = vec![
                Ok(Answer::Plan { id, plan }),
                Ok(Answer::Applied(Applied::default())),
            ];
            Some(Arc::new(Keeps(Fake::answering(answers))) as Arc<dyn Packages>)
        };
        let made = Made::new("removes", "llama-cpp\\n", None);
        let llama = made.llama(service);
        assert!(llama.state().removable);
        let all = told(&llama, true);
        assert!(all.last().unwrap().ended.as_ref().unwrap().ok);
        let busy = all.iter().rev().find_map(|state| state.busy.clone());
        assert_eq!(busy.unwrap().about, "Frees 60\u{a0}MB.");
        assert_eq!(
            *ASKED.lock().unwrap(),
            [
                Wish::Remove(vec!["llama-cpp".into()]),
                Wish::Apply("8".into())
            ]
        );

        // Not while something works with it.
        let mut around = made.llama(service).around;
        around.quiet = || Err("a chat is working with local/Small".into());
        let ended = told(&Llama::with(around), true).pop().unwrap().ended;
        assert_eq!(
            ended.unwrap().why,
            "llama.cpp isn't removed: a chat is working with local/Small"
        );
    }

    /// The unit runs what is looked for here, and isn't tried where that is missing.
    #[test]
    fn the_unit_needs_the_program() {
        let unit = include_str!("../../../config/systemd/skyarch-llama.service");
        assert!(unit.contains(&format!("ConditionPathExists={SERVER}\n")));
        assert!(unit.contains(&format!("ExecStart={SERVER} ")));
    }
}
