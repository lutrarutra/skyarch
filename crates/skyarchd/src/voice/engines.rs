//! What voice has in memory: which model each part of it holds, until when, and about how much memory it is.
//!
//! The models are inside the daemon, of which the kernel tells the memory only as a whole. So that is read
//! before and after a model is loaded, and the first times it is used, as some of it is taken only then: what came to
//! it is the model's. Two may do so at once. At each beginning and each end what came since the one
//! before is shared among those that were at it, by the size of their files, so nothing is counted twice; how
//! it is shared is a guess. The C library would keep most of what a model gives back:
//! it is told to return it to the system.
//!
//! Another part that holds a model: one more [`Part`], and [`loads`], [`uses`], [`rests`] and [`frees`] around what it does.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::load;

/// How many times a model's memory is looked at as it is used. After that it hardly grows.
const WEIGHED: u32 = 3;

/// A part of voice with a model of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Hearing,
    Speaking,
}

impl Part {
    pub const ALL: [Part; 2] = [Part::Hearing, Part::Speaking];

    /// Its name on the bus.
    pub fn id(self) -> &'static str {
        match self {
            Part::Hearing => "hearing",
            Part::Speaking => "speaking",
        }
    }

    pub fn find(id: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|part| part.id() == id)
    }

    /// Whether a thread of this name works for it: the threads that a library starts have the name of
    /// the one that started them, which is as the kernel has it, 15 letters at most.
    pub fn has_thread(self, name: &str) -> bool {
        match self {
            Part::Hearing => matches!(name, "recogniser" | "ears"),
            Part::Speaking => matches!(name, "mouth" | "loudness") || name.starts_with("speaking"),
        }
    }
}

/// A model that is in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub name: String,
    /// About how many bytes it takes; none where the kernel doesn't tell.
    pub memory: Option<u64>,
    /// When it is let go of, unless it is used before; none while it is.
    pub until: Option<Instant>,
    /// How large its files are.
    size: u64,
    uses: u32,
}

#[derive(Debug)]
struct Engines {
    held: [Option<Held>; Part::ALL.len()],
    /// Those that load, or are weighed as they are used, and how large their files are.
    weighing: Vec<(Part, u64)>,
    /// What came to them so far.
    came: [i64; Part::ALL.len()],
    /// The daemon's memory at the latest beginning or end.
    before: Option<u64>,
}

static ENGINES: Mutex<Engines> = Mutex::new(Engines::new());

fn engines() -> MutexGuard<'static, Engines> {
    ENGINES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The model that a part holds, with what came to it so far if it is being weighed.
pub fn held(part: Part) -> Option<Held> {
    let mut engines = engines();
    if engines.weighs(part) {
        engines.share(load::own_memory());
    }
    engines.held(part)
}

/// Loads the model `name`, whose files are of `size`, with `load`.
pub fn loads<T, E>(
    part: Part,
    name: &str,
    size: u64,
    load: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let weighing = Weighing::begin(part, size);
    let loaded = load();
    if loaded.is_ok() {
        engines().hold(part, name, size);
    }
    drop(weighing);
    loaded
}

/// Has the model that a part holds do `work`.
pub fn uses<T>(part: Part, work: impl FnOnce() -> T) -> T {
    let size = engines().used(part);
    let _weighing = size.map(|size| Weighing::begin(part, size));
    let _using = Using(part);
    work()
}

/// The part has nothing to do, and lets go of its model after `keep`.
pub fn rests(part: Part, keep: Duration) {
    if let Some(held) = &mut engines().held[part as usize] {
        held.until = Some(Instant::now() + keep);
    }
}

/// Lets go of the model that a part holds with `free`, if it holds one.
pub fn frees(part: Part, free: impl FnOnce()) {
    let (holds, weighs) = {
        let mut engines = engines();
        let weighs = !engines.weighing.is_empty();
        if weighs {
            engines.share(load::own_memory());
        }
        (engines.held[part as usize].is_some(), weighs)
    };
    free();
    if holds {
        load::give_back();
        let left = weighs.then(load::own_memory).flatten();
        engines().gone(part, left);
    }
}

/// A fault in the engine: the model goes with it.
struct Using(Part);

impl Drop for Using {
    fn drop(&mut self) {
        if std::thread::panicking() {
            engines().gone(self.0, None);
        }
    }
}

struct Weighing(Part);

impl Weighing {
    fn begin(part: Part, size: u64) -> Weighing {
        let now = load::own_memory();
        engines().begin(part, size, now);
        Weighing(part)
    }
}

impl Drop for Weighing {
    fn drop(&mut self) {
        let now = load::own_memory();
        engines().end(self.0, now);
    }
}

impl Engines {
    const fn new() -> Engines {
        Engines {
            held: [const { None }; Part::ALL.len()],
            weighing: Vec::new(),
            came: [0; Part::ALL.len()],
            before: None,
        }
    }

    fn weighs(&self, part: Part) -> bool {
        self.weighing.iter().any(|(other, _)| *other == part)
    }

