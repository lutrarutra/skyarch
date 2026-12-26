//! *Set up skyarch*, the window of the first login: its pages, what of them is done, which one it
//! opens on, and when it opens by itself.
//!
//! What is done is read from the system each time ([`Facts`]). Only what can't be read is kept
//! ([`Remembered`], the GSettings of `ai.skyarch.Setup`).

use skyarch_nvidia::State;
use skyarch_system::Error;
use skyarch_system::voice::{Now, Standing as Can};

use crate::disclaimer;
use crate::flow::{Flow, Page, Standing};

/// Raised when a release adds a page worth showing to people who have been through the setup.
pub const VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SetupPage {
    /// What to know before using skyarch, agreed to.
    Disclaimer,
    /// The welcome, and the network if there is none.
    Network,
    Agents,
    Model,
    Speech,
    Voice,
    /// Approvals and the kill switch, tried once.
    Safety,
    /// The tour of the basic shortcuts.
    Shortcuts,
    /// NVIDIA's driver: only on a computer where there is something to say of it. Late, as it needs a restart.
    Graphics,
    Ready,
}

use SetupPage::{
    Agents, Disclaimer, Graphics, Model, Network, Ready, Safety, Shortcuts, Speech, Voice,
};

impl Page for SetupPage {
    const ALL: &'static [SetupPage] = &[
        Disclaimer, Network, Agents, Model, Speech, Voice, Safety, Shortcuts, Graphics, Ready,
    ];

    fn id(self) -> &'static str {
        match self {
            Disclaimer => "disclaimer",
            Network => "network",
            Agents => "agents",
            Model => "model",
            Speech => "speech",
            Voice => "voice",
            Safety => "safety",
            Shortcuts => "shortcuts",
            Graphics => "graphics",
            Ready => "ready",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Disclaimer => "Please read",
            Network => "Welcome",
            Agents => "Agents",
            Model => "Model",
            Speech => "Speech",
            Voice => "Voice",
            Safety => "Staying in charge",
            Shortcuts => "Shortcuts",
            Graphics => "Graphics",
            Ready => "Ready",
        }
    }
}

impl SetupPage {
    /// The version of the setup that brought it.
    fn since(self) -> u32 {
        match self {
            Shortcuts => 2,
            // The disclaimer goes by its own version.
            _ => 1,
        }
    }

    /// Whether it gets something from the network, so that it can wait for one.
    fn needs_network(self) -> bool {
        matches!(self, Agents | Model | Speech | Voice | Graphics)
    }
}

/// What the system says; None while it hasn't said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    /// The internet answers.
    pub online: Option<bool>,
    /// An agent other than skyarch's own is installed and signed in.
    pub agent: Option<bool>,
    /// skyarch's own agent has a model.
    pub model: Option<bool>,
    /// Hearing, and speaking.
    pub speech: Option<Can>,
    pub voice: Option<Can>,
    /// NVIDIA's driver. Known from the start: it is read from files.
    pub graphics: Driver,
}

/// How it is with NVIDIA's driver, as far as there is something to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Driver {
    /// No such card, or it has its driver: the page isn't there.
    #[default]
    Settled,
    Offered,
    /// Installed, and used from the next start on.
    Restart,
    /// Arch has none for this card any more.
    TooOld,
    /// Arch has none ready for this kernel.
    OtherKernel,
}

impl Driver {
    /// Of this computer.
    pub fn here() -> Driver {
        Driver::of(&skyarch_nvidia::state())
    }

    pub fn of(state: &State) -> Driver {
        match state {
            State::Nothing | State::Used => Driver::Settled,
            State::Missing(_) => Driver::Offered,
            State::Unused => Driver::Restart,
            State::TooOld => Driver::TooOld,
            State::OtherKernel => Driver::OtherKernel,
        }
    }
}

