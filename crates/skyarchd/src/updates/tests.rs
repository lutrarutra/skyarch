use std::os::unix::fs::symlink;

use skyarch_packages::client::{Refused, Wish};
use skyarch_packages::desk::Answer;
use skyarch_packages::job::{Applied, BrokeOff, Failed, Trouble as Beside, What};
use skyarch_packages::plan::{Change, Package, Removal};
use skyarch_software::job::Newer;

use super::*;
use crate::packages::tests::Fake;

const NOW: i64 = 1_798_200_000;
const MAPS: &str = "app/org.example.Maps/x86_64/stable";

/// Flatpak, as far as it is asked here.
#[derive(Debug, Default)]
struct Apps {
    updates: job::Updates,
    fails: Option<&'static str>,
    done: Mutex<Vec<Job>>,
}

impl Flatpak for Apps {
    fn run(
        &self,
        job: &Job,
        progress: &mut dyn FnMut(Progress),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Done>, job::Failed> {
        lock(&self.done).push(job.clone());
        if stopped() {
            return Ok(None);
        }
        match (job, self.fails) {
            (Job::Updates, _) => Ok(Some(Done::Updates(self.updates.clone()))),
            (_, Some(why)) => Err(job::Failed::new(why)),
            _ => {
                progress(Progress { percent: 50 });
                Ok(Some(Done::Nothing))
            }
        }
    }
}

fn change(name: &str, from: Option<&str>, to: &str) -> Change {
    Change {
        package: Package {
            name: name.into(),
            version: to.into(),
            repo: "extra".into(),
            sha256: String::new(),
        },
        from: from.map(Into::into),
        named: false,
        size: 1,
        size_before: 1,
    }
}

fn plan() -> Plan {
    Plan {
        changes: vec![
            change("linux", Some("1-1"), "2-1"),
            change("skyarch-git", Some("r1-1"), "r2-1"),
            change("newlib", None, "1-1"),
        ],
        download: 100,
        own_download: 30,
        ..Plan::default()
    }
}

fn planned(plan: Plan) -> Result<Answer, Refused> {
    Ok(Answer::Plan {
        id: "7".into(),
        plan,
    })
}

fn maps(reaches: &[&str]) -> job::Updates {
    job::Updates {
        apps: vec![Newer {
            reference: MAPS.into(),
            name: "Maps".into(),
            from: "abc".into(),
            reaches: reaches.iter().map(|r| (*r).into()).collect(),
        }],
        with: Vec::new(),
        download: 5,
    }
}

/// A computer in a folder of the test's own.
struct Made {
    dir: tempfile::TempDir,
    updates: Arc<Updates>,
    packages: Arc<Fake>,
    apps: Arc<Apps>,
}

fn made(answers: Vec<Result<Answer, Refused>>, apps: Apps) -> Made {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    for name in ["linux-1-1", "skyarch-git-r1-1"] {
        fs::create_dir_all(at("local").join(name)).unwrap();
    }
    // It runs since 1000 seconds, with the kernel of `linux`.
    fs::create_dir_all(at("usr/lib/modules/1-1")).unwrap();
    fs::create_dir_all(at("proc/sys/kernel")).unwrap();
    fs::write(at("usr/lib/modules/1-1/pkgbase"), "linux\n").unwrap();
    fs::write(at("proc/sys/kernel/osrelease"), "1-1\n").unwrap();
    fs::write(at("proc/stat"), format!("btime {}\n", NOW - 1000)).unwrap();
    fs::create_dir_all(at("flatpak").join(MAPS)).unwrap();
    symlink("abc", at("flatpak").join(MAPS).join("active")).unwrap();
    let (packages, apps) = (Arc::new(Fake::answering(answers)), Arc::new(apps));
    let updates = Arc::new(Updates::with(Around {
        packages: Some(packages.clone()),
        flatpak: Some(apps.clone()),
        installed: Some(at("local")),
        log: at("pacman.log"),
        apps: Some(at("flatpak")),
        kept: Some(at("state/updates.json")),
        computer: Computer::at(dir.path().into(), None, 1, |_| Vec::new()),
        now: || NOW,
        way: || Way::Open,
        on_battery: || false,
        fetch: |address, _| match address {
            news::FEED => Ok(
                b"<rss><item><title>By hand</title><link>https://archlinux.org/news/x/</link>\
                <pubDate>Fri, 25 Dec 2026 10:00:00 +0000</pubDate></item></rss>"
                    .to_vec(),
            ),
            "https://hold.example" => Ok(
                br#"{"holds":[{"versions":{"linux":"2-1"},"why":"It breaks.",
                "from":"2026-12-24T00:00:00Z","until":"2026-12-27T00:00:00Z"}]}"#
                    .to_vec(),
            ),
            _ => Err("no such file".into()),
        },
        hold: "",
    }));
    Made {
        dir,
        updates,
        packages,
        apps,
    }
}

