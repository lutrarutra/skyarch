//! The clock, the time zone, and the language and formats of the system, through systemd's
//! timedated and localed, which keep them in `/etc` and ask polkit first. And the keyboard outside
//! the session: at the login screen and in the console.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use async_channel::Receiver;
use zbus::blocking::Connection;

use crate::Error;
use crate::bus::{self, Of, Properties, ask, proxy, value};
use crate::desktop;

const TIME: &str = "org.freedesktop.timedate1";
const TIME_PATH: &str = "/org/freedesktop/timedate1";
const LOCALE: &str = "org.freedesktop.locale1";
const LOCALE_PATH: &str = "/org/freedesktop/locale1";

/// How the system is set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Region {
    /// `Europe/London`.
    pub zone: String,
    /// Whether the clock is set from the network.
    pub automatic: bool,
    /// Whether it can be: a time service is installed.
    pub can_be_automatic: bool,
    /// `en_GB.UTF-8`; empty when it isn't set.
    pub language: String,
    /// Whose dates, numbers and paper: the language's unless it's set apart.
    pub formats: String,
    /// Everything localed has, as `LANG=en_GB.UTF-8`: what isn't changed goes back as it was.
    locale: Vec<String>,
}

/// What of a locale is about formats, not words.
const FORMATS: [&str; 5] = [
    "LC_NUMERIC",
    "LC_TIME",
    "LC_MONETARY",
    "LC_PAPER",
    "LC_MEASUREMENT",
];

impl Region {
    fn locale(&self, name: &str) -> Option<&str> {
        self.locale.iter().find_map(|one| {
            let (key, value) = one.split_once('=')?;
            (key == name).then_some(value)
        })
    }

    /// What to give localed for this language and these formats.
    fn with(&self, language: &str, formats: &str) -> Vec<String> {
        // LANGUAGE would go on naming the language before.
        let ours = |key: &str| key == "LANG" || key == "LANGUAGE" || FORMATS.contains(&key);
        let mut locale: Vec<String> = self
            .locale
            .iter()
            .filter(|one| !one.split_once('=').is_some_and(|(key, _)| ours(key)))
            .cloned()
            .collect();
        let named = if language.is_empty() {
            "C.UTF-8"
        } else {
            language
        };
        locale.push(format!("LANG={named}"));
        if formats != language {
            locale.extend(FORMATS.iter().map(|key| format!("{key}={formats}")));
        }
        locale
    }
}

/// The keyboard where nobody is logged in: localed's.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LoginKeyboard {
    /// As xkb names it, for a graphical login screen; all of it is empty where only the console's
    /// is set.
    pub xkb: desktop::Keyboard,
    /// The console's own name of it, `de-latin1`; empty for the US one. A login screen in the
    /// console has it (skyarch's), and so has a disk's password prompt.
    pub console: String,
}

impl LoginKeyboard {
    /// The console's, by its name.
    pub fn console(&self) -> &str {
        match self.console.as_str() {
            "" => "us",
            console => console,
        }
    }

    /// Whether `keyboard` is set there as far as it can be; the console may not have it.
    pub fn is_set(&self, keyboard: &desktop::Keyboard) -> bool {
        self.xkb.layout == keyboard.layout && self.xkb.variant == keyboard.variant
    }
}

/// The console's keyboards. It has fewer than xkb, under names of their own.
#[derive(Debug, Clone, Default)]
pub struct Consoles {
    /// The console's name, and which layout and variant of xkb's it is.
    rows: Vec<(String, String, String)>,
    /// Folders with keyboards made from xkb's, which some systems have.
    made: Vec<PathBuf>,
}

impl Consoles {
    /// As localed finds them.
    pub fn read() -> Consoles {
        let map = fs::read_to_string("/usr/share/systemd/kbd-model-map").unwrap_or_default();
        let folders = [
            "/usr/share/keymaps",
            "/usr/share/kbd/keymaps",
            "/usr/lib/kbd/keymaps",
        ];
        Consoles {
            made: folders.map(|folder| Path::new(folder).join("xkb")).into(),
            ..Consoles::of(&map)
        }
    }