    fn held(&self, part: Part) -> Option<Held> {
        let mut held = self.held[part as usize].clone()?;
        if self.weighs(part) {
            let came = self.came[part as usize];
            held.memory = held.memory.map(|m| m.saturating_add_signed(came));
        }
        Some(held)
    }

    fn hold(&mut self, part: Part, name: &str, size: u64) {
        self.held[part as usize] = Some(Held {
            name: name.to_owned(),
            memory: None,
            until: None,
            size,
            uses: 0,
        });
    }

    /// The part uses its model. Its files' size if it is to be weighed.
    fn used(&mut self, part: Part) -> Option<u64> {
        let held = self.held[part as usize].as_mut()?;
        held.until = None;
        held.uses += 1;
        (held.uses <= WEIGHED).then_some(held.size)
    }

    fn begin(&mut self, part: Part, size: u64, now: Option<u64>) {
        self.share(now);
        self.came[part as usize] = 0;
        self.weighing.push((part, size));
    }

    fn end(&mut self, part: Part, now: Option<u64>) {
        self.share(now);
        self.weighing.retain(|(other, _)| *other != part);
        let came = self.came[part as usize];
        if let Some(held) = &mut self.held[part as usize]
            && now.is_some()
        {
            let memory = held.memory.unwrap_or(0).saturating_add_signed(came);
            held.memory = Some(memory);
        }
    }

    /// Shares what came since the last time among those that are weighed.
    fn share(&mut self, now: Option<u64>) {
        if let (Some(before), Some(now)) = (self.before, now) {
            let came = i128::from(now) - i128::from(before);
            let all: i128 = self.weighing.iter().map(|(_, s)| i128::from(*s)).sum();
            for (part, size) in &self.weighing {
                let its = came * i128::from(*size) / all.max(1);
                self.came[*part as usize] += i64::try_from(its).unwrap_or(0);
            }
        }
        self.before = now;
    }