impl Facts {
    /// Whether this computer has `page`.
    pub fn has(&self, page: SetupPage) -> bool {
        page != Graphics || self.graphics != Driver::Settled
    }

    /// Whether everything has been said: the window doesn't open on a page that is done.
    pub fn all_known(&self) -> bool {
        self.online.is_some()
            && self.agent.is_some()
            && self.model.is_some()
            && self.speech.is_some()
            && self.voice.is_some()
    }

    /// What the daemon said of its voice. What was known stays while it doesn't run, as in the
    /// lesson.
    pub fn voice_told(&mut self, now: Result<&Now, &Error>) {
        (self.speech, self.voice) = match now {
            Ok(now) => (Some(now.hearing_stands()), Some(now.speaking_stands())),
            Err(Error::Missing(_)) => return,
            Err(_) => (Some(Can::Unable), Some(Can::Unable)),
        };
    }
}

/// What is kept from one login to the next.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Remembered {
    /// The version of the setup that was finished; 0 until then.
    pub finished: u32,
    /// The pages not to stop at again before it is finished.
    pub skipped: Vec<String>,
    /// The lesson was done.
    pub learned: bool,
    /// The pages skipped for want of a network, to be offered once when there is one.
    pub when_online: Vec<String>,
    /// The version of the disclaimer that the person agreed to; 0 until then.
    pub agreed: u32,
    /// The tour of the shortcuts was gone through.
    pub toured: bool,
}

impl Remembered {
    /// Whether the person agreed to the disclaimer as it is now.
    pub fn has_agreed(&self) -> bool {
        self.agreed >= disclaimer::VERSION
    }

    fn has_skipped(&self, page: SetupPage) -> bool {
        self.skipped.iter().any(|id| id == page.id())
    }

    /// The person pressed Skip on `page`. The lesson can only be put off, which isn't kept: the
    /// window opens again on it. The disclaimer can't be skipped at all.
    pub fn skip(&mut self, page: SetupPage, online: bool) {
        if matches!(page, Disclaimer | Safety | Ready) {
            return;
        }
        add(&mut self.skipped, page);
        if !online && page.needs_network() {
            add(&mut self.when_online, page);
        }
    }

    /// The person set `page` up after all.
    pub fn settle(&mut self, page: SetupPage) {
        self.skipped.retain(|id| id != page.id());
        self.when_online.retain(|id| id != page.id());
    }

    /// The person closed the last page. Without the lesson the setup isn't finished, but all the
    /// rest is: the window opens again on the lesson alone.
    pub fn finish(&mut self) {
        if self.learned {
            self.finished = self.finished.max(VERSION);
            return;
        }
        for page in SetupPage::ALL {
            // One that wasn't shown may be for a card that is put in later.
            if !matches!(page, Disclaimer | Safety | Graphics | Ready) {
                add(&mut self.skipped, *page);
            }
        }
    }

    /// The pages to offer now that there may be a network, once: they are forgotten with this. Not
    /// before the setup is finished, since the window opens by itself until then.
    pub fn take_offer(&mut self, facts: &Facts) -> Vec<SetupPage> {
        if self.finished == 0 || facts.online != Some(true) || !facts.all_known() {
            return Vec::new();
        }
        std::mem::take(&mut self.when_online)
            .iter()
            .filter_map(|id| SetupPage::parse(id))
            .filter(|page| reading(*page, facts) == Standing::Open)
            .collect()
    }
}

fn add(list: &mut Vec<String>, page: SetupPage) {
    if !list.iter().any(|id| id == page.id()) {
        list.push(page.id().to_owned());
    }
}

