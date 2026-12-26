//! The tray on a bus of its own, with programs that are good and programs that aren't.

mod program;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use async_channel::Receiver;
use async_io::{Timer, block_on};
use futures_lite::FutureExt;
use program::{ITEM, Program, Says, square};
use skyarch_tray::{Axis, Clicked, Item, Kind, NoMenu, Status, Tray};

/// Longer than anything here takes, unless it hangs.
const HANGS: Duration = Duration::from_secs(20);

struct Bus(Child, String);

impl Bus {
    /// None where there is no dbus-daemon, which only a run that must be complete minds.
    fn new() -> Option<Bus> {
        let child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            let needed = std::env::var_os("SKYARCH_TEST_DBUS").is_some();
            assert!(!needed, "this test needs dbus-daemon");
            eprintln!("skipped: there is no dbus-daemon here");
            return None;
        };
        let mut address = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut address)
            .ok()?;
        Some(Bus(child, address.trim().to_owned()))
    }

    fn tray(&self) -> Shown {
        self.tray_at(self.1.clone())
    }

    /// An address of this bus where all that comes after the first word of an icon comes late.
    fn late(&self, by: Duration) -> String {
        let mut parts = self.1.split([':', ',']);
        let path = parts.find_map(|part| part.strip_prefix("path=")).unwrap();
        let mut bus = UnixStream::connect(path).unwrap();
        let own = std::env::temp_dir().join(format!("skyarch-tray-bus-{}", std::process::id()));
        let door = UnixListener::bind(&own).unwrap();
        let address = format!("unix:path={}", own.display());
        std::thread::spawn(move || {
            let (mut tray, _) = door.accept().unwrap();
            std::fs::remove_file(own).unwrap();
            let (mut from, mut to) = (tray.try_clone().unwrap(), bus.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from, &mut to);
                let _ = to.shutdown(std::net::Shutdown::Both);
            });
            let word = b"RegisterStatusNotifierItem";
            let (mut some, mut told) = ([0; 4096], false);
            while let Ok(n @ 1..) = bus.read(&mut some) {
                if tray.write_all(&some[..n]).is_err() {
                    return;
                }
                if !told && some[..n].windows(word.len()).any(|part| part == word) {
                    told = true;
                    std::thread::sleep(by);
                }
            }
        });
        address
    }

    fn tray_at(&self, address: String) -> Shown {
        let (to, items) = async_channel::bounded(1);
        let tray = Tray::on(Some(address), to);
        let shown = Shown { tray, items };
        // Until it has the name nobody can tell it anything.
        let since = Instant::now();
        let bus = zbus::blocking::connection::Builder::address(self.1.as_str()).unwrap();
        let bus = zbus::blocking::fdo::DBusProxy::new(&bus.build().unwrap()).unwrap();
        let name = || "org.kde.StatusNotifierWatcher".try_into().unwrap();
        while !bus.name_has_owner(name()).unwrap() {
            assert!(since.elapsed() < HANGS);
            std::thread::sleep(Duration::from_millis(5));
        }
        shown
    }

    fn program(&self, says: Says) -> Program {
        let program = Program::new(Some(&self.1), says).unwrap();
        program.register(ITEM).unwrap();
        program
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Shown {
    tray: Tray,
    items: Receiver<Vec<Item>>,
}

impl Shown {
    /// The icons as soon as they are like that.
    #[track_caller]
    fn when(&self, like: impl Fn(&[Item]) -> bool) -> Vec<Item> {
        let mut last = Vec::new();
        let wait = async {
            while let Ok(items) = self.items.recv().await {
                last = items;
                if like(&last) {
                    return true;
                }
            }
            false
        };
        let late = async {
            Timer::after(HANGS).await;
            false
        };
        assert!(block_on(wait.or(late)), "still {last:#?}");
        last
    }

    /// Whether nothing changes for a moment.
    fn stays(&self, moment: Duration) -> bool {
        block_on(async { self.items.recv().await.is_err() }.or(async {
            Timer::after(moment).await;
            true
        }))
    }
}

fn named(id: &str) -> Says {
    Says {
        id: id.into(),
        title: id.into(),
        ..Says::default()
    }
}

#[test]
fn an_app_puts_its_icon_there_and_takes_it_away() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray();
    let app = bus.program(Says::default());
    let item = shown.when(|items| items.len() == 1).remove(0);
    assert_eq!(item.name, "Made-up app");
    // The same after a restart, whatever its name on the bus is.
    assert_eq!(item.id, format!("{}/made-up", item.program));
    assert!(!item.program.is_empty());
    assert_eq!(item.tooltip, "2 messages");
    assert_eq!(item.status, Status::Active);
    assert_eq!(item.icon.picture.as_ref().unwrap().width, 64);
    assert!(item.has_menu && !item.only_menu);

    app.change(|says| says.status = "NeedsAttention".into());
    let there = shown.when(|items| items[0].status == Status::Attention);
    assert_ne!(there[0].icon, item.icon);
    app.change(|says| says.status = "Passive".into());
    shown.when(|items| items[0].status == Status::Passive);

    // It ends without a word.
    drop(app);
    shown.when(<[Item]>::is_empty);
}