    /// From systemd's table: the console's name, then xkb's layout, model, variant and options.
    fn of(map: &str) -> Consoles {
        let rows = map.lines().filter(|line| !line.starts_with('#'));
        let rows = rows.filter_map(|line| {
            let mut words = line.split_whitespace();
            let (console, layout) = (words.next()?, words.next()?);
            let variant = words.nth(1)?;
            let variant = if variant == "-" { "" } else { variant };
            Some((console.into(), layout.into(), variant.into()))
        });
        Consoles {
            rows: rows.collect(),
            made: Vec::new(),
        }
    }

    /// How the login screen's keyboard compares with `keyboard`.
    pub fn compare(&self, login: &LoginKeyboard, keyboard: &desktop::Keyboard) -> AtLogin {
        match (login.is_set(keyboard), self.fits(login.console(), keyboard)) {
            (true, true) => AtLogin::Same,
            // Set, and localed took what it found most like it.
            (true, false) => AtLogin::Similar {
                y_and_z: self.swaps_y_and_z(login.console(), keyboard),
            },
            (false, _) => AtLogin::Another {
                has: self.have(keyboard),
            },
        }
    }

    /// Whether the console's keyboard of this name types what `keyboard` does. Of several layouts it
    /// is the first, which is the one in use after logging in.
    fn fits(&self, console: &str, keyboard: &desktop::Keyboard) -> bool {
        let mut rows = self
            .rows
            .iter()
            .filter(|(name, ..)| name == console)
            .peekable();
        if rows.peek().is_none() {
            // Not in the table: one made from xkb's has its name.
            return console == made_name(first(&keyboard.layout), first(&keyboard.variant));
        }
        rows.any(|(_, layout, variant)| is(layout, variant, keyboard))
    }

    /// Whether the console has a keyboard like it.
    fn have(&self, keyboard: &desktop::Keyboard) -> bool {
        let made = made_name(first(&keyboard.layout), first(&keyboard.variant));
        self.rows
            .iter()
            .any(|(_, layout, variant)| is(layout, variant, keyboard))
            || self
                .made
                .iter()
                .any(|folder| folder.join(format!("{made}.map.gz")).exists())
    }

    /// Whether the console's keyboard of this name is of the same language, but has y and z the other
    /// way round: of the Czech ones the console finds only one where they are as on a US keyboard.
    fn swaps_y_and_z(&self, console: &str, keyboard: &desktop::Keyboard) -> bool {
        let layout = first(&keyboard.layout);
        let Some(german) = like_german(layout, first(&keyboard.variant)) else {
            return false;
        };
        self.rows
            .iter()
            .filter(|(name, l, _)| name == console && first(l) == layout)
            .any(|(_, l, v)| like_german(first(l), first(v)) == Some(!german))
    }
}

/// How the keyboard at the login screen and in the console compares with the one here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtLogin {
    Same,
    /// It's set as here, but the console has only a similar one; `y_and_z` says that these two are
    /// the other way round there. Setting it again changes nothing.
    Similar {
        y_and_z: bool,
    },
    /// It's set otherwise; `has` says whether the console has this one.
    Another {
        has: bool,
    },
}

/// Whether the table's `layout` and `variant` are what `keyboard` begins with. `ru,us` is also
/// `us,ru`: a console's keyboard has both, whichever is named first.
fn is(layout: &str, variant: &str, keyboard: &desktop::Keyboard) -> bool {
    let turned = |list: &str| match list.split_once(',') {
        Some((one, other)) if !other.contains(',') => format!("{other},{one}"),
        _ => list.to_owned(),
    };
    let none = |variant: &str| variant.trim_matches(',').is_empty();
    let same =
        first(layout) == first(&keyboard.layout) && first(variant) == first(&keyboard.variant);
    let variants = (none(variant) && none(&keyboard.variant))
        || (!none(variant) && turned(variant) == keyboard.variant);
    same || (layout.contains(',') && turned(layout) == keyboard.layout && variants)
}