impl Made {
    fn look(&self) -> State {
        self.updates.enter(false).unwrap();
        self.updates.look_and_keep();
        self.updates.state()
    }

    /// Updates, and gives what is said of it.
    fn install(&self) -> Option<Ended> {
        self.updates.enter(true).unwrap();
        let ended = self.updates.install();
        self.updates.leave();
        ended
    }

    fn log(&self, lines: &str) {
        fs::write(self.dir.path().join("pacman.log"), lines).unwrap();
    }
}

fn applied() -> Result<Answer, Refused> {
    Ok(Answer::Applied(Applied::default()))
}

fn names(part: &Part) -> Vec<&str> {
    part.items.iter().map(|i| i.name.as_str()).collect()
}

#[test]
fn a_look_says_what_comes_and_installs_nothing() {
    let made = made(
        vec![planned(plan())],
        Apps {
            updates: maps(&["the network"]),
            ..Apps::default()
        },
    );
    let state = made.look();
    assert_eq!(names(&state.found.skyarch), ["skyarch-git"]);
    assert_eq!(names(&state.found.system), ["linux", "newlib"]);
    assert_eq!(names(&state.found.apps), ["Maps"]);
    assert_eq!(state.found.apps.items[0].reaches, ["the network"]);
    let sizes = [&state.found.skyarch, &state.found.system, &state.found.apps];
    assert_eq!(sizes.map(|part| part.download), [30, 70, 5]);
    assert_eq!((state.checked, state.problem.as_str()), (Some(NOW), ""));
    assert_eq!((state.busy, state.hold), (None, None));
    assert_eq!(state.news[0].title, "By hand");
    assert_eq!(*lock(&made.packages.asked), [Wish::Upgrade]);
    assert_eq!(*lock(&made.apps.done), [Job::Updates]);
    // It is there after the daemon starts anew, too.
    let file = made.updates.around.kept.clone().unwrap();
    let kept: Kept = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(kept.found, state.found);
}

#[test]
fn what_was_updated_elsewhere_isnt_shown_any_more() {
    let made = made(
        vec![planned(plan())],
        Apps {
            updates: maps(&[]),
            ..Apps::default()
        },
    );
    made.look();
    let local = made.dir.path().join("local");
    fs::rename(local.join("linux-1-1"), local.join("linux-2-1")).unwrap();
    fs::create_dir(local.join("newlib-1-1")).unwrap();
    let active = made.dir.path().join("flatpak").join(MAPS).join("active");
    fs::remove_file(&active).unwrap();
    symlink("def", &active).unwrap();
    let found = made.updates.state().found;
    assert!(found.system.items.is_empty() && found.apps.items.is_empty());
    assert_eq!((found.count(), found.download()), (1, 30));
}

#[test]
fn a_part_that_cant_be_looked_at_leaves_what_was_known() {
    let failed = Ok(Answer::Failed(Failed::new("no mirror answers")));
    let made = made(vec![planned(plan()), failed], Apps::default());
    let before = made.look();
    let state = made.look();
    assert_eq!(state.found, before.found);
    assert_eq!(
        state.problem,
        "The system couldn't be looked at: no mirror answers."
    );
}

#[test]
fn one_press_updates_the_system_and_the_apps() {
    let answers = vec![planned(plan()), planned(plan()), applied()];
    let made = made(
        answers,
        Apps {
            updates: maps(&[]),
            ..Apps::default()
        },
    );
    made.look();
    let ended = made.install().unwrap();
    assert_eq!((ended.ok, ended.why.as_str()), (true, ""));
    assert!(made.updates.state().found.is_empty());
    let asked = lock(&made.packages.asked).clone();
    assert_eq!(asked[2], Wish::Apply("7".into()));
    let update = Job::Update { updates: maps(&[]) };
    assert_eq!(lock(&made.apps.done).last(), Some(&update));
}

