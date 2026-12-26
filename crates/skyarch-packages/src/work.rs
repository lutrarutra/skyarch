//! How a job is done, whatever does it: libalpm (skyarch-pkgd), or what stands for it in a test.
//!
//! Every job that installs something is a full upgrade, with the packages that were asked for: Arch
//! supports no other way to install something from newer lists than those the system was upgraded
//! from. Removing needs no lists, and leaves pacman's as they are.

use std::fmt;
use std::path::Path;

use crate::config::Config;
use crate::gate::Gate;
use crate::job::{Applied, Done, Failed, Job, Stage};
use crate::lists::Lists;
use crate::plan::{self, Plan};
use crate::removing::{self, Around, Local};

/// What libalpm does for a job. `db` is the folder of its lists and its lock: pacman's, or the
/// service's own to plan and to fetch with, from where nothing of the system can be changed.
pub trait Library {
    /// Fetches the lists that have changed.
    fn refresh(&mut self, db: &Path) -> Result<(), String>;

    /// Does something with the packages of `db` locked against other programs.
    fn locked(
        &mut self,
        db: &Path,
        during: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<(), String>;

    /// Finds out what upgrading everything and installing `names` comes to. That stays open, and
    /// `db` locked, until it is committed or released.
    fn resolve(&mut self, db: &Path, names: &[String]) -> Result<Plan, Failed>;

    /// Has `choose` work out from the installed packages which go, and checks that this can be done.
    /// It stays open as with [`Library::resolve`].
    fn resolve_removal(
        &mut self,
        db: &Path,
        choose: &dyn Fn(&dyn Local) -> Result<Plan, Failed>,
    ) -> Result<Plan, Failed>;

    /// Fetches the packages of what was resolved in the service's own folder, and checks them. They are
    /// in pacman's cache then, and nothing else is changed.
    fn fetch(&mut self) -> Result<(), String>;

    /// Does what was resolved. Before the first change it calls [`Gate::change`].
    fn commit(&mut self, by: u32) -> Result<Applied, String>;

    /// Closes what was resolved, and unlocks.
    fn release(&mut self);
}

/// What is to be found out.
#[derive(Debug, Clone, Copy)]
struct Wanted<'a> {
    names: &'a [String],
    remove: bool,
}

/// Does `job` with `library`, planning in the service's folder `own`. `around` tells what runs, at
/// the moment it is asked.
pub fn work(
    job: &Job,
    config: &Config,
    own: &Path,
    library: &mut dyn Library,
    around: &dyn Fn() -> Around,
    gate: &Gate,
) -> Result<Done, Failed> {
    // Somebody is at it, or was and broke off: neither is for this service to put right.
    let lock = config.lock_file();
    if lock.exists() {
        return Err(Failed::new(format!(
            "another program is changing the packages now. If none is, one broke off and left {}",
            lock.display()
        )));
    }
    let removes = match job {
        Job::Plan { .. } => false,
        Job::PlanRemoval { .. } => true,
        Job::Apply { plan, .. } => plan.remove,
    };
    let unset = config.repos.iter().find(|repo| repo.servers.is_empty());
    if let Some(repo) = unset.filter(|_| !removes) {
        return Err(Failed::new(format!(
            "no server is set up for the repository {}: pacman's mirror list has none",
            repo.name
        )));
    }
    let lists = Lists::new(config, own);
    lists.prepare()?;
    match job {
        Job::Plan { names } => {
            let names = match names.is_empty() {
                true => Vec::new(),
                false => plan::names(names)?,
            };
            gate.progress(Stage::Lists, 0);
            library.refresh(lists.own())?;
            gate.progress(Stage::Resolving, 0);
            let wanted = Wanted {
                names: &names,
                remove: false,
            };
            let plan = resolved(library, lists.own(), wanted, config, around)?;
            library.release();
            Ok(Done::Plan(plan))
        }
        Job::PlanRemoval { names } => {
            let wanted = Wanted {
                names: &plan::names(names)?,
                remove: true,
            };
            gate.progress(Stage::Resolving, 0);
            let plan = resolved(library, lists.own(), wanted, config, around)?;
            library.release();
            Ok(Done::Plan(plan))
        }
        Job::Apply { plan, by } => {
            if plan.is_empty() {
                return Err(Failed::new("there is nothing to do"));
            }
            gate.progress(Stage::Resolving, 0);
            if !plan.remove {
                // First with the own lists: pacman's stay as they are where the plan doesn't hold, and
                // while it is fetched, which takes long, fails easily and can be stopped.
                as_planned(plan, library, lists.own(), config, around)?;
                gate.progress(Stage::Fetching, 0);
                let fetched = library.fetch();
                library.release();
                fetched?;
                library.locked(&config.db_path, &mut || {
                    gate.settle();
                    lists.publish()
                })?;
            }
            as_planned(plan, library, &config.db_path, config, around)?;
            let applied = library.commit(*by);
            library.release();
            Ok(Done::Applied(Applied {
                restart: plan.wants_restart().into_iter().map(Into::into).collect(),
                ..applied?
            }))
        }
    }
}