/// Whether z is where a US keyboard has y; none where that isn't known.
fn like_german(layout: &str, variant: &str) -> Option<bool> {
    match (layout, variant) {
        (_, variant) if variant.contains("qwerty") => Some(false),
        (_, variant) if variant.contains("qwertz") => Some(true),
        ("cz" | "sk" | "hu" | "de" | "at" | "ch" | "si" | "hr", "" | "bksl" | "winkeys") => {
            Some(true)
        }
        ("pl", "") => Some(false),
        _ => None,
    }
}

/// The first of what xkb separates by commas.
fn first(list: &str) -> &str {
    list.split(',').next().unwrap_or_default()
}

fn made_name(layout: &str, variant: &str) -> String {
    match variant {
        "" => layout.to_owned(),
        variant => format!("{layout}-{variant}"),
    }
}

/// timedated and localed.
#[derive(Debug, Clone)]
pub struct Manager {
    bus: Connection,
}

impl Manager {
    pub fn new(bus: Connection) -> Manager {
        Manager { bus }
    }

    /// Over the system bus.
    pub fn system() -> Result<Manager, Error> {
        Ok(Manager::new(Connection::system()?))
    }

    pub fn read(&self) -> Result<Region, Error> {
        let all = |service, path| -> Result<Properties, Error> {
            proxy(&self.bus, service, path, "org.freedesktop.DBus.Properties")
                .and_then(|object| bus::get(&object, "GetAll", &(service,)))
                .map_err(|error| Error::of(error, "systemd's time and locale service"))
        };
        let time = all(TIME, TIME_PATH)?;
        let locale = all(LOCALE, LOCALE_PATH)?;
        let mut region = Region {
            zone: value(&time, "Timezone").unwrap_or_default(),
            automatic: value(&time, "NTP").unwrap_or(false),
            can_be_automatic: value(&time, "CanNTP").unwrap_or(false),
            locale: value(&locale, "Locale").unwrap_or_default(),
            ..Region::default()
        };
        region.language = region.locale("LANG").unwrap_or_default().to_owned();
        let formats = region.locale("LC_TIME").unwrap_or(&region.language);
        region.formats = formats.to_owned();
        Ok(region)
    }

    /// [`read`](Self::read), now and after every change, until what it gave is dropped.
    pub fn watch(&self) -> Receiver<Result<Region, Error>> {
        let manager = self.clone();
        let sources = &[Of::OnDemand(TIME), Of::OnDemand(LOCALE)];
        bus::watch(&self.bus, sources, move || manager.read())
    }

    pub fn set_zone(&self, zone: &str) -> Result<(), Error> {
        self.time("SetTimezone", &(zone, true))
    }

    /// Whether the network says what time it is.
    pub fn set_automatic(&self, on: bool) -> Result<(), Error> {
        self.time("SetNTP", &(on, true))
    }

    /// Sets the clock; it can't be while it's set from the network.
    pub fn set_time(&self, time: SystemTime) -> Result<(), Error> {
        let since = time.duration_since(SystemTime::UNIX_EPOCH).ok();
        let micros = since.and_then(|since| i64::try_from(since.as_micros()).ok());
        let micros = micros.ok_or_else(|| Error::Failed("There is no such time.".into()))?;
        self.time("SetTime", &(micros, false, true))
    }

    /// Sets the language, and whose formats go with it. Programs have it from the next login on.
    pub fn set_language(&self, now: &Region, language: &str, formats: &str) -> Result<(), Error> {
        let locale = now.with(language, formats);
        proxy(&self.bus, LOCALE, LOCALE_PATH, LOCALE)
            .and_then(|service| ask(&service, "SetLocale", &(locale, true)))
            .map_err(|error| Error::of(error, "systemd-localed"))
    }

