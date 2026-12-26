//! What is done with what the microphone hears: a request while the talk key is held (or after a
//! tap on it, until it is quiet), text for a field with the dictation key in the same way, a sentence of
//! a test, or, while the agent works, nothing but "stop". It opens nothing and recognises nothing
//! itself: [`Ears::hear`] takes what happened and returns what to do.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use skyarch_voice::audio::RATE;
use skyarch_voice::echo::{self, Room};
use skyarch_voice::listen::{Edge, Pass, Speech, Voice, level};

use super::Problem;
use super::words::{Cut, clean, says_something, says_stop};

/// A key held at least this long is held to talk, until it comes up; a shorter press is a tap, after
/// which a pause ends the request.
const HOLD: Duration = Duration::from_millis(400);
/// How much is still heard after the key comes up: people let go on the last syllable.
const TAIL: Duration = Duration::from_millis(200);
/// The pause that ends a request after a tap, or a test's sentence.
const PAUSE: Duration = Duration::from_millis(900);
/// How long after a tap nothing may be said.
const SILENCE: Duration = Duration::from_secs(8);
/// The longest request. What is longer is shown and not asked: the key's release got lost, or something
/// lies on the key, and nobody knows what of it was meant.
const LONGEST: Duration = Duration::from_secs(60);
/// How much more must have been said before the text so far is worked out again.
const PARTIAL: Duration = Duration::from_millis(500);
/// The pause after which what was said may have been "stop". It is short: stopping can't wait.
const STOP_PAUSE: Duration = Duration::from_millis(250);
/// How often speech without a pause (a video, a conversation) is looked at for it.
const STOP_EVERY: Duration = Duration::from_millis(2000);
/// How much of the latest sound is looked at then: two seconds more, so that a "stop" has something
/// said before and after it in one of two.
const STOP_IN: Duration = Duration::from_millis(4000);
/// While skyarch speaks, the microphone hears that too. Somebody who speaks at the same time is what is no echo
/// of it. Then skyarch is held, so that the rest of what they say is heard alone, and that is looked at.
///
/// How often it is looked whether somebody does, at how much of the sound, and how much there must be.
const LOOK: usize = samples(Duration::from_millis(100));
const LOOK_AT: usize = samples(Duration::from_millis(300));
const LOOK_LEAST: usize = samples(Duration::from_millis(600));
/// How much of what the microphone heard is kept for that: over a longer stretch it is surer which part of
/// what was played it is of.
const KEPT: usize = samples(Duration::from_millis(1260));
/// What was played may be here a little later than what was heard of it: the newest sound waits so long.
const PLAYED_LATE: usize = samples(Duration::from_millis(60));
/// How late the microphone may hear what is played: a wireless loudspeaker takes a third of a second.
const HEARD_LATE: usize = samples(Duration::from_millis(600));
/// How loud somebody is at least (-45 dB); and next to the loudest of the last second, and to what is
/// usually left of its own words here (the middle of the last three seconds).
///
/// In the sound of a room with an echo of 0.35 s at most 0.17 of the loudest was left of its own words, and
/// 0.05 usually; of a person half as loud as those, 0.25 to 0.5.
const OVER: f32 = 0.0056;
const OVER_LOUDEST: f32 = 0.2;
const OVER_USUAL: f32 = 3.0;
const LOUDEST_OF: usize = 10;
const USUAL_OF: usize = 30;
/// From how many looks on what is usual is known.
const USUAL_LEAST: usize = 8;
/// After how many looks the room is learned again: it may be another, as the lid moves or a door opens.
const LEARN: usize = 10;
/// What is played is no sound below this.
const PLAYED_SOFT: f32 = 0.001;
/// The quiet after which what was heard is looked at, and how much of it at most.
const OVER_PAUSE: usize = samples(Duration::from_millis(500));
const OVER_IN: usize = samples(Duration::from_millis(2400));
/// How much from before it was held is looked at, too.
const OVER_BEFORE: usize = samples(Duration::from_millis(600));
/// The end of its own words is still on its way when the talk key ends them.
const ECHOES: usize = samples(Duration::from_millis(150));
/// After an answer the room still sounds of it, and a wireless loudspeaker still plays it: so much of
/// what is heard then is no "stop".
const AFTER: usize = samples(Duration::from_millis(1000));
/// How often one answer is held for what turns out to be nothing.
const HOLDS: u8 = 2;
/// Between two levels told.
const LEVEL: usize = RATE as usize / 30;

const fn samples(time: Duration) -> usize {
    (time.as_millis() * RATE as u128 / 1000) as usize
}

/// What "stop" is listened for with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    pub until: Instant,
    pub language: String,
    /// skyarch speaks meanwhile, and the microphone hears that: what is played is told, too.
    pub over: bool,
    /// skyarch spoke until a moment ago.
    pub after: bool,
}

/// What happened.
#[derive(Debug)]
pub enum Input {
    /// The talk key, at the compositor's time.
    Down(Duration),
    Up(Duration),
    /// The dictation key, likewise.
    DictateDown(Duration),
    DictateUp(Duration),
    /// The dictation with this number has nowhere to go.
    EndDictation(u32),
    /// Listen for a request until it is quiet.
    Start,
    /// It is all said.
    Finish,
    /// Forget it.
    Cancel,
    /// Listen to one sentence, as the test with this number.
    Test(u32),
    /// Nobody waits for that test any more.
    EndTest(u32),
    /// Whether "stop" is listened for, as something runs that it can stop.
    Guard(Option<Watch>),
    /// The talk key or the dictation key can't be followed any more: that it comes up won't be told.
    KeyGone,
    /// The microphone was opened as asked, or can't be.
    Opened(Result<(), Problem>),
    Sound(Vec<f32>),
    /// What is played meanwhile.
    Played(Vec<f32>),
    /// The microphone closed by itself.
    Lost,
    /// What was recognised of the sound given with this ticket.
    Text(u32, Result<String, String>),
    /// The recogniser broke down, and began again: what it was given is lost.
    Broke,
    /// Time went by.
    Tick,
}

/// What to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Open,
    Close,
    Recognise {
        ticket: u32,
        sound: Vec<f32>,
        pass: Pass,
    },
    /// The text so far.
    Transcript(String),
    Level(f64),
    /// The person begins to say the request with this number.
    Began(u32),
    /// A request: its number and what was said.
    Heard(u32, String),
    /// The person begins to dictate, as this number: where to is to be noted.
    Dictates(u32),
    /// What was dictated as this number, and whether it went on for too long to be sure that it was meant.
    Dictated(u32, String, bool),
    /// Nothing came of listening.
    Missed(Problem),
    /// What the test heard, or why it heard nothing.
    Tested(u32, Result<String, String>),
    /// "Stop" was said while something ran.
    Stop,
    /// Somebody may be speaking over skyarch: it is to be quiet for a moment.
    Hold,
    /// It was nothing.
    GoOn,
    /// Somebody said this over skyarch, or a part of it; and whether that is "stop".
    Over(String, bool),
}

/// What it does now, as the bus has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Doing {
    #[default]
    Nothing,
    Listening,
    Testing,
    Recognising,
    /// It listens for "stop" only.
    Guarding,
}