/// Resolves it, and leaves it open only if it may be done.
fn resolved(
    library: &mut dyn Library,
    db: &Path,
    wanted: Wanted<'_>,
    config: &Config,
    around: &dyn Fn() -> Around,
) -> Result<Plan, Failed> {
    let Wanted { names, remove } = wanted;
    let plan = match remove {
        true => {
            library.resolve_removal(db, &|local| removing::plan(names, local, &around(), config))?
        }
        false => library.resolve(db, names)?,
    };
    let plan = plan.sorted();
    if let Some(why) = plan.refused(config) {
        library.release();
        return Err(Failed::new(why));
    }
    Ok(plan)
}

fn as_planned(
    plan: &Plan,
    library: &mut dyn Library,
    db: &Path,
    config: &Config,
    around: &dyn Fn() -> Around,
) -> Result<(), Failed> {
    let wanted = Wanted {
        names: &plan.names,
        remove: plan.remove,
    };
    let now = resolved(library, db, wanted, config, around)?;
    if let Some(why) = plan.differs(&now) {
        library.release();
        return Err(Failed::changed(format!(
            "it isn't the same any more: {why}"
        )));
    }
    Ok(())
}

impl fmt::Debug for dyn Library {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Library")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::job::Event;
    use crate::plan::tests::vlc;
    use crate::removing::tests::{Has, krita};
    use crate::testing::{Folder, Said, change, plain_config, removal};

    /// Stands for libalpm: a list is a file, and what it says is what a job comes to.
    #[derive(Default)]
    struct Fake {
        /// What a refresh finds, by the content of the list it leaves.
        newest: String,
        plans: Vec<(&'static str, Plan)>,
        installed: Has,
        open: Option<PathBuf>,
        did: Vec<String>,
        /// Another program's doing, after the lists were given to pacman.
        between: Option<&'static str>,
        fails: Option<&'static str>,
        no_packages: bool,
    }

    impl Fake {
        fn lock(&mut self, db: &Path) {
            assert!(self.open.is_none(), "still open");
            fs::File::create_new(db.join("db.lck")).unwrap();
            self.open = Some(db.to_owned());
        }
    }

    impl Library for Fake {
        fn refresh(&mut self, db: &Path) -> Result<(), String> {
            if self.newest.is_empty() {
                return Err("no network".into());
            }
            fs::write(db.join("sync/extra.db"), &self.newest).unwrap();
            self.did.push("refresh".into());
            Ok(())
        }

        fn locked(
            &mut self,
            db: &Path,
            during: &mut dyn FnMut() -> Result<(), String>,
        ) -> Result<(), String> {
            self.lock(db);
            let done = during();
            self.release();
            self.did.push("publish".into());
            if let Some(list) = self.between {
                fs::write(db.join("sync/extra.db"), list).unwrap();
            }
            done
        }

        fn resolve(&mut self, db: &Path, names: &[String]) -> Result<Plan, Failed> {
            self.lock(db);
            let list = fs::read_to_string(db.join("sync/extra.db")).unwrap();
            let found = self.plans.iter().find(|(of, _)| *of == list);
            let (_, plan) = found.expect("a list of the test's");
            Ok(Plan {
                names: names.to_vec(),
                ..plan.clone()
            })
        }

        fn resolve_removal(
            &mut self,
            db: &Path,
            choose: &dyn Fn(&dyn Local) -> Result<Plan, Failed>,
        ) -> Result<Plan, Failed> {
            self.lock(db);
            let plan = choose(&self.installed);
            if plan.is_err() {
                self.release();
            }
            plan
        }

        fn fetch(&mut self) -> Result<(), String> {
            let db = self.open.clone().unwrap();
            if self.no_packages {
                return Err("the server is gone".into());
            }
            let at = db.file_name().unwrap().display();
            self.did.push(format!("fetch in {at}"));
            Ok(())
        }

        fn commit(&mut self, by: u32) -> Result<Applied, String> {
            let db = self.open.clone().unwrap();
            self.did.push(format!(
                "commit in {} by {by}",
                db.file_name().unwrap().display()
            ));
            match self.fails {
                Some(why) => Err(why.into()),
                None => Ok(Applied::default()),
            }
        }