    /// The part let go of its model. With what is `left` of the daemon's memory, if others are weighed: what they
    /// take is measured from there.
    fn gone(&mut self, part: Part, left: Option<u64>) {
        self.held[part as usize] = None;
        self.before = left.or(self.before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Part::{Hearing, Speaking};

    const MB: u64 = 1_000_000;

    /// Engines in a process with so many megabytes.
    struct At(Engines);

    impl At {
        fn begin(&mut self, part: Part, size: u64, now: u64) {
            self.0.begin(part, size, Some(now * MB));
        }

        /// Loaded, with so much in memory now.
        fn end(&mut self, part: Part, size: u64, now: u64) {
            self.0.hold(part, "one", size);
            self.0.end(part, Some(now * MB));
        }

        fn holds(&self, part: Part) -> Option<u64> {
            Some(self.0.held(part)?.memory? / MB)
        }
    }

    #[test]
    fn a_model_is_as_large_as_what_came_with_it() {
        let mut at = At(Engines::new());
        at.begin(Hearing, 60, 24);
        at.end(Hearing, 60, 184);
        assert_eq!(at.holds(Hearing), Some(160));
        // What the daemon takes for other things between the two is nobody's.
        at.begin(Speaking, 100, 200);
        at.end(Speaking, 100, 430);
        assert_eq!(
            (at.holds(Hearing), at.holds(Speaking)),
            (Some(160), Some(230))
        );
        // Using it takes more.
        assert_eq!(at.0.used(Hearing), Some(60));
        at.begin(Hearing, 60, 430);
        at.0.end(Hearing, Some(445 * MB));
        assert_eq!(at.holds(Hearing), Some(175));
        at.0.gone(Hearing, None);
        assert_eq!((at.holds(Hearing), at.holds(Speaking)), (None, Some(230)));
    }

    #[test]
    fn two_that_load_at_once_share_what_came() {
        let mut at = At(Engines::new());
        at.begin(Hearing, 100, 24);
        // 20 came before the other began.
        at.begin(Speaking, 300, 44);
        // 200 for both, by their sizes.
        at.end(Hearing, 100, 244);
        assert_eq!(at.holds(Hearing), Some(70));
        // And 30 after it.
        at.end(Speaking, 300, 274);
        assert_eq!(at.holds(Speaking), Some(180));
        assert_eq!(24 + 70 + 180, 274);
    }

    #[test]
    fn what_comes_while_it_is_used_counts_at_once() {
        let mut at = At(Engines::new());
        at.begin(Speaking, 60, 24);
        at.end(Speaking, 60, 184);
        at.begin(Speaking, 60, 190);
        at.0.share(Some(210 * MB));
        assert_eq!(at.holds(Speaking), Some(180));
        at.0.end(Speaking, Some(205 * MB));
        assert_eq!(at.holds(Speaking), Some(175));
    }

    #[test]
    fn one_that_goes_while_another_loads_takes_nothing_from_it() {
        let mut at = At(Engines::new());
        at.begin(Hearing, 60, 24);
        at.end(Hearing, 60, 184);
        at.begin(Speaking, 100, 184);
        // 50 more so far, then the first one's 160 go.
        at.0.share(Some(234 * MB));
        at.0.gone(Hearing, Some(74 * MB));
        at.end(Speaking, 100, 254);
        assert_eq!((at.holds(Hearing), at.holds(Speaking)), (None, Some(230)));
    }

    #[test]
    fn nothing_is_said_where_the_kernel_says_nothing() {
        let mut engines = Engines::new();
        engines.begin(Hearing, 60, None);
        engines.hold(Hearing, "one", 60);
        engines.end(Hearing, None);
        assert_eq!(engines.held[0].as_ref().unwrap().memory, None);
        // Weighed only the first few times.
        for _ in 0..WEIGHED {
            assert_eq!(engines.used(Hearing), Some(60));
        }
        assert_eq!(engines.used(Hearing), None);
        assert_eq!(engines.used(Speaking), None);
    }

    #[test]
    fn threads_belong_to_the_part_they_work_for() {
        let of = |name| Part::ALL.into_iter().find(|part| part.has_thread(name));
        assert_eq!(of("recogniser"), Some(Hearing));
        assert_eq!(of("ears"), Some(Hearing));
        assert_eq!(of("speaking 1"), Some(Speaking));
        assert_eq!(of("mouth"), Some(Speaking));
        assert_eq!(of("skyarchd"), None);
        for part in Part::ALL {
            assert_eq!(Part::find(part.id()), Some(part));
        }
        assert_eq!(Part::find("thinking"), None);
    }

    /// Prints what the real models take on this computer, with those in the folder `SKYARCH_SPEECH_TEST/speech`: each
    /// alone, both at once, and again after they were let go of. No microphone is opened, and nothing is played.
    #[cfg(feature = "speech")]
    #[test]
    #[ignore = "needs a speech model and a voice, and prints what it finds"]
    fn what_the_models_take() {
        use std::path::PathBuf;

        use super::super::mouth::{Real, Tools};
        use skyarch_models::{Paths, speech};
        use skyarch_voice::listen::Pass;
        use skyarch_voice::speak::Speaks;
        use skyarch_voice::whisper::Whisper;

        const TEXT: &str = "Find the letter from the insurance in my downloads folder.";
        let folder = PathBuf::from(std::env::var_os("SKYARCH_SPEECH_TEST").unwrap());
        let paths = Paths::under(&folder);
        let model = &speech::MODELS[0];
        let file = model.files[0].find(&paths).unwrap();
        let hear = || {
            loads(Hearing, model.name, model.files[0].size, || {
                Whisper::load(&file)
            })
            .unwrap()
        };
        let voice = speech::VOICES.iter().find(|v| v.is_here(&paths)).unwrap();
        let speak = || -> Box<dyn Speaks> {
            loads(Speaking, voice.name, voice.size(), || {
                Real.engine(voice, &paths)
            })
            .unwrap()
        };
        let show = |what: &str| {
            let mb = |part| held(part).and_then(|h| h.memory).map(|m| m / MB);
            let all = load::own_memory().unwrap() / MB;
            println!(
                "{what}: {all} MB, hearing {:?}, speaking {:?}",
                mb(Hearing),
                mb(Speaking)
            );
        };
        let say = |engine: &mut Box<dyn Speaks>| {
            let mut sound = Vec::new();
            uses(Speaking, || {
                engine.say(TEXT, &mut |part| {
                    sound.extend_from_slice(part);
                    true
                })
            })
            .unwrap();
            // Two samples of three: from 24 kHz to whisper's 16.
            sound
                .chunks(3)
                .flat_map(|c| c.iter().take(2).copied())
                .collect::<Vec<f32>>()
        };
        let listen = |whisper: &mut Whisper, sound: &[f32]| {
            uses(Hearing, || whisper.text(sound, "en", Pass::Whole, &|| true)).unwrap()
        };
        show("nothing");
        let mut sound = Vec::new();
        for round in 1..=3 {
            println!("round {round}");
            let mut mouth = speak();
            show("voice loaded");
            for _ in 0..4 {
                sound = say(&mut mouth);
                show("voice used");
            }
            frees(Speaking, || drop(mouth));
            show("voice gone");
            let mut ears = hear();
            show("model loaded");
            for _ in 0..4 {
                listen(&mut ears, &sound);
                show("model used");
            }
            frees(Hearing, || drop(ears));
            show("model gone");
        }
        let (mut ears, mut mouth) = std::thread::scope(|both| {
            let ears = both.spawn(hear);
            let mouth = speak();
            (ears.join().unwrap(), mouth)
        });
        show("both loaded at once");
        listen(&mut ears, &sound);
        say(&mut mouth);
        show("both used");
        frees(Hearing, || drop(ears));
        show("model gone");
        frees(Speaking, || drop(mouth));
        show("both gone");
        for _ in 0..3 {
            let mouth = speak();
            frees(Speaking, || drop(mouth));
            show("voice loaded and let go of, never used");
        }
        let begun = Instant::now();
        for _ in 0..100 {
            load::own_memory();
        }
        println!("a look at the memory takes {:?}", begun.elapsed() / 100);
    }
}