/// The microphone, as asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Microphone {
    #[default]
    Shut,
    Opening,
    Open,
    /// It couldn't be opened: not tried again by itself.
    Failed,
}

/// Listening for "stop".
#[derive(Debug)]
struct Guard {
    until: Instant,
    language: String,
    speech: Speech,
    /// How much was said since it was last looked at, in samples.
    unseen: usize,
    /// Whether what is held of the speech begins within it.
    cut: bool,
    /// The text that is being worked out: one at a time, and no other is looked at.
    looking: Option<(u32, Cut)>,
    /// What was said since, for when that one is done: the newest only. On a busy computer an older
    /// "stop" would come too late to mean what runs by then.
    next: Option<(Vec<f32>, Cut)>,
    /// While skyarch speaks.
    over: Option<Over>,
    /// So many samples to come may still be of what it said.
    echoes: usize,
}

/// Listening for somebody who speaks over skyarch. Lengths are in samples.
#[derive(Debug)]
struct Over {
    /// What the microphone heard of late, and what was played; while skyarch is held, all since a little
    /// before that.
    heard: Vec<f32>,
    played: Vec<f32>,
    /// How much came since it was last looked at.
    unseen: usize,
    /// What each look showed, the newest last.
    looks: VecDeque<Look>,
    /// What is known of the room, and how many looks ago it was learned.
    room: Room,
    learned: usize,
    /// From how loud on it is somebody.
    bar: f32,
    /// While skyarch is held: where in what was heard that began, and how long it was quiet since.
    held: Option<usize>,
    quiet: usize,
    /// The text that is being worked out.
    looking: Option<u32>,
    /// How often skyarch may still be held.
    holds: u8,
}

#[derive(Debug, Clone, Copy)]
struct Look {
    /// How loud all of it was, and what of it was no echo.
    loud: f32,
    other: f32,
}

/// What [`Over::hear`] has to say.
#[derive(Debug, PartialEq)]
enum Heard {
    Nothing,
    /// Somebody speaks.
    Somebody,
    /// All that they said, to be looked at.
    All(Vec<f32>),
}

impl Over {
    fn new() -> Over {
        Over {
            heard: Vec::new(),
            played: Vec::new(),
            unseen: 0,
            looks: VecDeque::new(),
            room: Room::default(),
            learned: LEARN,
            bar: OVER,
            held: None,
            quiet: 0,
            looking: None,
            holds: HOLDS,
        }
    }

    fn played(&mut self, samples: &[f32]) {
        self.played.extend_from_slice(samples);
        if self.held.is_none() {
            keep_last(&mut self.played, KEPT + HEARD_LATE);
        }
    }

    fn hear(&mut self, samples: &[f32]) -> Heard {
        self.heard.extend_from_slice(samples);
        if let Some(since) = self.held {
            let noise = self.looks.iter().map(|l| l.other).fold(f32::MAX, f32::min);
            self.quiet = if loudness(samples) < self.bar.max(noise * 2.0) {
                self.quiet + samples.len()
            } else {
                0
            };
            if self.quiet < OVER_PAUSE && self.heard.len() < since + OVER_IN {
                return Heard::Nothing;
            }
            let known = since.saturating_sub(PLAYED_LATE);
            let mut said = echo::without(&self.heard, &self.played, 0..known);
            said.drain(..since.saturating_sub(OVER_BEFORE));
            self.begin_again();
            return Heard::All(said);
        }
        keep_last(&mut self.heard, KEPT);
        self.unseen += samples.len();
        if self.unseen < LOOK || self.looking.is_some() || self.holds == 0 {
            return Heard::Nothing;
        }
        self.unseen = 0;
        if !self.look() {
            return Heard::Nothing;
        }
        self.held = Some(self.heard.len());
        self.holds -= 1;
        Heard::Somebody
    }

    /// Whether somebody speaks now.
    fn look(&mut self) -> bool {
        let known = self.heard.len().saturating_sub(PLAYED_LATE);
        // Without what is played nobody could be told from it.
        let plays = loudness(&self.played) >= PLAYED_SOFT;
        if known < LOOK_LEAST || !(plays || self.looks.len() >= USUAL_LEAST) {
            return false;
        }
        let heard = &self.heard[..known];
        let loud = loudness(&heard[known - LOOK_AT..]);
        let mut look = Look { loud, other: loud };
        if plays && loud >= self.bar {
            look.other = self.room.unexplained(heard, &self.played, LOOK_AT);
        }
        self.looks.push_back(look);
        let over = self.looks.len().saturating_sub(USUAL_OF);
        self.looks.drain(..over);
        // It learns only from what is all echo.
        self.learned += 1;
        if plays && self.learned >= LEARN && self.room.learn(heard, &self.played) {
            self.learned = 0;
        }
        if self.looks.len() < USUAL_LEAST {
            return false;
        }
        let mut others: Vec<f32> = self.looks.iter().map(|l| l.other).collect();
        others.sort_unstable_by(f32::total_cmp);
        let usual = others[others.len() / 2];
        let lately = self.looks.iter().rev().take(LOUDEST_OF);
        let loudest = lately.map(|l| l.loud).fold(0.0, f32::max);
        let bar = self.bar.max(loudest * OVER_LOUDEST).max(usual * OVER_USUAL);
        if look.other < bar {
            return false;
        }
        // Somebody, or the sound stumbled.
        if plays {
            look.other = look
                .other
                .min(self.room.again(heard, &self.played, LOOK_AT));
            if let Some(latest) = self.looks.back_mut() {
                *latest = look;
            }
        }
        look.other >= bar
    }

    /// Forgets what was heard, as skyarch goes on after a silence.
    fn begin_again(&mut self) {
        self.held = None;
        (self.quiet, self.unseen) = (0, 0);
        self.heard.clear();
        self.played.clear();
        self.looks.clear();
    }
}

fn keep_last(sound: &mut Vec<f32>, length: usize) {
    let over = sound.len().saturating_sub(length);
    sound.drain(..over);
}