        fn release(&mut self) {
            let db = self.open.take().expect("open");
            fs::remove_file(db.join("db.lck")).unwrap();
        }
    }

    struct Bench {
        folder: Folder,
        config: Config,
        fake: Fake,
        said: Said,
        running: Around,
    }

    impl Bench {
        fn new() -> Bench {
            let folder = Folder::new();
            folder.write("pacman/sync/extra.db", "old");
            fs::create_dir_all(folder.path().join("pacman/local")).unwrap();
            let mut config = plain_config();
            config.db_path = folder.path().join("pacman");
            let mut later = vlc();
            later.changes[1].package.version = "3.1-1".into();
            let mut harmful = vlc();
            harmful.removals.push(removal("linux", Some("vlc")));
            Bench {
                config,
                folder,
                fake: Fake {
                    newest: "new".into(),
                    plans: vec![
                        ("old", Plan::default()),
                        ("new", vlc()),
                        ("later", later),
                        ("harmful", harmful),
                    ],
                    ..Fake::default()
                },
                said: Said::default(),
                running: Around::default(),
            }
        }

        fn work(&mut self, job: &Job) -> Result<Done, Failed> {
            let gate = Gate::new(Box::new(self.said.clone()));
            let own = self.folder.path().join("own");
            let running = self.running.clone();
            let around = || running.clone();
            let done = work(job, &self.config, &own, &mut self.fake, &around, &gate);
            assert!(self.fake.open.is_none(), "left open");
            assert!(!own.join("db.lck").exists());
            done
        }

        fn plan(&mut self) -> Result<Plan, Failed> {
            let names = vec!["vlc".into()];
            match self.work(&Job::Plan { names })? {
                Done::Plan(plan) => Ok(plan),
                other => panic!("{other:?}"),
            }
        }

        fn apply(&mut self, plan: Plan) -> Result<Done, Failed> {
            self.work(&Job::Apply { plan, by: 1000 })
        }

        fn pacmans(&self) -> String {
            fs::read_to_string(self.folder.path().join("pacman/sync/extra.db")).unwrap()
        }
    }