    pub fn login_keyboard(&self) -> Result<LoginKeyboard, Error> {
        let object = "org.freedesktop.DBus.Properties";
        let all: Properties = proxy(&self.bus, LOCALE, LOCALE_PATH, object)
            .and_then(|object| bus::get(&object, "GetAll", &(LOCALE,)))
            .map_err(|error| Error::of(error, "systemd-localed"))?;
        let word = |name: &str| value(&all, name).unwrap_or_default();
        Ok(LoginKeyboard {
            xkb: desktop::Keyboard {
                layout: word("X11Layout"),
                variant: word("X11Variant"),
                options: word("X11Options"),
            },
            console: word("VConsoleKeymap"),
        })
    }

    /// [`login_keyboard`](Self::login_keyboard), now and after every change, until what it gave is
    /// dropped.
    pub fn watch_login_keyboard(&self) -> Receiver<Result<LoginKeyboard, Error>> {
        let manager = self.clone();
        let sources = &[Of::OnDemand(LOCALE)];
        bus::watch(&self.bus, sources, move || manager.login_keyboard())
    }

    /// Sets the keyboard outside the session; localed finds the console's that is most like it, which
    /// may not be very like it: see [`Consoles::have`].
    pub fn set_login_keyboard(&self, keyboard: &desktop::Keyboard) -> Result<(), Error> {
        let desktop::Keyboard {
            layout,
            variant,
            options,
        } = keyboard;
        // No model: localed would weigh it, and take a worse match for its sake.
        let body = (layout, "", variant, options, true, true);
        proxy(&self.bus, LOCALE, LOCALE_PATH, LOCALE)
            .and_then(|service| ask(&service, "SetX11Keyboard", &body))
            .map_err(|error| Error::of(error, "systemd-localed"))
    }