#[test]
fn what_the_person_didnt_see_isnt_installed() {
    let mut goes = plan();
    goes.removals.push(Removal {
        name: "vlc".into(),
        version: "1-1".into(),
        by: None,
        size: 1,
    });
    let answers = vec![
        planned(plan()),
        planned(goes.clone()),
        planned(goes),
        applied(),
    ];
    let made = made(answers, Apps::default());
    made.look();
    let ended = made.install().unwrap();
    assert!(
        !ended.ok && ended.why.contains("vlc would be removed"),
        "{ended:?}"
    );
    // Now it is shown.
    assert_eq!(made.updates.state().found.goes, ["vlc"]);
    assert!(made.install().unwrap().ok);
    // An app's as well.
    let of = |updates: &job::Updates| Found {
        apps: part_of(updates),
        ..Found::default()
    };
    let more = beyond(&of(&maps(&[])), &of(&maps(&["your files"])));
    assert_eq!(more.as_deref(), Some("Maps may reach your files"));
    assert_eq!(beyond(&of(&maps(&["your files"])), &of(&maps(&[]))), None);
}

#[test]
fn without_the_password_nothing_is_updated() {
    let refused = Err(Refused::NotAllowed("no".into()));
    let made = made(
        vec![planned(plan()), refused],
        Apps {
            updates: maps(&[]),
            ..Apps::default()
        },
    );
    let ended = made.install().unwrap();
    assert!(
        !ended.ok && ended.why.starts_with("Nothing was updated"),
        "{ended:?}"
    );
    assert_eq!(*lock(&made.apps.done), [Job::Updates]);
    assert_eq!(made.updates.state().found.count(), 4);
}

#[test]
fn apps_that_fail_dont_hide_that_the_system_is_updated() {
    let made = made(
        vec![planned(plan()), applied()],
        Apps {
            updates: maps(&[]),
            fails: Some("no room on the disk"),
            ..Apps::default()
        },
    );
    let ended = made.install().unwrap();
    assert!(!ended.ok);
    assert_eq!(
        ended.why,
        "The system is updated. The apps aren't: no room on the disk."
    );
}

/// 2026-12-25 in UTC, `after` seconds from [`NOW`].
fn line(after: i64, said: &str) -> String {
    let at = jiff::Timestamp::from_second(NOW + after).unwrap();
    format!(
        "[{}] [ALPM] {said}\n",
        at.strftime("%Y-%m-%dT%H:%M:%S+0000")
    )
}

#[test]
fn a_restart_is_asked_for_only_where_the_computer_comes_up_again() {
    let hook = Beside {
        what: What::Hook {
            name: "90-mkinitcpio-install.hook".into(),
            about: "Updating linux initcpios...".into(),
        },
        said: Vec::new(),
        word: None,
    };
    let troubled = Applied {
        troubles: vec![hook],
        restart: vec!["linux".into()],
        ..Applied::default()
    };
    let answers = vec![planned(plan()), Ok(Answer::Applied(troubled))];
    let made = made(answers, Apps::default());
    let new = line(-2, "upgraded linux (1-1 -> 2-1)");
    made.log(&(new.clone() + &line(-1, "transaction completed")));
    assert_eq!(made.updates.state().anew, Anew::Computer);
    assert_eq!(made.updates.asks(), Some("skyarch-power restart"));
    let ended = made.install().unwrap();
    assert!(ended.ok && ended.why.contains("may not start"), "{ended:?}");
    let state = made.updates.state();
    assert_eq!((state.anew, made.updates.asks()), (Anew::Nothing, None));
    assert_eq!(state.ended.unwrap().why, ended.why);
    // They put it right in a terminal.
    made.log(&(new + &line(60, "transaction completed")));
    let state = made.updates.state();
    assert_eq!((state.anew, state.ended), (Anew::Computer, None));
}

#[test]
fn an_update_that_broke_off_is_told_until_it_is_put_right() {
    let mut failed = Failed::new("a disk is full");
    failed.broke_off = Some(Box::new(BrokeOff {
        done: vec!["linux".into()],
        not_done: vec!["skyarch-git".into()],
        ..BrokeOff::default()
    }));
    let made = made(
        vec![planned(plan()), Ok(Answer::Failed(failed))],
        Apps {
            updates: maps(&[]),
            ..Apps::default()
        },
    );
    let ended = made.install().unwrap();
    assert!(!ended.ok && ended.why.contains("broke off"), "{ended:?}");
    assert_eq!(made.updates.state().ended, Some(ended));
    assert_eq!(*lock(&made.apps.done), [Job::Updates]);
}

#[test]
fn a_new_reason_to_wait_is_shown_before_anything_is_installed() {
    let answers = vec![planned(plan()), planned(plan()), applied()];
    let mut made = made(answers, Apps::default());
    Arc::get_mut(&mut made.updates).unwrap().around.hold = "https://hold.example";
    let ended = made.install().unwrap();
    assert!(
        !ended.ok && ended.why.contains("reason to wait"),
        "{ended:?}"
    );
    assert_eq!(made.updates.state().hold.unwrap().why, "It breaks.");
    // The person may all the same.
    assert!(made.install().unwrap().ok);
}