/// What the system says of `page`, whatever the person skipped.
fn reading(page: SetupPage, facts: &Facts) -> Standing {
    let done = |fact: Option<bool>| {
        if fact == Some(true) {
            Standing::Done
        } else {
            Standing::Open
        }
    };
    let can = |can: Option<Can>| match can {
        None | Some(Can::Open) => Standing::Open,
        Some(Can::Unable) => Standing::Unable,
        Some(Can::Settled) => Standing::Done,
    };
    match page {
        Network => done(facts.online),
        Agents => done(facts.agent),
        Model => done(facts.model),
        Speech => can(facts.speech),
        Voice => can(facts.voice),
        Graphics => match facts.graphics {
            Driver::Offered => Standing::Open,
            Driver::Restart => Standing::Done,
            Driver::Settled | Driver::TooOld | Driver::OtherKernel => Standing::Unable,
        },
        Disclaimer | Safety | Shortcuts | Ready => Standing::Open,
    }
}

/// How `page` stands.
pub fn standing(page: SetupPage, facts: &Facts, remembered: &Remembered) -> Standing {
    match reading(page, facts) {
        Standing::Open if page == Safety && remembered.learned => Standing::Done,
        Standing::Open if page == Disclaimer && remembered.has_agreed() => Standing::Done,
        Standing::Open if page == Shortcuts && remembered.toured => Standing::Done,
        Standing::Open if !matches!(page, Disclaimer | Safety) && remembered.has_skipped(page) => {
            Standing::Skipped
        }
        said => said,
    }
}

/// Whether the window opens when the shell starts. `medium`: this is the live medium, where
/// nothing that is set up stays.
pub fn opens_by_itself(remembered: &Remembered, medium: bool) -> bool {
    !medium && (remembered.finished < VERSION || !remembered.has_agreed())
}

/// Whether the window opens on the driver alone, for who has been through the setup: the card or skyarch's page for it
/// is new. That is once: the person is taken to have skipped it when it opens.
pub fn offers_driver(remembered: &mut Remembered, driver: Driver) -> bool {
    let offers = driver == Driver::Offered && !remembered.has_skipped(Graphics);
    if offers {
        add(&mut remembered.skipped, Graphics);
    }
    offers
}

/// One opening of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    pub flow: Flow<SetupPage>,
    /// The pages that Next goes past: they were done or skipped before.
    passed: Vec<SetupPage>,
}

impl Opening {
    /// The window as it opens now: on the first page neither done nor skipped; after a release
    /// with new pages, on those; and once all has been set up, on everything from the start. The disclaimer
    /// comes before all else until it is agreed to, and is alone where only that is missing.
    pub fn new(facts: &Facts, remembered: &Remembered) -> Opening {
        let all: Vec<SetupPage> = SetupPage::ALL
            .iter()
            .copied()
            .filter(|page| facts.has(*page))
            .collect();
        if remembered.finished >= VERSION && !remembered.has_agreed() {
            return Opening::of(&[Disclaimer]);
        }
        if remembered.finished >= VERSION {
            return Opening::through(all, Network, Vec::new());
        }
        if remembered.finished > 0 {
            let new = |page: &SetupPage| match page {
                Disclaimer => !remembered.has_agreed(),
                Ready => true,
                page => page.since() > remembered.finished,
            };
            let pages: Vec<SetupPage> = all.into_iter().filter(new).collect();
            let first = pages[0];
            return Opening::through(pages, first, Vec::new());
        }
        let stands = |page: SetupPage| standing(page, facts, remembered);
        // Nothing is dealt with yet but what was there from the beginning, and the disclaimer; then what can't
        // be set up says so in its place.
        let fresh = remembered.skipped.is_empty()
            && !remembered.learned
            && all.iter().all(|page| {
                matches!(page, Disclaimer | Network | Graphics) || stands(*page) != Standing::Done
            });
        if fresh {
            let first = if remembered.has_agreed() {
                Network
            } else {
                Disclaimer
            };
            return Opening::through(all, first, Vec::new());
        }
        let passed: Vec<SetupPage> = all
            .iter()
            .copied()
            .filter(|page| stands(*page) != Standing::Open)
            .collect();
        let start = all
            .iter()
            .copied()
            .find(|page| !passed.contains(page))
            .unwrap_or(Ready);
        Opening::through(all, start, passed)
    }

