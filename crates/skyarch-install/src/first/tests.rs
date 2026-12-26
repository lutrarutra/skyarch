//! The account is made in a folder, by shell scripts in the place of the system's programs: nothing here knows
//! this computer's.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

const PASSWORD: &str = "correct \"horse\" ä";

/// What each program does to the folder, `$R`. `$0` with `.fails` beside it fails that often, after half of its work.
const TOOLS: [(&str, &str); 7] = [
    ("localectl", ""),
    ("timedatectl", ""),
    ("hostnamectl", ""),
    ("locale-gen", ""),
    (
        "useradd",
        r#"for name; do :; done
grep -q "^$name:" $R/etc/passwd && { echo "user '$name' already exists" >&2; exit 9; }
echo "$name:x:1000:1000::/home/$name:/usr/bin/bash" >> $R/etc/passwd
half
echo "$name:!:20000::::::" >> $R/etc/shadow
echo "$name:x:1000:" >> $R/etc/group
mkdir $R/home/$name"#,
    ),
    (
        "chpasswd",
        r#"IFS=: read -r name hash
half
sed -i "s|^$name:!:|$name:$hash:|" $R/etc/shadow"#,
    ),
    (
        "userdel",
        r#"for name; do :; done
sed -i "/^$name:/d" $R/etc/passwd $R/etc/shadow $R/etc/group
rm -rf $R/home/$name"#,
    ),
];

struct Computer {
    folder: PathBuf,
    place: Place,
}