    fn time(
        &self,
        method: &str,
        body: &(impl zbus::export::serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<(), Error> {
        proxy(&self.bus, TIME, TIME_PATH, TIME)
            .and_then(|service| ask(&service, method, body))
            .map_err(|error| Error::of(error, "systemd-timedated"))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use zbus::blocking::connection::Builder;
    use zbus::{fdo, interface};

    use super::*;

    #[derive(Default)]
    struct Done(Vec<String>);

    struct Time(Arc<Mutex<Done>>);
    #[interface(name = "org.freedesktop.timedate1")]
    impl Time {
        #[zbus(property)]
        fn timezone(&self) -> String {
            "Europe/London".into()
        }
        #[zbus(property, name = "CanNTP")]
        fn can_ntp(&self) -> bool {
            true
        }
        #[zbus(property, name = "NTP")]
        fn ntp(&self) -> bool {
            true
        }
        fn set_timezone(&self, zone: String, ask: bool) -> fdo::Result<()> {
            if zone == "Mars/Base" {
                return Err(fdo::Error::InvalidArgs("Invalid time zone".into()));
            }
            self.0.lock().unwrap().0.push(format!("{zone} {ask}"));
            Ok(())
        }
        fn set_time(&self, micros: i64, relative: bool, _ask: bool) {
            let done = format!("{micros} {relative}");
            self.0.lock().unwrap().0.push(done);
        }
        #[zbus(name = "SetNTP")]
        fn set_ntp(&self, _on: bool, _ask: bool) -> fdo::Result<()> {
            Err(fdo::Error::InteractiveAuthorizationRequired("no".into()))
        }
    }

    struct Locale(Arc<Mutex<Done>>);
    #[interface(name = "org.freedesktop.locale1")]
    impl Locale {
        #[zbus(property)]
        fn locale(&self) -> Vec<String> {
            ["LANG=en_US.UTF-8", "LC_TIME=en_GB.UTF-8", "LC_COLLATE=C"]
                .map(str::to_owned)
                .into()
        }
        #[zbus(property, name = "X11Layout")]
        fn layout(&self) -> &str {
            "de"
        }
        #[zbus(property, name = "VConsoleKeymap")]
        fn console(&self) -> &str {
            "de-latin1"
        }
        #[zbus(name = "SetX11Keyboard")]
        fn set_keyboard(&self, l: &str, m: &str, v: &str, o: &str, convert: bool, ask: bool) {
            let done = format!("{l} {m} {v} {o} {convert} {ask}");
            self.0.lock().unwrap().0.push(done);
        }
        fn set_locale(&self, locale: Vec<String>, _ask: bool) {
            self.0.lock().unwrap().0.push(locale.join(" "));
        }
    }

    #[test]
    fn what_is_set_and_what_is_asked_for() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let done = Arc::<Mutex<Done>>::default();
        let kept = done.clone();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(TIME_PATH, Time(kept.clone()))
                .unwrap()
                .serve_at(LOCALE_PATH, Locale(kept))
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let _service = serving.join().unwrap();
        let manager = Manager::new(bus);
        let region = manager.read().unwrap();
        assert_eq!(region.zone, "Europe/London");
        assert!(region.automatic && region.can_be_automatic);
        assert_eq!(region.language, "en_US.UTF-8");
        assert_eq!(region.formats, "en_GB.UTF-8");

        manager.set_zone("Asia/Tokyo").unwrap();
        assert_eq!(
            manager.set_zone("Mars/Base"),
            Err(Error::Failed("Invalid time zone.".into()))
        );
        assert_eq!(manager.set_automatic(false), Err(Error::Refused));
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(5);
        manager.set_time(time).unwrap();
        manager
            .set_language(&region, "fr_FR.UTF-8", "fr_FR.UTF-8")
            .unwrap();
        manager.set_language(&region, "C.UTF-8", "x").unwrap();

        let mut keyboard = desktop::Keyboard {
            layout: "de".into(),
            ..desktop::Keyboard::default()
        };
        let login = manager.login_keyboard().unwrap();
        assert!(login.is_set(&keyboard));
        assert_eq!(login.console(), "de-latin1");
        keyboard.variant = "neo".into();
        keyboard.options = "ctrl:nocaps".into();
        assert!(!login.is_set(&keyboard));
        manager.set_login_keyboard(&keyboard).unwrap();

        let done = done.lock().unwrap();
        assert_eq!(done.0[4], "de  neo ctrl:nocaps true true");
        assert_eq!(done.0[0], "Asia/Tokyo true");
        assert_eq!(done.0[1], "5000000 false");
        assert_eq!(done.0[2], "LC_COLLATE=C LANG=fr_FR.UTF-8");
        assert!(done.0[3].starts_with("LC_COLLATE=C LANG=C.UTF-8 LC_NUMERIC=x LC_TIME=x"));
    }
    #[test]
    fn a_console_has_not_every_layout() {
        let consoles = Consoles::of(
            "# consolelayout xlayout xmodel xvariant xoptions\n\
             us\tus\tpc105+inet\t-\tterminate:ctrl_alt_bksp\n\
             us-acentos us pc105 intl -\ndvorak us pc105 dvorak -\n\
             de de pc105 - -\nde-latin1 de pc105 - -\net ee pc105 - -\n\
             de-latin1-nodeadkeys de pc105 nodeadkeys -\nru ru,us pc105 - -\n",
        );
        let keyboard = |layout: &str, variant: &str| desktop::Keyboard {
            layout: layout.into(),
            variant: variant.into(),
            options: String::new(),
        };
        let us = LoginKeyboard::default();
        assert!(consoles.fits(us.console(), &keyboard("us", "")));
        for (layout, variant) in [("us", "dvorak"), ("us", "colemak"), ("de", "")] {
            assert!(!consoles.fits("us", &keyboard(layout, variant)));
        }
        assert!(!consoles.fits("us-acentos", &keyboard("us", "")));
        assert!(consoles.fits("de-latin1", &keyboard("de", "")));
        assert!(!consoles.fits("de", &keyboard("de", "nodeadkeys")));
        assert!(!consoles.fits("de", &keyboard("de", "neo")));
        // The one in use after logging in.
        assert!(consoles.fits("us", &keyboard("us,ru", ",phonetic")));
        // Named like another country's layout, and one made from xkb's.
        assert!(!consoles.fits("et", &keyboard("et", "")));
        assert!(consoles.fits("de-neo", &keyboard("de", "neo")));

        assert!(consoles.have(&keyboard("de", "nodeadkeys")));
        assert!(consoles.have(&keyboard("us", "dvorak")));
        for (layout, variant) in [
            ("de", "neo"),
            ("fr", "bepo"),
            ("tr", "f"),
            ("us", "colemak"),
        ] {
            assert!(!consoles.have(&keyboard(layout, variant)));
        }
    }

    #[test]
    fn a_console_that_takes_a_similar_layout_is_said_once_it_is_set() {
        let consoles = Consoles::of(
            "us us pc105+inet - -\ncz-us-qwertz cz,us pc105 - -\n\
             cz-qwerty cz,us pc105 qwerty, -\ncz-lat2 cz pc105 qwerty -\n\
             pl2 pl pc105 - -\nde de pc105 - -\nbg_pho-utf8 bg,us pc105 ,phonetic -\n",
        );
        let at = |console: &str, set: (&str, &str), here: (&str, &str)| {
            let keyboard = |(layout, variant): (&str, &str)| desktop::Keyboard {
                layout: layout.into(),
                variant: variant.into(),
                options: String::new(),
            };
            let login = LoginKeyboard {
                xkb: keyboard(set),
                console: console.into(),
            };
            consoles.compare(&login, &keyboard(here))
        };
        let similar = |y_and_z| AtLogin::Similar { y_and_z };
        let cz = ("cz", "");
        assert_eq!(at("us", ("us", ""), cz), AtLogin::Another { has: true });
        // What localed takes for the Czech one.
        assert_eq!(at("cz-lat2", cz, cz), similar(true));
        assert_eq!(at("cz-lat2", ("cz", "bksl"), ("cz", "bksl")), similar(true));
        let qwerty = ("cz", "qwerty");
        assert_eq!(at("cz-lat2", qwerty, qwerty), AtLogin::Same);
        assert_eq!(at("cz-us-qwertz", qwerty, qwerty), similar(true));
        assert_eq!(at("cz-us-qwertz", cz, cz), AtLogin::Same);
        assert_eq!(at("pl2", ("pl", "qwertz"), ("pl", "qwertz")), similar(true));
        assert_eq!(at("de", ("de", "neo"), ("de", "neo")), similar(false));
        assert_eq!(at("us", ("fr", ""), ("fr", "")), similar(false));
        let neo = AtLogin::Another { has: false };
        assert_eq!(at("us", ("us", ""), ("de", "neo")), neo);

        // Two at once, named the other way round than in the table.
        let both = ("us,cz", "");
        assert_eq!(at("cz-us-qwertz", both, both), AtLogin::Same);
        let both = ("us,cz", ",qwerty");
        assert_eq!(at("cz-qwerty", both, both), AtLogin::Same);
        assert_eq!(at("cz-us-qwertz", both, both), similar(false));
        let three = ("us,cz,de", "");
        assert_eq!(at("cz-us-qwertz", three, three), similar(false));
    }

    /// The table of this computer, where it has it.
    #[test]
    fn the_systems_table_is_read() {
        let consoles = Consoles::read();
        if !consoles.rows.is_empty() {
            let mut keyboard = desktop::Keyboard {
                layout: "de".into(),
                variant: "nodeadkeys".into(),
                options: String::new(),
            };
            assert!(consoles.fits("de-latin1-nodeadkeys", &keyboard));
            keyboard.variant.clear();
            assert!(consoles.have(&keyboard) && !consoles.fits("us", &keyboard));
        }
    }
}