/// The root of the mean square.
fn loudness(samples: &[f32]) -> f32 {
    let power: f32 = samples.iter().map(|s| s * s).sum();
    (power / samples.len().max(1) as f32).sqrt()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum For {
    /// The request with this number.
    Request(u32),
    /// It was to be a request, and went on for too long.
    Nobody,
    /// The dictation with this number, and whether it went on for too long.
    Dictation(u32, bool),
    Test(u32),
}

impl For {
    /// Whether the dictation key begins and ends it, or else the talk key.
    fn is_by(self, dictates: bool) -> bool {
        match self {
            For::Dictation(..) => dictates,
            For::Request(_) => !dictates,
            For::Nobody | For::Test(_) => false,
        }
    }
}

/// A request or a test's sentence, while it is said.
#[derive(Debug)]
struct Listening {
    what: For,
    /// When the key went down, while it may still be held to talk.
    held: Option<Duration>,
    speech: Speech,
    since: Instant,
    /// It is all said, but for what is still under way.
    until: Option<Instant>,
    /// How long the sound was that the text so far is of.
    told: Duration,
    /// The text so far that is being worked out.
    partial: Option<u32>,
    /// The samples of the next level.
    meter: Vec<f32>,
    /// So many samples to come are of what skyarch said until then.
    echoes: usize,
}

#[derive(Debug, Default)]
pub struct Ears {
    microphone: Microphone,
    listening: Option<Listening>,
    guard: Option<Guard>,
    /// Whole texts that are.
    finals: Vec<(u32, For)>,
    ticket: u32,
    /// The number of the latest request or dictation.
    utterance: u32,
}

impl Ears {
    pub fn doing(&self) -> Doing {
        match &self.listening {
            Some(Listening {
                what: For::Test(_), ..
            }) => Doing::Testing,
            Some(_) => Doing::Listening,
            None if !self.finals.is_empty() => Doing::Recognising,
            None if self.guard.is_some() && self.microphone != Microphone::Failed => {
                Doing::Guarding
            }
            None => Doing::Nothing,
        }
    }

    /// Takes what happened at `now`. `voice` tells speech from other sounds.
    pub fn hear(&mut self, now: Instant, voice: &mut dyn Voice, input: Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        match input {
            Input::Down(at) => self.pressed(now, voice, false, at, &mut effects),
            Input::DictateDown(at) => self.pressed(now, voice, true, at, &mut effects),
            Input::Up(at) => self.let_go(now, false, at),
            Input::DictateUp(at) => self.let_go(now, true, at),
            Input::EndDictation(number) => {
                let its = |what: &For| matches!(what, For::Dictation(n, _) if *n == number);
                let listens = self.listening.take_if(|l| its(&l.what)).is_some();
                let given = self.finals.len();
                self.finals.retain(|(_, what)| !its(what));
                if listens || self.finals.len() < given {
                    effects.push(Effect::Transcript(String::new()));
                }
            }
            Input::Start => {
                if self.listening.is_none() {
                    self.request(now, voice, None, &mut effects);
                }
            }
            Input::Finish => {
                if let Some(l) = &mut self.listening {
                    l.until.get_or_insert(now + TAIL);
                }
            }
            Input::Cancel => {
                let test = self.listening.take().map(|l| l.what);
                let tests = test.into_iter().chain(self.finals.drain(..).map(|f| f.1));
                for what in tests {
                    if let For::Test(number) = what {
                        effects.push(Effect::Tested(number, Err("it was stopped".into())));
                    }
                }
                effects.push(Effect::Transcript(String::new()));
            }
            Input::EndTest(number) => {
                let test = For::Test(number);
                let listens = self.listening.take_if(|l| l.what == test).is_some();
                let given = self.finals.len();
                self.finals.retain(|(_, what)| *what != test);
                if listens || self.finals.len() < given {
                    effects.push(Effect::Transcript(String::new()));
                    effects.push(Effect::Tested(number, Err("it was stopped".into())));
                }
            }
            Input::Test(number) => {
                if self.listening.is_some() {
                    let why = "the microphone is in use for a request".into();
                    effects.push(Effect::Tested(number, Err(why)));
                } else {
                    self.listen(now, voice, For::Test(number), None, &mut effects);
                }
            }
            Input::Guard(wanted) => match (&mut self.guard, wanted) {
                (Some(guard), Some(wanted)) => {
                    guard.until = wanted.until;
                    guard.language = wanted.language;
                    if !wanted.over {
                        guard.over = None;
                    } else if guard.over.is_none() {
                        guard.over = Some(Over::new());
                    }
                }
                (_, wanted) => {
                    self.guard = wanted.map(|wanted| Guard {
                        echoes: if wanted.after { AFTER } else { 0 },
                        until: wanted.until,
                        language: wanted.language,
                        over: wanted.over.then(Over::new),
                        speech: Speech::new(Some(STOP_PAUSE)),
                        unseen: 0,
                        cut: false,
                        looking: None,
                        next: None,
                    });
                }
            },
            Input::KeyGone => {
                if self.listening.as_ref().is_some_and(|l| l.held.is_some()) {
                    let gone = "Hyprland doesn't tell of the key any more";
                    self.missed(Problem::new("failed", gone), &mut effects);
                }
            }
            Input::Opened(Ok(())) => {
                voice.forget();
                self.microphone = Microphone::Open;
                if let Some(l) = &mut self.listening {
                    l.since = now;
                }
            }
            Input::Opened(Err(problem)) => {
                self.microphone = Microphone::Failed;
                self.missed(problem, &mut effects);
            }
            Input::Sound(samples) => self.sound(now, voice, &samples, &mut effects),
            Input::Played(samples) => {
                if let Some(over) = self.guard.as_mut().and_then(|g| g.over.as_mut()) {
                    over.played(&samples);
                }
            }
            Input::Lost => {
                // What was said until then may be a whole sentence, but nobody knows: it isn't asked.
                let gone = Problem::new("no-microphone", "The microphone went away");
                self.microphone = Microphone::Failed;
                // Its end of it, and that it shows as shut.
                effects.push(Effect::Close);
                self.missed(gone, &mut effects);
            }
            Input::Text(ticket, text) => self.text(ticket, text, &mut effects),
            Input::Broke => {
                if let Some(l) = &mut self.listening {
                    l.partial = None;
                }
                if let Some(guard) = &mut self.guard {
                    guard.looking = None;
                    let over = guard.over.as_mut();
                    if over.is_some_and(|o| o.looking.take().is_some()) {
                        effects.push(Effect::GoOn);
                    }
                }
                for (_, what) in std::mem::take(&mut self.finals) {
                    let fault = "Speech recognition stopped at a fault of its own";
                    effects.push(Effect::Transcript(String::new()));
                    tell(what, Problem::new("failed", fault), &mut effects);
                }
            }
            Input::Tick => {}
        }
        self.finish_if_due(now, &mut effects);
        self.guard.take_if(|guard| now >= guard.until);
        self.settle_microphone(&mut effects);
        effects
    }

    /// Opens the microphone when something wants to hear, and closes it when nothing does.
    fn settle_microphone(&mut self, out: &mut Vec<Effect>) {
        let wanted = self.listening.is_some() || self.guard.is_some();
        match self.microphone {
            Microphone::Shut if wanted => {
                self.microphone = Microphone::Opening;
                out.push(Effect::Open);
            }
            Microphone::Opening | Microphone::Open if !wanted => {
                self.microphone = Microphone::Shut;
                out.push(Effect::Close);
            }
            Microphone::Failed if !wanted => self.microphone = Microphone::Shut,
            _ => {}
        }
    }

    /// The key for dictation, or for requests, went down.
    fn pressed(
        &mut self,
        now: Instant,
        voice: &mut dyn Voice,
        dictates: bool,
        at: Duration,
        out: &mut Vec<Effect>,
    ) {
        match &mut self.listening {
            None if dictates => {
                self.utterance += 1;
                out.push(Effect::Dictates(self.utterance));
                let what = For::Dictation(self.utterance, false);
                self.listen(now, voice, what, Some(at), out);
            }
            None => self.request(now, voice, Some(at), out),
            // The second tap.
            Some(l) if l.what.is_by(dictates) && l.held.is_none() => l.until = Some(now + TAIL),
            // The other key does nothing meanwhile.
            Some(_) => {}
        }
    }

    /// That key came up.
    fn let_go(&mut self, now: Instant, dictates: bool, at: Duration) {
        if let Some(l) = &mut self.listening
            && l.what.is_by(dictates)
            && let Some(down) = l.held.take()
        {
            if at.saturating_sub(down) >= HOLD {
                l.until = Some(now + TAIL);
            } else {
                l.speech.end_after(Some(PAUSE));
            }
        }
    }

    fn request(
        &mut self,
        now: Instant,
        voice: &mut dyn Voice,
        held: Option<Duration>,
        out: &mut Vec<Effect>,
    ) {
        self.utterance += 1;
        out.push(Effect::Began(self.utterance));
        self.listen(now, voice, For::Request(self.utterance), held, out);
    }

    fn listen(
        &mut self,
        now: Instant,
        voice: &mut dyn Voice,
        what: For,
        held: Option<Duration>,
        out: &mut Vec<Effect>,
    ) {
        // What was half said before is no part of it.
        voice.forget();
        let mut echoes = 0;
        if let Some(guard) = &mut self.guard {
            guard.speech.take();
            guard.unseen = 0;
            guard.cut = false;
            guard.looking = None;
            guard.next = None;
            // The key ended what skyarch said.
            echoes = match guard.over.take() {
                Some(_) => ECHOES,
                None => guard.echoes.min(ECHOES),
            };
            guard.echoes = 0;
        }
        // The person may try again what didn't work by itself.
        if self.microphone == Microphone::Failed {
            self.microphone = Microphone::Shut;
        }
        self.listening = Some(Listening {
            what,
            held,
            speech: Speech::new(held.is_none().then_some(PAUSE)),
            since: now,
            until: None,
            told: Duration::ZERO,
            partial: None,
            meter: Vec::new(),
            echoes,
        });
        out.push(Effect::Transcript(String::new()));
    }

    fn sound(
        &mut self,
        now: Instant,
        voice: &mut dyn Voice,
        samples: &[f32],
        out: &mut Vec<Effect>,
    ) {
        let Some(l) = &mut self.listening else {
            self.guard(voice, samples, out);
            return;
        };
        let echoes = l.echoes.min(samples.len());
        l.echoes -= echoes;
        let samples = &samples[echoes..];
        l.meter.extend_from_slice(samples);
        if l.meter.len() >= LEVEL {
            out.push(Effect::Level(level(&l.meter)));
            l.meter.clear();
        }
        if l.speech.hear(voice, samples) == Some(Edge::Ended) {
            l.until = Some(now);
        }
        let length = l.speech.length();
        if l.until.is_none() && l.partial.is_none() && length >= l.told + PARTIAL {
            l.told = length;
            self.ticket += 1;
            l.partial = Some(self.ticket);
            out.push(Effect::Recognise {
                ticket: self.ticket,
                sound: l.speech.sound().to_vec(),
                pass: Pass::Shown,
            });
        }
    }

    /// Listens for "stop" only: after each pause, and now and then in speech that has none.
    fn guard(&mut self, voice: &mut dyn Voice, samples: &[f32], out: &mut Vec<Effect>) {
        let Some(guard) = &mut self.guard else {
            return;
        };
        if let Some(over) = &mut guard.over {
            match over.hear(samples) {
                Heard::Nothing => {}
                Heard::Somebody => out.push(Effect::Hold),
                Heard::All(sound) => {
                    self.ticket += 1;
                    over.looking = Some(self.ticket);
                    out.push(Effect::Recognise {
                        ticket: self.ticket,
                        sound,
                        pass: Pass::Word,
                    });
                }
            }
            // The rest is of its own words.
            return;
        }
        let deaf = guard.echoes.min(samples.len());
        guard.echoes -= deaf;
        let samples = &samples[deaf..];
        if samples.is_empty() {
            return;
        }
        let ended = guard.speech.hear(voice, samples) == Some(Edge::Ended);
        if guard.speech.began() {
            guard.unseen += samples.len();
        }
        guard.cut |= guard.speech.keep_last(STOP_IN);
        let due = guard.unseen >= (STOP_EVERY.as_millis() * u128::from(RATE) / 1000) as usize;
        if ended {
            let start = std::mem::take(&mut guard.cut);
            guard.next = Some((guard.speech.take(), Cut { start, end: false }));
        } else if due {
            let start = guard.cut;
            guard.next = Some((guard.speech.sound().to_vec(), Cut { start, end: true }));
        } else {
            return;
        }
        guard.unseen = 0;
        self.look_for_stop(out);
    }

    /// Has the newest of what was said looked at for "stop", unless an earlier part still is.
    fn look_for_stop(&mut self, out: &mut Vec<Effect>) {
        if let Some(guard) = &mut self.guard
            && guard.looking.is_none()
            && let Some((sound, cut)) = guard.next.take()
        {
            self.ticket += 1;
            guard.looking = Some((self.ticket, cut));
            out.push(Effect::Recognise {
                ticket: self.ticket,
                sound,
                pass: Pass::Word,
            });
        }
    }

    /// The first ticket whose text is still waited for; what was given before it is of no use any more.
    pub fn oldest(&self) -> u32 {
        let guard = self.guard.as_ref().and_then(|g| g.looking).map(|l| l.0);
        let finals = self.finals.iter().map(|(ticket, _)| *ticket);
        let partial = self.listening.as_ref().and_then(|l| l.partial);
        let over = self.guard.as_ref().and_then(|g| g.over.as_ref());
        finals
            .chain(guard)
            .chain(over.and_then(|o| o.looking))
            .chain(partial)
            .min()
            .unwrap_or(self.ticket + 1)
    }

    /// Ends listening once it is all said, or for too long, or nothing was.
    fn finish_if_due(&mut self, now: Instant, out: &mut Vec<Effect>) {
        let Some(l) = &self.listening else {
            return;
        };
        let listened = now.saturating_duration_since(l.since);
        let silent = l.held.is_none() && !l.speech.began() && listened >= SILENCE;
        let said = l.until.is_some_and(|until| now >= until);
        if !(said || silent || listened >= LONGEST) {
            return;
        }
        let Some(mut l) = self.listening.take() else {
            return;
        };
        let sound = l.speech.take();
        if sound.is_empty() {
            self.nothing(l.what, out);
            return;
        }
        let what = match l.what {
            For::Request(_) if !said => For::Nobody,
            For::Dictation(number, _) => For::Dictation(number, !said),
            what => what,
        };
        self.ticket += 1;
        self.finals.push((self.ticket, what));
        out.push(Effect::Recognise {
            ticket: self.ticket,
            sound,
            pass: Pass::Whole,
        });
    }

    fn text(&mut self, ticket: u32, text: Result<String, String>, out: &mut Vec<Effect>) {
        // Of a sentence that is over since, the whole text comes.
        if let Some(l) = &mut self.listening
            && l.partial == Some(ticket)
        {
            l.partial = None;
            if let Ok(text) = text.map(|t| clean(&t))
                && !text.is_empty()
            {
                out.push(Effect::Transcript(text));
            }
            return;
        }
        // Of what was said over skyarch. Any word will do: whoever talks isn't listening to it.
        if let Some(guard) = &mut self.guard
            && let Some(over) = &mut guard.over
            && over.looking == Some(ticket)
        {
            over.looking = None;
            let text = text.map(|t| clean(&t)).unwrap_or_default();
            let whole = Cut {
                start: false,
                end: false,
            };
            let stop = says_stop(&text, &guard.language, whole);
            out.push(if stop || says_something(&text) {
                Effect::Over(text, stop)
            } else {
                over.bar *= 2.0;
                Effect::GoOn
            });
            return;
        }
        // Of listening for "stop": only the one that is waited for, as an older one was said to what ran
        // before. Anything else that was said is not for the agent, and forgotten here.
        if let Some(guard) = &mut self.guard
            && let Some((looking, cut)) = guard.looking
            && looking == ticket
        {
            guard.looking = None;
            if text.is_ok_and(|t| says_stop(&clean(&t), &guard.language, cut)) {
                guard.next = None;
                out.push(Effect::Stop);
            }
            self.look_for_stop(out);
            return;
        }
        let Some(at) = self.finals.iter().position(|(t, _)| *t == ticket) else {
            return;
        };
        let (_, what) = self.finals.remove(at);
        match text.map(|t| clean(&t)) {
            Ok(text) if text.is_empty() => self.nothing(what, out),
            Ok(text) => {
                out.push(Effect::Transcript(text.clone()));
                out.push(match what {
                    For::Request(number) => Effect::Heard(number, text),
                    For::Nobody => Effect::Missed(Problem::new(
                        "too-long",
                        "That was longer than a minute, so it isn't asked",
                    )),
                    For::Dictation(number, long) => Effect::Dictated(number, text, long),
                    For::Test(number) => Effect::Tested(number, Ok(text)),
                });
            }
            Err(why) => tell(what, Problem::new("failed", why), out),
        }
    }

    fn nothing(&self, what: For, out: &mut Vec<Effect>) {
        out.push(Effect::Transcript(String::new()));
        let problem = Problem::new("nothing-heard", "I didn't hear anything");
        tell(what, problem, out);
    }

    /// Listening came to nothing because of `problem`.
    fn missed(&mut self, problem: Problem, out: &mut Vec<Effect>) {
        if let Some(what) = self.listening.take().map(|l| l.what) {
            out.push(Effect::Transcript(String::new()));
            tell(what, problem, out);
        }
    }
}

fn tell(what: For, problem: Problem, out: &mut Vec<Effect>) {
    out.push(match what {
        For::Request(_) | For::Nobody | For::Dictation(..) => Effect::Missed(problem),
        For::Test(number) => Effect::Tested(number, Err(problem.words)),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyarch_voice::listen::FRAME;

    /// Takes a loud frame for speech.
    struct Loud;

    impl Voice for Loud {
        fn heard(&mut self, frame: &[f32]) -> f32 {
            frame[0]
        }
        fn forget(&mut self) {}
    }

    /// Ears with a clock of their own, that each frame of sound moves on.
    struct Room {
        ears: Ears,
        now: Instant,
        done: Vec<Effect>,
    }

    impl Room {
        fn new() -> Room {
            Room {
                ears: Ears::default(),
                now: Instant::now(),
                done: Vec::new(),
            }
        }

        fn tell(&mut self, input: Input) -> Vec<Effect> {
            let effects = self.ears.hear(self.now, &mut Loud, input);
            self.done.extend(effects.iter().cloned());
            effects
        }

        fn sound(&mut self, level: f32, milliseconds: u64) {
            for _ in 0..milliseconds / 32 {
                self.now += Duration::from_millis(32);
                self.tell(Input::Sound(vec![level; FRAME]));
            }
        }

        fn wait(&mut self, milliseconds: u64) {
            self.now += Duration::from_millis(milliseconds);
            self.tell(Input::Tick);
        }

        /// The ticket and sound of the whole texts asked for.
        fn whole(&self) -> Vec<(u32, usize)> {
            self.done
                .iter()
                .filter_map(|e| match e {
                    Effect::Recognise {
                        ticket,
                        sound,
                        pass: Pass::Whole | Pass::Word,
                    } => Some((*ticket, sound.len())),
                    _ => None,
                })
                .collect()
        }
    }

    const fn ms(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    #[test]
    fn a_key_held_to_talk_asks_once_it_comes_up() {
        let mut room = Room::new();
        assert!(room.tell(Input::Down(ms(1000))).contains(&Effect::Open));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.0, 300);
        room.sound(0.9, 1000);
        // Thinking, with the key held, ends nothing.
        room.sound(0.0, 3000);
        room.sound(0.9, 500);
        assert_eq!(room.ears.doing(), Doing::Listening);
        room.tell(Input::Up(ms(5800)));
        room.sound(0.9, 320);
        assert_eq!(room.ears.doing(), Doing::Recognising);
        assert!(room.done.contains(&Effect::Close));
        let [(ticket, _)] = room.whole()[..] else {
            panic!("{:?}", room.whole())
        };
        let effects = room.tell(Input::Text(ticket, Ok(" Open Firefox. ".into())));
        assert!(effects.contains(&Effect::Heard(1, "Open Firefox.".into())));
        assert_eq!(room.ears.doing(), Doing::Nothing);
    }

    #[test]
    fn after_a_tap_a_pause_ends_it_and_so_does_a_second_tap() {
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.tell(Input::Up(ms(120)));
        room.sound(0.0, 2000);
        room.sound(0.9, 600);
        room.sound(0.0, 600);
        room.sound(0.9, 600);
        assert!(room.whole().is_empty());
        room.sound(0.0, 1000);
        assert_eq!(room.whole().len(), 1);

        room.tell(Input::Down(ms(9000)));
        room.tell(Input::Opened(Ok(())));
        room.tell(Input::Up(ms(9100)));
        room.sound(0.9, 600);
        room.tell(Input::Down(ms(9900)));
        room.tell(Input::Up(ms(10_800)));
        room.sound(0.9, 256);
        assert_eq!(room.whole().len(), 2);
    }

    #[test]
    fn a_recogniser_that_breaks_down_leaves_nothing_waiting() {
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 1200);
        room.tell(Input::Up(ms(1200)));
        room.sound(0.9, 320);
        assert_eq!(room.ears.doing(), Doing::Recognising);
        let effects = room.tell(Input::Broke);
        let failed = |e: &Effect| matches!(e, Effect::Missed(p) if p.code == "failed");
        assert!(effects.iter().any(failed));
        assert_eq!(room.ears.doing(), Doing::Nothing);
    }

    #[test]
    fn nothing_said_asks_nothing() {
        let nothing = |room: &Room| {
            room.done
                .iter()
                .any(|e| matches!(e, Effect::Missed(p) if p.code == "nothing-heard"))
        };
        let mut room = Room::new();
        room.tell(Input::Start);
        room.tell(Input::Opened(Ok(())));
        room.sound(0.1, 7000);
        assert!(!nothing(&room));
        room.sound(0.1, 1200);
        assert!(nothing(&room) && room.whole().is_empty());

        // Held, and let go again; and sounds that are no words.
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.0, 640);
        room.tell(Input::Up(ms(700)));
        room.wait(250);
        assert!(nothing(&room));
        let mut room = Room::new();
        room.tell(Input::Start);
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 640);
        room.sound(0.0, 1000);
        let ticket = room.whole()[0].0;
        room.tell(Input::Text(ticket, Ok(" [BLANK_AUDIO] (music) ...".into())));
        assert!(nothing(&room));
        assert!(!room.done.iter().any(|e| matches!(e, Effect::Heard(..))));
    }

    #[test]
    fn what_is_too_long_is_shown_and_not_asked() {
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 61_000);
        // The key is still down, or its release got lost.
        assert!(room.done.contains(&Effect::Close));
        assert_eq!(room.ears.doing(), Doing::Recognising);
        let ticket = room.whole().last().unwrap().0;
        let effects = room.tell(Input::Text(ticket, Ok("and so on".into())));
        let [Effect::Transcript(text), Effect::Missed(problem)] = &effects[..] else {
            panic!("{effects:?}")
        };
        assert_eq!((text.as_str(), problem.code), ("and so on", "too-long"));
        assert_eq!(room.tell(Input::Up(ms(70_000))), []);
    }

    #[test]
    fn what_is_dictated_is_no_request() {
        let mut room = Room::new();
        let began = room.tell(Input::DictateDown(ms(1000)));
        assert!(began.contains(&Effect::Dictates(1)) && began.contains(&Effect::Open));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 1000);
        // The talk key is another one.
        room.tell(Input::Down(ms(1500)));
        room.tell(Input::Up(ms(2500)));
        room.sound(0.0, 640);
        assert_eq!(room.ears.doing(), Doing::Listening);
        room.tell(Input::DictateUp(ms(3000)));
        room.sound(0.0, 320);
        let ticket = room.whole()[0].0;
        let effects = room.tell(Input::Text(ticket, Ok(" Dear all, ".into())));
        assert!(effects.contains(&Effect::Dictated(1, "Dear all,".into(), false)));
        assert!(
            !room
                .done
                .iter()
                .any(|e| matches!(e, Effect::Heard(..) | Effect::Began(_)))
        );
        // Nor does the dictation key end a request.
        room.tell(Input::Down(ms(9000)));
        room.tell(Input::Up(ms(9100)));
        room.tell(Input::DictateDown(ms(9500)));
        room.wait(300);
        assert_eq!(room.ears.doing(), Doing::Listening);
    }

    #[test]
    fn dictation_with_nowhere_to_go_ends_and_too_long_a_one_is_told() {
        let mut room = Room::new();
        room.tell(Input::DictateDown(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 300);
        // Not another one's.
        room.tell(Input::EndDictation(7));
        assert_eq!(room.ears.doing(), Doing::Listening);
        let effects = room.tell(Input::EndDictation(1));
        assert!(effects.contains(&Effect::Close) && room.whole().is_empty());
        assert_eq!(room.tell(Input::DictateUp(ms(500))), []);

        room.tell(Input::DictateDown(ms(1000)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 61_000);
        let ticket = room.whole().last().unwrap().0;
        let effects = room.tell(Input::Text(ticket, Ok("and so on".into())));
        assert!(effects.contains(&Effect::Dictated(2, "and so on".into(), true)));
    }

    #[test]
    fn a_key_that_cant_be_followed_is_let_go() {
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 900);
        let effects = room.tell(Input::KeyGone);
        assert!(effects.contains(&Effect::Close));
        assert!(effects.iter().any(|e| matches!(e, Effect::Missed(_))));
        assert!(room.whole().is_empty());
        // After a tap it isn't needed.
        room.tell(Input::Down(ms(2000)));
        room.tell(Input::Opened(Ok(())));
        room.tell(Input::Up(ms(2100)));
        assert_eq!(room.tell(Input::KeyGone), []);
        assert_eq!(room.ears.doing(), Doing::Listening);
    }

    #[test]
    fn the_text_shows_while_more_is_said_one_at_a_time() {
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 3000);
        let quick: Vec<u32> = room
            .done
            .iter()
            .filter_map(|e| match e {
                Effect::Recognise {
                    ticket,
                    pass: Pass::Shown,
                    ..
                } => Some(*ticket),
                _ => None,
            })
            .collect();
        assert_eq!(quick.len(), 1);
        let effects = room.tell(Input::Text(quick[0], Ok(" open".into())));
        assert_eq!(effects, [Effect::Transcript("open".into())]);
        // One that comes when the key is up already isn't shown, nor asked.
        room.sound(0.9, 600);
        room.tell(Input::Up(ms(3700)));
        room.wait(300);
        assert_eq!(
            room.tell(Input::Text(quick[0] + 1, Ok("open the".into()))),
            []
        );
    }

    #[test]
    fn a_test_asks_nothing_and_says_what_went_wrong() {
        let mut room = Room::new();
        room.tell(Input::Test(4));
        room.tell(Input::Opened(Ok(())));
        assert_eq!(room.ears.doing(), Doing::Testing);
        // The talk key doesn't turn it into a request.
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Up(ms(900)));
        room.sound(0.9, 900);
        room.sound(0.0, 1000);
        assert!(
            room.done
                .iter()
                .any(|e| matches!(e, Effect::Level(l) if *l > 0.9))
        );
        let ticket = room.whole()[0].0;
        let effects = room.tell(Input::Text(ticket, Ok("hello".into())));
        assert!(effects.contains(&Effect::Tested(4, Ok("hello".into()))));

        room.tell(Input::Test(5));
        let gone = Problem::new("no-microphone", "There is no microphone");
        let effects = room.tell(Input::Opened(Err(gone)));
        assert!(effects.contains(&Effect::Tested(5, Err("There is no microphone".into()))));
        assert!(
            !room
                .done
                .iter()
                .any(|e| matches!(e, Effect::Heard(..) | Effect::Missed(_)))
        );
        assert_eq!(room.ears.doing(), Doing::Nothing);
    }

    /// Later than any of these tests lasts.
    fn later() -> Option<Watch> {
        at(Instant::now() + ms(3_600_000))
    }

    fn at(until: Instant) -> Option<Watch> {
        Some(Watch {
            until,
            language: "en".into(),
            over: false,
            after: false,
        })
    }

    /// A room where the agent works, and "stop" is listened for.
    fn guarded() -> Room {
        let mut room = Room::new();
        assert_eq!(room.tell(Input::Guard(later())), [Effect::Open]);
        room.tell(Input::Opened(Ok(())));
        assert_eq!(room.ears.doing(), Doing::Guarding);
        room
    }

    /// A room in which skyarch speaks and hears it, a little later and from two walls.
    struct Spoken {
        room: Room,
        seed: u32,
        played: Vec<f32>,
    }

    impl Spoken {
        fn new() -> Spoken {
            let mut room = Room::new();
            let over = later().map(|w| Watch { over: true, ..w });
            room.tell(Input::Guard(over));
            room.tell(Input::Opened(Ok(())));
            let mut spoken = Spoken {
                room,
                seed: 1,
                played: Vec::new(),
            };
            // Nothing of it is there yet, and then its first words.
            spoken.goes_on(0.0, 0.0, 500);
            spoken.goes_on(0.3, 0.0, 3000);
            assert_eq!(spoken.room.done.last(), Some(&Effect::Open));
            spoken
        }

        fn noise(&mut self) -> f32 {
            self.seed = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            (self.seed >> 16) as f32 / 32768.0 - 1.0
        }

        /// skyarch speaks as loud as `own`, and somebody else as loud as `person`.
        fn goes_on(&mut self, own: f32, person: f32, milliseconds: u64) {
            for _ in 0..milliseconds / 32 {
                let said: Vec<f32> = (0..FRAME).map(|_| self.noise() * own).collect();
                let from = self.played.len();
                self.played.extend_from_slice(&said);
                let late = |i: usize| i.checked_sub(FRAME).map_or(0.0, |i| self.played[i]);
                let echo: Vec<f32> = (from..from + FRAME)
                    .map(|i| late(i) * 0.4 + late(i.saturating_sub(300)) * 0.1)
                    .collect();
                let heard = echo.iter().map(|e| e + self.noise() * person).collect();
                self.room.now += Duration::from_millis(32);
                self.room.tell(Input::Played(said));
                self.room.tell(Input::Sound(heard));
            }
        }

        /// Somebody says something short; what it was made of it.
        fn over(&mut self, text: &str) -> Vec<Effect> {
            self.room.done.clear();
            self.goes_on(0.3, 0.1, 320);
            assert_eq!(self.room.done, [Effect::Hold]);
            self.goes_on(0.0, 0.0, 700);
            let [(ticket, sound)] = self.room.whole()[..] else {
                panic!("{:?}", self.room.done)
            };
            // With what came right before it.
            assert!(sound > samples(ms(1000)), "{sound}");
            assert_eq!(self.room.ears.oldest(), ticket);
            self.room.tell(Input::Text(ticket, Ok(text.into())))
        }
    }

    #[test]
    fn a_word_said_over_skyarch_ends_it_and_a_noise_doesnt() {
        let said = |text: &str, stop| [Effect::Over(text.into(), stop)];
        assert_eq!(Spoken::new().over("So."), said("So.", false));
        assert_eq!(Spoken::new().over("Stop! Stop!"), said("Stop! Stop!", true));
        let mut spoken = Spoken::new();
        assert_eq!(spoken.over("(coughs)"), [Effect::GoOn]);
        spoken.goes_on(0.3, 0.0, 2000);
        assert_eq!(spoken.over(" Thank you."), [Effect::GoOn]);
        spoken.goes_on(0.3, 0.0, 2000);
        // What makes noise again and again doesn't make it stutter.
        spoken.room.done.clear();
        spoken.goes_on(0.3, 0.2, 500);
        assert_eq!(spoken.room.done, []);
    }

    #[test]
    fn its_own_words_are_nobodys() {
        let mut spoken = Spoken::new();
        spoken.room.done.clear();
        for own in [0.4, 0.05, 0.0, 0.5, 0.0, 0.2] {
            spoken.goes_on(own, 0.001, 700);
        }
        assert_eq!(spoken.room.done, []);
        // Nor are they where the sound stumbles, one or the other.
        for (played, heard) in [(900, 0), (0, 85), (85, 170), (0, 700)] {
            spoken.goes_on(0.3, 0.0, 900);
            spoken.room.tell(Input::Played(vec![0.0; played]));
            spoken.room.tell(Input::Sound(vec![0.0; heard]));
            spoken.goes_on(0.3, 0.0, 900);
            assert_eq!(spoken.room.done, [], "{played}, {heard}");
        }
        // Somebody is still told from them.
        spoken.goes_on(0.3, 0.1, 320);
        assert_eq!(spoken.room.done, [Effect::Hold]);
    }

    #[test]
    fn who_goes_on_talking_over_skyarch_is_looked_at_before_the_end() {
        let mut spoken = Spoken::new();
        spoken.room.done.clear();
        spoken.goes_on(0.3, 0.2, 320);
        assert_eq!(spoken.room.done, [Effect::Hold]);
        spoken.goes_on(0.0, 0.2, 2400);
        assert_eq!(spoken.room.whole().len(), 1);
    }

    #[test]
    fn the_end_of_its_own_words_is_no_part_of_a_request() {
        let mut spoken = Spoken::new();
        spoken.room.tell(Input::Down(ms(9000)));
        let l = |s: &Spoken| s.room.ears.listening.as_ref().unwrap().echoes;
        assert_eq!(l(&spoken), ECHOES);
        spoken.goes_on(0.0, 0.0, 160);
        assert_eq!(l(&spoken), 0);
        let mut room = guarded();
        room.tell(Input::Down(ms(9000)));
        assert_eq!(room.ears.listening.as_ref().unwrap().echoes, 0);
    }

    #[test]
    fn a_test_that_nobody_waits_for_ends_and_nothing_else_does() {
        let stopped = Effect::Tested(4, Err("it was stopped".into()));
        let mut room = Room::new();
        room.tell(Input::Test(4));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 500);
        assert_eq!(room.tell(Input::EndTest(3)), []);
        assert_eq!(room.ears.doing(), Doing::Testing);
        let done = room.tell(Input::EndTest(4));
        assert!(done.contains(&stopped) && done.contains(&Effect::Close));
        assert_eq!(room.ears.doing(), Doing::Nothing);
        // While what it heard is made out.
        room.tell(Input::Test(4));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 500);
        room.sound(0.0, 1000);
        assert_eq!(room.ears.doing(), Doing::Recognising);
        assert!(room.tell(Input::EndTest(4)).contains(&stopped));
        assert_eq!(room.ears.doing(), Doing::Nothing);
        // A request goes on.
        room.tell(Input::Down(ms(9000)));
        assert_eq!(room.tell(Input::EndTest(4)), []);
        assert_eq!(room.ears.doing(), Doing::Listening);
    }

    #[test]
    fn stop_is_heard_while_something_runs_and_nothing_else_is() {
        let mut room = guarded();
        room.sound(0.0, 2000);
        assert!(room.whole().is_empty());
        room.sound(0.9, 500);
        room.sound(0.0, 320);
        let ticket = room.whole()[0].0;
        assert_eq!(
            room.tell(Input::Text(ticket, Ok(" Stop!".into()))),
            [Effect::Stop]
        );

        room.sound(0.9, 500);
        room.sound(0.0, 320);
        let ticket = room.whole()[1].0;
        assert_eq!(room.tell(Input::Text(ticket, Ok("Yes.".into()))), []);
        assert!(
            !room
                .done
                .iter()
                .any(|e| matches!(e, Effect::Heard(..) | Effect::Transcript(_)))
        );

        assert_eq!(room.tell(Input::Guard(None)), [Effect::Close]);
        assert_eq!(room.ears.doing(), Doing::Nothing);
    }

    #[test]
    fn the_end_of_an_answer_is_no_stop() {
        let mut room = Room::new();
        room.tell(Input::Guard(later().map(|w| Watch { after: true, ..w })));
        room.tell(Input::Opened(Ok(())));
        // Told again, as when a request begins to wait.
        room.sound(0.9, 300);
        room.tell(Input::Guard(later()));
        room.sound(0.9, 600);
        room.sound(0.0, 1000);
        assert!(room.whole().is_empty());
        // Then it hears as ever.
        room.sound(0.9, 500);
        room.sound(0.0, 320);
        let ticket = room.whole()[0].0;
        assert_eq!(
            room.tell(Input::Text(ticket, Ok("Stop.".into()))),
            [Effect::Stop]
        );
    }

    #[test]
    fn stop_is_looked_for_in_speech_without_a_pause() {
        let mut room = guarded();
        room.sound(0.9, 5000);
        // One at a time, and only the latest of it.
        assert_eq!(room.whole().len(), 1);
        room.tell(Input::Text(room.whole()[0].0, Ok("and in the news".into())));
        room.sound(0.9, 1500);
        let (ticket, length) = room.whole()[1];
        assert!(length <= RATE as usize * 4);
        let effects = room.tell(Input::Text(
            ticket,
            Ok("the weather. Stop! Tomorrow".into()),
        ));
        assert_eq!(effects, [Effect::Stop]);
    }

    #[test]
    fn a_busy_computer_looks_at_the_newest_only() {
        let mut room = guarded();
        room.sound(0.9, 6000);
        room.sound(0.0, 320);
        room.sound(0.9, 600);
        room.sound(0.0, 320);
        // One is worked out for all that time, and one waits: what was said last.
        let first = room.whole()[0].0;
        assert_eq!(room.whole().len(), 1);
        let effects = room.tell(Input::Text(first, Ok("and now".into())));
        let [Effect::Recognise { ticket, sound, .. }] = &effects[..] else {
            panic!("{effects:?}")
        };
        assert!(sound.len() < RATE as usize * 3 / 2);
        assert_eq!(room.ears.oldest(), *ticket);
        assert_eq!(room.tell(Input::Text(*ticket, Ok("so".into()))), []);
        assert_eq!(room.whole().len(), 2);
    }

    #[test]
    fn a_stop_from_before_stops_nothing_later() {
        let mut room = guarded();
        room.sound(0.9, 500);
        room.sound(0.0, 320);
        let old = room.whole()[0].0;
        room.tell(Input::Guard(None));
        assert!(room.ears.oldest() > old);
        room.tell(Input::Guard(later()));
        assert_eq!(room.tell(Input::Text(old, Ok("Stop!".into()))), []);
    }

    #[test]
    fn a_request_uses_the_microphone_that_listens_for_stop() {
        let mut room = guarded();
        room.sound(0.9, 300);
        let effects = room.tell(Input::Down(ms(0)));
        assert!(!effects.contains(&Effect::Open));
        room.sound(0.9, 1000);
        room.tell(Input::Up(ms(1000)));
        room.wait(250);
        assert!(!room.done.contains(&Effect::Close));
        assert_eq!(room.ears.doing(), Doing::Recognising);
        let ticket = room.whole()[0].0;
        let effects = room.tell(Input::Text(ticket, Ok("open it".into())));
        assert!(effects.contains(&Effect::Heard(1, "open it".into())));
        assert_eq!(room.ears.doing(), Doing::Guarding);
    }

    #[test]
    fn a_window_that_cuts_a_sentence_makes_no_stop() {
        let mut room = guarded();
        let newest = |room: &Room| room.whole().last().unwrap().0;
        // A pause ends it: said in full.
        room.sound(0.9, 1000);
        room.sound(0.0, 320);
        let said = |text: &str| Ok(text.to_owned());
        let effects = room.tell(Input::Text(newest(&room), said("It rains. Stop.")));
        assert!(effects.contains(&Effect::Stop));
        // On and on: no window but the first begins with the speech, and none ends with it.
        room.sound(0.9, 2048);
        let effects = room.tell(Input::Text(newest(&room), said("It rains. Stop.")));
        assert_eq!(effects, []);
        room.sound(0.9, 4096);
        room.tell(Input::Text(newest(&room), said("and so on and")));
        let cut = said("stop. Then we go to");
        assert_eq!(room.tell(Input::Text(newest(&room), cut)), []);
        room.sound(0.9, 2048);
        let effects = room.tell(Input::Text(newest(&room), said("Rain. Stop! Then we")));
        assert!(effects.contains(&Effect::Stop));
        // The end of long speech, with a pause: its beginning is cut still.
        room.sound(0.9, 2048);
        room.tell(Input::Text(newest(&room), said("go")));
        room.sound(0.0, 320);
        let cut = said("stop. Then we go home.");
        assert_eq!(room.tell(Input::Text(newest(&room), cut)), []);
    }

    #[test]
    fn listening_for_stop_ends_by_itself() {
        let mut room = Room::new();
        let until = room.now + ms(5000);
        room.tell(Input::Guard(at(until)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 4000);
        assert_eq!(room.ears.doing(), Doing::Guarding);
        room.wait(1100);
        assert_eq!(room.ears.doing(), Doing::Nothing);
        assert_eq!(room.done.last(), Some(&Effect::Close));
        // Something else runs: a while longer, with the same microphone.
        room.tell(Input::Guard(at(room.now + ms(2000))));
        room.tell(Input::Opened(Ok(())));
        assert_eq!(room.tell(Input::Guard(at(room.now + ms(9000)))), []);
        room.wait(5000);
        assert_eq!(room.ears.doing(), Doing::Guarding);
    }

    #[test]
    fn a_microphone_that_cant_be_opened_is_not_asked_for_again_and_again() {
        let mut room = Room::new();
        room.tell(Input::Guard(later()));
        let gone = || Problem::new("no-microphone", "There is no microphone");
        assert_eq!(room.tell(Input::Opened(Err(gone()))), []);
        room.wait(1000);
        assert_eq!(room.done.iter().filter(|e| **e == Effect::Open).count(), 1);
        // The person asks for it themselves, and learns why not.
        assert!(room.tell(Input::Down(ms(0))).contains(&Effect::Open));
        let effects = room.tell(Input::Opened(Err(gone())));
        assert!(effects.iter().any(|e| matches!(e, Effect::Missed(_))));
        room.tell(Input::Guard(None));
        assert_eq!(room.tell(Input::Guard(later())), [Effect::Open]);
    }

    #[test]
    fn a_microphone_that_is_unplugged_is_closed() {
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 900);
        let effects = room.tell(Input::Lost);
        assert!(effects.contains(&Effect::Close));
        assert!(effects.iter().any(|e| matches!(e, Effect::Missed(_))));
        // The same while only "stop" is listened for; and it isn't opened again by itself.
        let mut room = guarded();
        assert_eq!(room.tell(Input::Lost), [Effect::Close]);
        room.wait(1000);
        assert_eq!(room.done.iter().filter(|e| **e == Effect::Open).count(), 1);
    }

    #[test]
    fn cancelled_is_forgotten() {
        let mut room = Room::new();
        room.tell(Input::Down(ms(0)));
        room.tell(Input::Opened(Ok(())));
        room.sound(0.9, 900);
        room.tell(Input::Up(ms(1000)));
        room.wait(300);
        let ticket = room.whole()[0].0;
        room.tell(Input::Cancel);
        assert_eq!(room.tell(Input::Text(ticket, Ok("delete it".into()))), []);
        assert_eq!(room.ears.doing(), Doing::Nothing);
    }

    #[test]
    fn only_words_are_left() {
        assert_eq!(clean(" (coughs) open  it [noise]"), "open it");
        assert_eq!(clean(" ... "), "");
        assert_eq!(clean("♪ la la ♪"), "la la");
    }
}