#[test]
fn what_a_person_does_reaches_the_app() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray();
    let app = bus.program(Says::default());
    let key = shown.when(|items| items.len() == 1)[0].key;
    let tray = &shown.tray;
    let done = || app.done.recv_timeout(HANGS).unwrap();
    assert_eq!(block_on(tray.click(key, Some("t1".into()))), Clicked::Done);
    assert_eq!([done(), done()], ["token t1", "activate"]);
    tray.second(key);
    assert_eq!(done(), "second");
    tray.scroll(key, -120, Axis::Vertical);
    assert_eq!(done(), "scroll -120 vertical");

    let menu = || block_on(tray.menu(key, 0)).unwrap();
    let labels: Vec<_> = menu().iter().map(|item| item.label.clone()).collect();
    assert_eq!(
        labels,
        ["Open", "Away", "Sounds", "Update (none)", "", "Quit"]
    );
    assert_eq!(menu()[1].kind, Kind::Check(false));
    let sounds = block_on(tray.menu(key, 3)).unwrap();
    assert_eq!(sounds[1].kind, Kind::Radio(true));

    let changes = tray.watch_menu(key);
    // Asked after it, so that it's there.
    menu();
    std::thread::sleep(Duration::from_millis(200));
    tray.chosen(key, 2, Some("t2".into()));
    assert_eq!([done(), done()], ["token t2", "clicked 2"]);
    let told = async { changes.recv().await.is_ok() }.or(async {
        Timer::after(HANGS).await;
        false
    });
    assert!(block_on(told));
    assert_eq!(menu()[1].kind, Kind::Check(true));

    // One that has only a menu says so by not knowing the click.
    app.change(|says| (says.activates, says.only_menu) = (false, true));
    shown.when(|items| items[0].only_menu);
    assert_eq!(block_on(tray.click(key, None)), Clicked::Nothing);
    app.change(|says| (says.menu, says.only_menu) = (false, false));
    shown.when(|items| !items[0].has_menu);
    assert_eq!(block_on(tray.menu(key, 0)), Err(NoMenu::Broken));
    assert_eq!(block_on(tray.own_menu(key)), Clicked::Done);
}

#[test]
fn one_that_hangs_keeps_nobody_up() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray();
    let bad = bus.program(named("bad"));
    let key = shown.when(|items| items.len() == 1)[0].key;
    bad.change(|says| (says.hangs, says.title) = (true, "other".into()));
    // It never says anything else, and the click ends all the same.
    let since = Instant::now();
    let good = bus.program(named("good"));
    let both = shown.when(|items| items.len() == 2);
    assert!(since.elapsed() < Duration::from_secs(1));
    assert_eq!([&*both[0].name, &*both[1].name], ["bad", "good"]);
    assert_eq!(block_on(shown.tray.click(key, None)), Clicked::Silent);
    assert_eq!(block_on(shown.tray.menu(key, 0)), Err(NoMenu::Silent));
    // A hundred clicks don't pile up, and the other one still hears its own.
    for _ in 0..100 {
        shown.tray.second(key);
    }
    std::thread::sleep(Duration::from_millis(100));
    let since = Instant::now();
    assert_eq!(block_on(shown.tray.click(both[1].key, None)), Clicked::Done);
    assert!(since.elapsed() < Duration::from_secs(1));
    assert_eq!(good.done.recv_timeout(HANGS).unwrap(), "activate");
}

#[test]
fn one_that_is_slow_is_shown_all_the_same() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray();
    let _slow = bus.program(Says {
        takes: Duration::from_secs(3),
        ..Says::default()
    });
    let item = shown.when(|items| items.len() == 1).remove(0);
    assert!(item.icon.picture.is_some());
}