#[test]
fn it_looks_once_a_day_and_seldom_on_battery() {
    let kept = |checked: i64, tried: i64| Kept {
        checked: Some(NOW - checked),
        tried: Some(NOW - tried),
        ..Kept::default()
    };
    assert!(due(NOW, &Kept::default(), true));
    assert!(!due(NOW, &kept(DAY - 1, DAY - 1), false));
    assert!(due(NOW, &kept(DAY, DAY), false));
    assert!(!due(NOW, &kept(DAY, DAY), true));
    assert!(due(NOW, &kept(3 * DAY, DAY), true));
    // One that failed is left alone for an hour.
    assert!(!due(NOW, &kept(2 * DAY, HOUR - 1), false));
    // The clock was wrong.
    assert!(due(NOW, &kept(-DAY, -DAY), false));

    let mut made = made(Vec::new(), Apps::default());
    assert!(made.updates.is_due());
    let around = &mut Arc::get_mut(&mut made.updates).unwrap().around;
    around.way = || Way::Metered;
    assert!(!made.updates.is_due());
    let around = &mut Arc::get_mut(&mut made.updates).unwrap().around;
    around.way = || Way::None;
    assert!(!made.updates.is_due());
    assert_eq!(made.look().problem, NO_NETWORK);
}

#[test]
fn only_one_thing_is_done_at_a_time() {
    let made = made(Vec::new(), Apps::default());
    made.updates.enter(true).unwrap();
    assert!(made.updates.check().is_err() && made.updates.update().is_err());
    assert!(!made.updates.over());
    made.updates.stop();
    assert!(made.updates.over());
}

#[test]
fn what_broke_off_in_a_terminal_is_told_instead_of_a_restart() {
    let made = made(Vec::new(), Apps::default());
    let begun = line(-9, "transaction started") + &line(-8, "upgraded linux (1-1 -> 2-1)");
    made.log(&begun);
    let state = made.updates.state();
    assert!(state.unfinished && state.anew == Anew::Nothing);
    let ended = state.ended.unwrap();
    assert!(
        !ended.ok && ended.why.contains("sudo pacman -Syu"),
        "{ended:?}"
    );
    // It goes on in fact.
    let lock = made.dir.path().join("var/lib/pacman/db.lck");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::File::create(&lock)
        .and_then(|file| {
            let at = std::time::UNIX_EPOCH + Duration::from_secs(NOW as u64 - 10);
            file.set_modified(at)
        })
        .unwrap();
    let state = made.updates.state();
    assert!(state.changing && !state.unfinished);
    assert_eq!((state.anew, state.ended), (Anew::Nothing, None));
    // All of it is there, but its hooks run still.
    made.log(&(begun + &line(-1, "transaction completed")));
    assert_eq!(made.updates.state().anew, Anew::Nothing);
    fs::remove_file(&lock).unwrap();
    let state = made.updates.state();
    assert_eq!((state.anew, state.changing), (Anew::Computer, false));
    assert!(state.anew_why.contains("kernel"), "{}", state.anew_why);
}

#[test]
fn the_end_of_another_programs_change_is_heard() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_owned();
    let (tell, told) = std::sync::mpsc::channel();
    let hears = thread::spawn(move || each_lock(&folder, || tell.send(()).is_ok()));
    // Until it listens, and then for each beginning and end.
    let lock = dir.path().join("db.lck");
    while told.recv_timeout(Duration::from_millis(50)).is_err() {
        fs::write(&lock, "").unwrap();
        fs::remove_file(&lock).unwrap();
    }
    while told.recv_timeout(Duration::from_millis(200)).is_ok() {}
    fs::write(dir.path().join("other"), "").unwrap();
    assert!(told.recv_timeout(Duration::from_millis(200)).is_err());
    fs::write(&lock, "").unwrap();
    fs::remove_file(&lock).unwrap();
    for _ in 0..2 {
        told.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    drop(told);
    fs::write(&lock, "").unwrap();
    hears.join().unwrap().unwrap();
}

#[test]
fn it_is_known_who_asked_for_the_last_look() {
    let made = made(vec![planned(plan()), planned(plan())], Apps::default());
    assert!(!made.look().asked);
    made.updates.check().unwrap();
    while made.updates.state().busy.is_some() {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(made.updates.state().asked);
}