impl Computer {
    /// As the image is: nobody has an account.
    fn new() -> Computer {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!(
            "skyarch-first-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&folder);
        for inside in [
            "root/etc/skyarch",
            "root/etc/sudoers.d",
            "root/home",
            "tools",
        ] {
            fs::create_dir_all(folder.join(inside)).unwrap();
        }
        let place = Place {
            root: folder.join("root"),
            tools: folder.join("tools"),
        };
        let computer = Computer { folder, place };
        computer.put("etc/skyarch/first-start", "");
        computer.put(
            "etc/passwd",
            "root:x:0:0::/root:/bin/sh\ngreeter:x:960:960::/:/bin/sh\nnobody:x:65534:65534::/:/bin/false\n",
        );
        computer.put("etc/shadow", "root:*:20000::::::\n");
        computer.put("etc/group", "root:x:0:\nwheel:x:998:\ngreeter:x:960:\n");
        computer.put(
            "etc/locale.gen",
            "# a list\n#de_DE.UTF-8 UTF-8  \n#en_GB.UTF-8 UTF-8  \n",
        );
        for (name, does) in TOOLS {
            let script = format!(
                "#!/bin/sh\nR='{}'\necho \"{name} $*\" >> '{}'\n\
                 half() {{ [ ! -e \"$0.fails\" ] || {{ rm \"$0.fails\"; echo \"made up\" >&2; exit 1; }}; }}\n\
                 {does}\nhalf\n",
                computer.place.root.display(),
                computer.folder.join("asked").display(),
            );
            let file = computer.place.tools.join(name);
            fs::write(&file, script).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        computer
    }

    fn put(&self, path: &str, text: &str) {
        fs::write(self.place.at(path), text).unwrap();
    }

    /// The program does half of its work and fails, once.
    fn breaks(&self, tool: &str) {
        fs::write(self.place.tools.join(format!("{tool}.fails")), "").unwrap();
    }

    fn asked(&self) -> String {
        fs::read_to_string(self.folder.join("asked")).unwrap_or_default()
    }

    fn make(&self, user: &str) -> Result<(), String> {
        self.place.make(&answers(user), PASSWORD)
    }

    fn is_complete(&self, user: &str) {
        let place = &self.place;
        let accounts = place.read("etc/passwd");
        assert_eq!(answers::people(&accounts).collect::<Vec<_>>(), [user]);
        assert!(place.has_password(user));
        assert!(place.at(&format!("home/{user}")).is_dir());
        assert!(!place.at(ASKED).exists() && !place.at(NOTE).exists());
        assert_eq!(place.recover(), Ok(false), "nobody is asked again");
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn answers(user: &str) -> Answers {
    Answers {
        user: user.into(),
        host: "skyarch".into(),
        locale: "en_GB.UTF-8".into(),
        keyboard: Keyboard {
            layout: "us,gr".into(),
            variant: ",simple".into(),
        },
        timezone: "Europe/London".into(),
    }
}

/// Every file below `folder` that has `text` in it.
fn found(folder: &Path, text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(self::found(&path, text));
        } else if String::from_utf8_lossy(&fs::read(&path).unwrap()).contains(text) {
            found.push(path);
        }
    }
    found
}

#[test]
fn an_account_is_made_as_the_other_ways_make_it() {
    let computer = Computer::new();
    assert_eq!(computer.place.recover(), Ok(true));
    computer.make("ada").unwrap();
    computer.is_complete("ada");
    assert_eq!(
        computer.asked().lines().collect::<Vec<_>>(),
        [
            "localectl set-x11-keymap us,gr  ,simple grp:alt_shift_toggle",
            "hostnamectl set-hostname skyarch",
            "timedatectl set-timezone Europe/London",
            "timedatectl set-ntp true",
            "locale-gen ",
            "localectl set-locale LANG=en_GB.UTF-8",
            "useradd --create-home --groups wheel ada",
            "chpasswd --encrypted",
        ]
    );
    assert_eq!(
        computer.place.read("etc/locale.gen"),
        "# a list\n#de_DE.UTF-8 UTF-8  \nen_GB.UTF-8 UTF-8  \n"
    );
    let rule = computer.place.at(SUDOERS);
    assert_eq!(
        fs::read_to_string(&rule).unwrap(),
        "%wheel ALL=(ALL:ALL) ALL\n"
    );
    let mode = fs::metadata(rule).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o440);
    // Neither in what the programs were told nor in any file.
    assert_eq!(found(&computer.folder, "horse"), [] as [PathBuf; 0]);
    // The hash is where it belongs, and nowhere else.
    assert_eq!(
        found(&computer.folder, "$y$"),
        [computer.place.at("etc/shadow")]
    );
}

#[test]
fn it_goes_on_wherever_it_was_broken_off() {
    for tool in ["localectl", "useradd", "chpasswd"] {
        // The same name again, or another one.
        for next in ["ada", "bob"] {
            let computer = Computer::new();
            computer.breaks(tool);
            let why = computer.make("ada").unwrap_err();
            assert!(why.contains(tool) && why.contains("made up"), "{why}");
            // The computer starts again, with what was held then.
            computer.put("etc/passwd.lock", "123");
            assert_eq!(computer.place.recover(), Ok(true), "{tool}");
            assert_eq!(
                computer.place.at("etc/passwd.lock").exists(),
                tool == "localectl"
            );
            computer.make(next).unwrap();
            computer.is_complete(next);
        }
    }
}

#[test]
fn switched_off_right_after_the_password_it_is_complete() {
    let computer = Computer::new();
    computer.make("ada").unwrap();
    computer.put(ASKED, "");
    computer.put(NOTE, "ada\n");
    assert_eq!(computer.place.recover(), Ok(false));
    computer.is_complete("ada");
}

#[test]
fn what_isnt_needed_for_an_account_doesnt_stop_it() {
    for tool in ["timedatectl", "hostnamectl", "locale-gen"] {
        let computer = Computer::new();
        computer.breaks(tool);
        computer.make("ada").unwrap();
        computer.is_complete("ada");
    }
}

#[test]
fn it_does_nothing_where_it_wasnt_asked_or_somebody_has_an_account() {
    let unasked = Computer::new();
    fs::remove_file(unasked.place.at(ASKED)).unwrap();
    let mut others = vec![unasked];
    for (note, shadow) in [
        ("", "eve:$y$x:1::::::\n"),
        // Closed, or without a password: somebody's all the same.
        ("", "eve:!:1::::::\n"),
        ("", ""),
        ("ada\n", "eve:!:1::::::\n"),
        ("eve\n", "eve:$y$x:1::::::\n"),
        ("../eve\n", "eve:!:1::::::\n"),
    ] {
        let computer = Computer::new();
        let accounts = computer.place.read("etc/passwd");
        computer.put(
            "etc/passwd",
            &format!("{accounts}eve:x:1000:1000::/home/eve:/bin/sh\n"),
        );
        computer.put("etc/shadow", shadow);
        if !note.is_empty() {
            computer.put(NOTE, note);
        }
        others.push(computer);
    }
    for computer in others {
        let before = computer.place.read("etc/passwd");
        assert!(computer.make("ada").is_err());
        assert_eq!(computer.place.recover(), Ok(false));
        assert_eq!(computer.asked(), "", "no program was started");
        assert_eq!(computer.place.read("etc/passwd"), before);
    }
}

#[test]
fn the_window_hears_which_page_is_wrong_and_can_ask_again() {
    let computer = Computer::new();
    let socket = computer.folder.join("socket");
    let listener = UnixListener::bind(&socket).unwrap();
    let made = Cell::new(0);
    std::thread::scope(|scope| {
        type Change<'a> = &'a dyn Fn(&mut Answers);
        let asks = scope.spawn(|| {
            let ask = |change: Change, password: &str| {
                let mut answers = answers("ada");
                change(&mut answers);
                text::send(&socket, &answers, password).unwrap()
            };
            let wrong: [(&str, Change); 10] = [
                ("locale", (&|a: &mut Answers| a.locale = "xx".into())),
                ("locale", &|a: &mut Answers| {
                    a.keyboard.layout = "--help".into()
                }),
                ("timezone", &|a: &mut Answers| {
                    a.timezone = "../../etc/passwd".into()
                }),
                ("timezone", &|a: &mut Answers| a.timezone = "--help".into()),
                ("user", &|a: &mut Answers| a.user = "root".into()),
                ("user", &|a: &mut Answers| a.user = "greeter".into()),
                ("user", &|a: &mut Answers| a.user = "wheel".into()),
                ("user", &|a: &mut Answers| a.user = "--help".into()),
                ("user", &|a: &mut Answers| a.user = "a:b".into()),
                ("user", &|a: &mut Answers| a.host = "a b".into()),
            ];
            for (page, change) in wrong {
                let reply = ask(change, PASSWORD);
                assert_eq!(
                    (reply.made, reply.page.as_str()),
                    (false, page),
                    "{reply:?}"
                );
                assert!(!reply.why.is_empty());
            }
            for password in ["", "a\nb"] {
                assert_eq!(ask(&|_| {}, password).page, "user");
            }
            // Something else than answers, and nothing at all.
            for bytes in [&b"{\"user\": \"ada\"}\n{}"[..], b"", &[b' '; LONGEST + 1]] {
                let mut stream = UnixStream::connect(&socket).unwrap();
                let _ = stream.write_all(bytes);
                let _ = stream.shutdown(std::net::Shutdown::Write);
                let mut said = String::new();
                let _ = stream.read_to_string(&mut said);
                assert!(!said.contains("true"), "{said}");
            }
            assert_eq!(ask(&|_| {}, PASSWORD), Reply::made());
        });
        serve(&listener, &computer.place.at("etc"), |answers, password| {
            assert_eq!((answers.user.as_str(), password), ("ada", PASSWORD));
            made.set(made.get() + 1);
            Ok(())
        });
        asks.join().unwrap();
    });
    assert_eq!(made.get(), 1);
}

#[test]
fn a_language_is_switched_on_once() {
    let list = "#hi_IN UTF-8  \n#hi_IN.x UTF-8\nde_DE.UTF-8 UTF-8\n";
    assert_eq!(
        with_language(list, "hi_IN").unwrap(),
        "hi_IN UTF-8  \n#hi_IN.x UTF-8\nde_DE.UTF-8 UTF-8\n"
    );
    assert_eq!(with_language(list, "de_DE.UTF-8"), None);
    assert_eq!(
        with_language("", "fr_FR.UTF-8").unwrap(),
        "fr_FR.UTF-8 UTF-8\n"
    );
}

#[test]
fn the_login_screens_group_is_found() {
    let list = "root:x:0:\ngreeter:x:960:\n";
    assert_eq!(group_number(list, "greeter"), Some(960));
    assert_eq!(group_number(list, "greet"), None);
}

/// The unit starts it for the same file, and before the login screen.
#[test]
fn the_unit_goes_by_the_same_file() {
    let unit = include_str!("../../../../config/systemd/skyarch-first-start.service");
    assert!(unit.contains(&format!("\nConditionPathExists=/{ASKED}\n")));
    assert!(unit.contains("\nBefore=greetd.service\n"));
    let folder = SOCKET
        .strip_prefix("/run/")
        .unwrap()
        .strip_suffix("/socket")
        .unwrap();
    assert!(unit.contains(&format!("\nRuntimeDirectory={folder}\n")));
    let login = include_str!("../../../../config/login/login");
    assert!(login.contains(SOCKET));
}