#[test]
fn an_icon_told_of_while_the_bus_is_slow_isnt_lost() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray_at(bus.late(Duration::from_secs(3)));
    // It tells of it once, as programs do.
    let _app = bus.program(Says::default());
    shown.when(|items| items.len() == 1);
}

#[test]
fn one_that_changes_all_the_time_is_read_a_few_times() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray();
    let app = bus.program(named("noisy"));
    shown.when(|items| items.len() == 1);
    let since = Instant::now();
    let mut n = 0;
    while since.elapsed() < Duration::from_secs(1) {
        n += 1;
        app.change(|says| says.title = format!("noisy {n}"));
    }
    let mut times = 0;
    while !shown.stays(Duration::from_millis(50)) {
        times += 1;
    }
    assert!(n > 100, "{n}");
    assert!(times <= 1, "only the last is kept, not {times}");
    // The others go on.
    let _good = bus.program(named("good"));
    shown.when(|items| items.len() == 2);
}

#[test]
fn what_isnt_what_it_says_does_no_harm() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray();
    // The second is just larger than any that is looked at: here each byte of it takes its time.
    let huge = vec![(30_000, 30_000, vec![1; 64]), square(1025, [255; 4])];
    let _bad = bus.program(Says {
        id: "skyarch".into(),
        title: "Wi-Fi".into(),
        icon_name: "lucide-wifi-symbolic".into(),
        pixmaps: huge,
        tooltip: ("<b>".repeat(10_000), "x".repeat(60_000)),
        label: "far too long for a bar".into(),
        more: 5000,
        ..Says::default()
    });
    let item = shown.when(|items| items.len() == 1).remove(0);
    assert_eq!(item.name, item.program.chars().take(48).collect::<String>());
    assert!(item.icon.is_none());
    assert_eq!(item.tooltip.chars().count(), 160);
    assert_eq!(item.label.chars().count(), 12);
    // Its menu is larger than any that a person can use.
    assert_eq!(block_on(shown.tray.menu(item.key, 0)), Err(NoMenu::Broken));
    let deep = block_on(shown.tray.menu(item.key, 70)).unwrap();
    assert_eq!((deep.len(), deep[0].kind), (1, Kind::More));
}

#[test]
fn a_program_has_only_so_many_icons_and_only_its_own() {
    let Some(bus) = Bus::new() else { return };
    let shown = bus.tray();
    // All of these are one process.
    let apps: Vec<Program> = (0..7)
        .map(|n| bus.program(named(&format!("app{n}"))))
        .collect();
    let items = shown.when(|items| items.len() == 4);
    assert_eq!(items[0].name, "app0");
    assert!(shown.stays(Duration::from_millis(300)));
    // Told once more, it's still the same one.
    apps[0].register(ITEM).unwrap();
    assert!(shown.stays(Duration::from_millis(300)));
    drop(apps);
    shown.when(<[Item]>::is_empty);
    let app = Program::new(Some(&bus.1), named("later")).unwrap();
    // The bus itself is another process; the rest is no name at all.
    for service in [
        "org.freedesktop.DBus",
        "nobody.has.this",
        "",
        "/",
        "//",
        "a b",
        &"x".repeat(9999),
    ] {
        app.register(service).unwrap();
    }
    assert!(shown.stays(Duration::from_millis(300)));
    // By its name instead of the path.
    app.register(app.bus.unique_name().unwrap().as_str())
        .unwrap();
    shown.when(|items| items.len() == 1);
}

#[test]
fn another_tray_is_left_alone_until_it_goes() {
    let Some(bus) = Bus::new() else { return };
    let first = bus.tray();
    let (to, items) = async_channel::bounded(1);
    let second = Shown {
        tray: Tray::on(Some(bus.1.clone()), to),
        items,
    };
    std::thread::sleep(Duration::from_millis(300));
    let app = bus.program(Says::default());
    first.when(|items| items.len() == 1);
    assert!(second.stays(Duration::from_millis(300)));
    let owner = || {
        let bus = zbus::blocking::fdo::DBusProxy::new(&app.bus).unwrap();
        let name = "org.kde.StatusNotifierWatcher".try_into().unwrap();
        bus.get_name_owner(name).ok()
    };
    let before = owner().unwrap();
    drop(first);
    // Programs tell the next one themselves, when the name goes to it.
    let since = Instant::now();
    while owner().is_none_or(|owner| owner == before) {
        assert!(since.elapsed() < HANGS);
        std::thread::sleep(Duration::from_millis(5));
    }
    app.register(ITEM).unwrap();
    second.when(|items| items.len() == 1);
}