    /// These `pages` alone, whatever is done: one, as the settings link to it, or several, and
    /// then what came of them.
    pub fn of(pages: &[SetupPage]) -> Opening {
        let mut pages = pages.to_vec();
        if pages.len() != 1 && !pages.contains(&Ready) {
            pages.push(Ready);
        }
        let first = pages[0];
        Opening::through(pages, first, Vec::new())
    }

    fn through(pages: Vec<SetupPage>, start: SetupPage, passed: Vec<SetupPage>) -> Opening {
        Opening {
            flow: Flow::new(pages, start).expect("there is always a page"),
            passed,
        }
    }

    /// Goes on: false on the last page.
    pub fn advance(&mut self) -> bool {
        let passed = &self.passed;
        self.flow.advance(|page| passed.contains(&page))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A computer just installed, with a network and a microphone, and nothing set up.
    const NEW: Facts = Facts {
        online: Some(true),
        agent: Some(false),
        model: Some(false),
        speech: Some(Can::Open),
        voice: Some(Can::Open),
        graphics: Driver::Settled,
    };

    /// Somebody who agreed to the disclaimer, and did nothing else.
    fn agreed() -> Remembered {
        Remembered {
            agreed: disclaimer::VERSION,
            ..Remembered::default()
        }
    }

    /// The pages of a computer without an NVIDIA card, or with its driver.
    fn usual() -> Vec<SetupPage> {
        let all = SetupPage::ALL.iter().copied();
        all.filter(|page| *page != Graphics).collect()
    }

    fn pages(opening: &mut Opening) -> Vec<SetupPage> {
        let mut pages = vec![opening.flow.page()];
        while opening.advance() {
            pages.push(opening.flow.page());
        }
        pages
    }

    #[test]
    fn the_first_login_goes_through_everything() {
        let nothing = Remembered::default();
        assert!(opens_by_itself(&nothing, false));
        assert!(!opens_by_itself(&nothing, true), "not on the medium");
        for online in [true, false] {
            let facts = Facts {
                online: Some(online),
                ..NEW
            };
            assert_eq!(pages(&mut Opening::new(&facts, &nothing)), usual());
        }
        // Voice isn't in this skyarch: its pages say so.
        let facts = Facts {
            speech: Some(Can::Unable),
            voice: Some(Can::Unable),
            ..NEW
        };
        assert_eq!(pages(&mut Opening::new(&facts, &nothing)), usual());
    }

    #[test]
    fn after_a_restart_it_goes_on_where_something_is_left() {
        let mut remembered = agreed();
        remembered.skip(Model, true);
        let facts = Facts {
            agent: Some(true),
            ..NEW
        };
        let mut opening = Opening::new(&facts, &remembered);
        assert_eq!(
            pages(&mut opening),
            [Speech, Voice, Safety, Shortcuts, Ready]
        );
        // All pages are there to go to, also those that were passed.
        assert!(opening.flow.go(Model));
        // Downloaded since, in the settings; and the agent was signed out.
        let facts = Facts {
            model: Some(true),
            ..NEW
        };
        let mut opening = Opening::new(&facts, &remembered);
        assert_eq!(
            pages(&mut opening),
            [Agents, Speech, Voice, Safety, Shortcuts, Ready]
        );
    }

    #[test]
    fn without_a_microphone_speech_is_passed() {
        let facts = Facts {
            agent: Some(true),
            model: Some(true),
            speech: Some(Can::Unable),
            ..NEW
        };
        let mut opening = Opening::new(&facts, &agreed());
        assert_eq!(pages(&mut opening), [Voice, Safety, Shortcuts, Ready]);
    }

    #[test]
    fn a_daemon_that_does_not_run_says_nothing_of_its_voice() {
        let missing = Error::Missing("The skyarch daemon".into());
        let mut facts = Facts {
            speech: None,
            voice: None,
            ..NEW
        };
        facts.voice_told(Err(&missing));
        assert!(!facts.all_known());
        // No microphone, a voice to download.
        let mut now = Now::default();
        now.hearing.code = "no-microphone".into();
        now.speaking.code = "no-voice".into();
        facts.voice_told(Ok(&now));
        let told = (Some(Can::Unable), Some(Can::Open));
        assert_eq!((facts.speech, facts.voice), told);
        facts.voice_told(Err(&missing));
        assert_eq!((facts.speech, facts.voice), told, "stopped for a moment");
        // A daemon that has no voice.
        facts.voice_told(Err(&Error::Failed("It can't be spoken to yet.".into())));
        assert_eq!(
            (facts.speech, facts.voice),
            (Some(Can::Unable), Some(Can::Unable))
        );
        assert!(facts.all_known());
    }

    #[test]
    fn a_lesson_put_off_comes_again_alone() {
        let mut remembered = agreed();
        for page in SetupPage::ALL {
            remembered.skip(*page, true);
        }
        remembered.finish();
        assert_eq!(remembered.finished, 0);
        assert!(opens_by_itself(&remembered, false));
        // Whatever else has changed: no network at this login, say.
        let facts = Facts {
            online: Some(false),
            ..NEW
        };
        let mut opening = Opening::new(&facts, &remembered);
        assert_eq!(pages(&mut opening), [Safety, Ready]);
        remembered.learned = true;
        remembered.finish();
        assert!(!opens_by_itself(&remembered, false));
        // By hand it shows everything again, from the welcome on.
        let mut again = Opening::new(&facts, &remembered);
        assert!(again.flow.can_go_back(), "the disclaimer can be read again");
        assert_eq!(pages(&mut again), usual()[1..]);
    }

    #[test]
    fn one_page_can_be_opened_alone() {
        assert_eq!(pages(&mut Opening::of(&[Speech])), [Speech]);
        assert_eq!(
            pages(&mut Opening::of(&[Agents, Speech])),
            [Agents, Speech, Ready]
        );
        assert_eq!(SetupPage::parse("speech"), Some(Speech));
    }

    #[test]
    fn what_was_skipped_without_a_network_is_offered_once() {
        let offline = Facts {
            online: Some(false),
            ..NEW
        };
        let mut remembered = Remembered {
            learned: true,
            ..Remembered::default()
        };
        remembered.skip(Network, false);
        remembered.skip(Agents, false);
        remembered.skip(Model, false);
        remembered.skip(Voice, true);
        assert!(remembered.take_offer(&NEW).is_empty(), "it opens by itself");
        remembered.finish();
        assert!(remembered.take_offer(&offline).is_empty());
        let still_asking = Facts { agent: None, ..NEW };
        assert!(remembered.take_offer(&still_asking).is_empty());
        let facts = Facts {
            model: Some(true),
            ..NEW
        };
        // Not the model, which came from a USB drive, nor what was skipped for no such reason.
        assert_eq!(remembered.take_offer(&facts), [Agents]);
        assert!(remembered.take_offer(&facts).is_empty());
    }

    #[test]
    fn setting_a_page_up_after_all_forgets_that_it_was_skipped() {
        let mut remembered = agreed();
        remembered.skip(Agents, false);
        assert_eq!(standing(Agents, &NEW, &remembered), Standing::Skipped);
        remembered.settle(Agents);
        assert_eq!(remembered, agreed());
        // Done counts for more than skipped.
        remembered.skip(Model, true);
        let facts = Facts {
            model: Some(true),
            ..NEW
        };
        assert_eq!(standing(Model, &facts, &remembered), Standing::Done);
    }

    #[test]
    fn the_disclaimer_comes_first_and_cant_be_skipped() {
        let mut remembered = Remembered::default();
        remembered.skip(Disclaimer, true);
        assert_eq!(remembered, Remembered::default());
        // Whatever else was done or skipped.
        remembered.skip(Agents, true);
        remembered.learned = true;
        let mut opening = Opening::new(&NEW, &remembered);
        assert_eq!(opening.flow.page(), Disclaimer);
        assert!(opening.advance() && opening.flow.page() == Model);
        // Agreed to before a restart, it isn't asked again.
        remembered.agreed = disclaimer::VERSION;
        assert_eq!(Opening::new(&NEW, &remembered).flow.page(), Model);
        assert_eq!(Opening::new(&NEW, &agreed()).flow.page(), Network);
    }

    #[test]
    fn other_words_are_shown_again_and_alone() {
        let mut remembered = Remembered {
            finished: VERSION,
            learned: true,
            agreed: disclaimer::VERSION,
            ..Remembered::default()
        };
        assert!(!opens_by_itself(&remembered, false));
        remembered.agreed -= 1;
        assert!(opens_by_itself(&remembered, false));
        assert!(!opens_by_itself(&remembered, true), "not on the medium");
        assert_eq!(pages(&mut Opening::new(&NEW, &remembered)), [Disclaimer]);
    }

    #[test]
    fn who_was_through_the_first_setup_gets_what_is_new() {
        let mut remembered = Remembered {
            finished: 1,
            learned: true,
            ..Remembered::default()
        };
        assert!(opens_by_itself(&remembered, false));
        assert_eq!(
            pages(&mut Opening::new(&NEW, &remembered)),
            [Disclaimer, Shortcuts, Ready]
        );
        remembered.agreed = disclaimer::VERSION;
        assert_eq!(
            pages(&mut Opening::new(&NEW, &remembered)),
            [Shortcuts, Ready]
        );
        remembered.finish();
        assert!(!opens_by_itself(&remembered, false));
    }

    #[test]
    fn the_tour_can_be_skipped_or_done() {
        let mut remembered = agreed();
        remembered.skip(Shortcuts, true);
        assert_eq!(standing(Shortcuts, &NEW, &remembered), Standing::Skipped);
        remembered.toured = true;
        assert_eq!(standing(Shortcuts, &NEW, &remembered), Standing::Done);
    }

    #[test]
    fn the_driver_is_offered_where_there_is_a_card_for_it() {
        let with = |graphics| Facts { graphics, ..NEW };
        let first = |graphics| pages(&mut Opening::new(&with(graphics), &agreed()));
        assert!(!first(Driver::Settled).contains(&Graphics));
        for driver in [
            Driver::Offered,
            Driver::Restart,
            Driver::TooOld,
            Driver::OtherKernel,
        ] {
            assert_eq!(first(driver), SetupPage::ALL[1..], "{driver:?}");
        }
        // Skipped, it isn't stopped at again, and after a restart with it the page is gone.
        let mut remembered = agreed();
        remembered.skip(Agents, true);
        let left = |remembered: &Remembered, driver| {
            pages(&mut Opening::new(&with(driver), remembered)).contains(&Graphics)
        };
        assert!(left(&remembered, Driver::Offered));
        assert!(!left(&remembered, Driver::Settled));
        remembered.skip(Graphics, true);
        assert!(!left(&remembered, Driver::Offered));
    }

    #[test]
    fn a_card_that_comes_later_opens_the_page_once() {
        let mut remembered = agreed();
        remembered.learned = true;
        remembered.finish();
        assert!(!offers_driver(&mut remembered, Driver::Settled));
        assert!(!offers_driver(&mut remembered, Driver::TooOld));
        assert!(offers_driver(&mut remembered, Driver::Offered));
        assert!(!offers_driver(&mut remembered, Driver::Offered));
        // Also for who put the lesson off when there was no card.
        let mut remembered = agreed();
        remembered.finish();
        assert!(offers_driver(&mut remembered, Driver::Offered));
    }
}