    #[test]
    fn a_plan_is_made_with_fresh_lists_and_changes_nothing_of_pacman_s() {
        let mut bench = Bench::new();
        assert_eq!(bench.plan(), Ok(vlc()));
        assert_eq!(bench.fake.did, ["refresh"]);
        assert_eq!(bench.pacmans(), "old");
        let stages: Vec<Stage> = bench
            .said
            .events()
            .into_iter()
            .map(|e| match e {
                Event::Progress(p) => p.stage,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(stages, [Stage::Lists, Stage::Resolving]);
    }

    #[test]
    fn what_was_planned_is_done_with_the_lists_it_was_planned_with() {
        let mut bench = Bench::new();
        let plan = bench.plan().unwrap();
        // Later ones aren't fetched for it.
        bench.fake.newest = "later".into();
        assert_eq!(bench.apply(plan), Ok(Done::Applied(Applied::default())));
        assert_eq!(
            bench.fake.did,
            [
                "refresh",
                "fetch in own",
                "publish",
                "commit in pacman by 1000"
            ]
        );
        assert_eq!(bench.pacmans(), "new");
        assert!(bench.said.events().contains(&Event::Lists));
    }

    #[test]
    fn pacman_s_lists_stay_when_it_can_t_be_fetched() {
        let mut bench = Bench::new();
        let plan = bench.plan().unwrap();
        bench.fake.no_packages = true;
        assert_eq!(bench.apply(plan), Err(Failed::new("the server is gone")));
        assert_eq!(bench.fake.did, ["refresh"]);
        assert_eq!(bench.pacmans(), "old");
        assert!(!bench.said.events().contains(&Event::Lists));
    }

    #[test]
    fn a_plan_that_no_longer_holds_is_not_done_and_leaves_pacman_s_lists() {
        let mut bench = Bench::new();
        let mut plan = bench.plan().unwrap();
        plan.changes[1].package.sha256 = "what the caller made up".into();
        let failed = bench.apply(plan.clone()).unwrap_err();
        assert!(failed.changed && failed.broke_off.is_none());
        assert_eq!(bench.fake.did, ["refresh"]);
        assert_eq!(bench.pacmans(), "old");
        // One made since had newer lists.
        let plan = bench.plan().unwrap();
        bench.fake.newest = "later".into();
        bench.plan().unwrap();
        let failed = bench.apply(plan).unwrap_err();
        assert!(
            failed.why.contains("vlc 3.1-1 would be installed now"),
            "{}",
            failed.why
        );
        assert_eq!(bench.pacmans(), "old");
    }

    #[test]
    fn it_is_looked_at_again_once_pacman_is_locked() {
        let mut bench = Bench::new();
        let plan = bench.plan().unwrap();
        bench.fake.between = Some("later");
        let failed = bench.apply(plan).unwrap_err();
        assert!(failed.changed, "{failed:?}");
        assert_eq!(bench.fake.did, ["refresh", "fetch in own", "publish"]);
    }

    #[test]
    fn what_the_system_needs_is_refused_when_planned_and_when_done() {
        let mut bench = Bench::new();
        let plan = bench.plan().unwrap();
        bench.fake.newest = "harmful".into();
        let failed = bench.plan().unwrap_err();
        assert!(failed.why.contains("remove linux"), "{}", failed.why);
        let harmful = Plan {
            removals: vec![removal("linux", Some("vlc"))],
            ..plan
        };
        let failed = bench.apply(harmful).unwrap_err();
        assert!(failed.why.contains("remove linux"), "{}", failed.why);
        assert_eq!(bench.fake.did, ["refresh", "refresh"]);
    }

    #[test]
    fn nothing_is_done_while_pacman_is_locked_or_has_no_servers() {
        let mut bench = Bench::new();
        let lock = bench.folder.write("pacman/db.lck", "");
        let failed = bench.plan().unwrap_err();
        assert!(failed.why.contains("db.lck"), "{}", failed.why);
        assert!(lock.exists());
        fs::remove_file(lock).unwrap();
        bench.config.repos[0].servers.clear();
        assert!(bench.plan().unwrap_err().why.contains("mirror list"));
        assert!(bench.fake.did.is_empty());
    }

    #[test]
    fn names_are_checked_here_too_and_failures_told() {
        let mut bench = Bench::new();
        let names = vec!["--overwrite".into()];
        assert!(bench.work(&Job::Plan { names }).is_err());
        assert!(bench.fake.did.is_empty());
        assert!(
            bench
                .apply(Plan::default())
                .unwrap_err()
                .why
                .contains("nothing to do")
        );
        let plan = bench.plan().unwrap();
        bench.fake.fails = Some("no space left");
        assert_eq!(bench.apply(plan), Err(Failed::new("no space left")));
        bench.fake.newest.clear();
        assert_eq!(bench.plan(), Err(Failed::new("no network")));
    }

    #[test]
    fn a_removal_needs_no_lists_and_is_done_as_planned() {
        let mut bench = Bench::new();
        bench.config.repos[0].servers.clear();
        bench.fake.newest.clear();
        bench.fake.installed = krita();
        let names = vec!["krita".to_owned()];
        let job = Job::PlanRemoval { names };
        let planned = |bench: &mut Bench| match bench.work(&job) {
            Ok(Done::Plan(plan)) => plan,
            other => panic!("{other:?}"),
        };
        let plan = planned(&mut bench);
        assert!(plan.remove && plan.removals.len() == 5, "{plan:?}");
        assert!(bench.fake.did.is_empty());
        // The app was opened since, or something came that needs a part of it.
        bench.running.running.insert("usr/bin/krita".into());
        let failed = bench.apply(plan.clone()).unwrap_err();
        assert!(failed.changed && failed.why.contains("running"));
        bench.running = Around::default();
        bench.fake.installed.0[12].needs.push("quazip".into());
        let failed = bench.apply(plan.clone()).unwrap_err();
        assert!(
            failed.changed && failed.why.contains("wouldn't be removed any more"),
            "{failed:?}"
        );
        assert!(bench.fake.did.is_empty());
        bench.fake.installed = krita();
        assert_eq!(bench.apply(plan), Ok(Done::Applied(Applied::default())));
        assert_eq!(bench.fake.did, ["commit in pacman by 1000"]);
        assert!(!bench.said.events().contains(&Event::Lists));
        assert_eq!(bench.pacmans(), "old");
        let names = vec!["base".to_owned()];
        assert!(bench.work(&Job::PlanRemoval { names }).is_err());
        assert!(bench.work(&Job::PlanRemoval { names: Vec::new() }).is_err());
    }

    #[test]
    fn an_upgrade_names_no_package() {
        let mut bench = Bench::new();
        bench.fake.plans[1].1.changes = vec![change("firefox", "2-1", false)];
        let done = bench.work(&Job::Plan { names: Vec::new() }).unwrap();
        assert!(matches!(done, Done::Plan(plan) if plan.names.is_empty()));
    }
}
