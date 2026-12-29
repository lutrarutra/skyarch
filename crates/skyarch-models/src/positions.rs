//! How each model gives positions on a screenshot: in thousandths of it, or in its pixels. Asked for the wrong ones, a
//! model that sees well clicks beside everything, and nothing but its clicks tells.
//!
//! What holds, the first there is of: what the person chose, what a check found on this very copy, what skyarch's own
//! tests found ([`skyarch_model::tested`]), what the service's models all do, and thousandths. The first two are in the
//! catalog.
//!
//! The check ([`check`]) asks the model to click known places on a few screens, in thousandths and in pixels, and counts
//! what it hits. The screens are invented programs drawn for it (dev/positions), so nothing of the person's is sent.
//! A model that manages both is asked once more without a word on it: what it gives then it learned, and in the other it
//! slips now and then. That alone would be no shorter way: some models mix the two when nobody says which.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skyarch_model::{Coordinates, Error as Unanswered, Profile, Turn, TurnModel, tested};

use crate::{Api, Catalog, Error, OPENAI, Paths, Result, Server};

/// What the catalog has of a model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// The person's choice. None: as skyarch finds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<Coordinates>,
    /// What the last check found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
}

/// How many places a model hit when it was asked in each way, of `of`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    pub thousandths: u32,
    pub pixels: u32,
    pub of: u32,
    /// Of one that hit in both ways: what its answers were when it wasn't told which to give, thousandths and pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untold: Option<(u32, u32)>,
}

/// What a check comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Found {
    Thousandths,
    Pixels,
    /// It does as it is asked, and gives now one and now the other when it isn't.
    Either,
    /// It hit too little to tell.
    Unclear,
}

/// By how many places the better way has to lead.
const LEAD: u32 = 2;
/// Leading by so many, the rest needn't be asked.
const CLEAR: u32 = 4;

impl Checked {
    pub fn found(&self) -> Found {
        let (more, fewer) = (
            self.thousandths.max(self.pixels),
            self.thousandths.min(self.pixels),
        );
        // Of a check that stopped early, as one way was clear.
        let enough = (self.of * 2).div_ceil(5);
        if more >= enough.max(LEAD) && more - fewer >= LEAD {
            return match self.thousandths > self.pixels {
                true => Found::Thousandths,
                false => Found::Pixels,
            };
        }
        if !self.is_both() {
            return Found::Unclear;
        }
        match self.untold {
            Some((thousandths, pixels)) if thousandths >= pixels + CLEAR => Found::Thousandths,
            Some((thousandths, pixels)) if pixels >= thousandths + CLEAR => Found::Pixels,
            _ => Found::Either,
        }
    }

    /// Whether it hits most, asked in either way.
    fn is_both(&self) -> bool {
        let fewer = self.thousandths.min(self.pixels);
        fewer > 0 && fewer * 5 >= self.of * 4 && self.thousandths.abs_diff(self.pixels) < LEAD
    }

    fn coordinates(&self) -> Option<Coordinates> {
        match self.found() {
            Found::Thousandths => Some(Coordinates::Thousandths),
            Found::Pixels => Some(Coordinates::Pixels),
            Found::Either | Found::Unclear => None,
        }
    }
}

/// Why it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// The person chose it.
    Person,
    /// A check of this copy found it.
    Check,
    /// skyarch's makers tested the model.
    Tested,
    /// All models of its service do.
    Service,
    /// Most models do, and nobody looked.
    Guess,
}

/// How a model is asked for positions, and all that the settings show of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Positions {
    pub used: Coordinates,
    pub by: By,
    /// What holds when the person chooses nothing.
    pub automatic: Coordinates,
    pub checked: Option<Checked>,
    /// What came of that check.
    pub found: Option<Found>,
    /// The precision skyarch's makers tested it in, if they did.
    pub tested: Option<&'static str>,
}

/// How `model` of `server` is asked, by what is `kept` of it.
pub fn of(kept: Option<&Kept>, server: Option<&Server>, model: &str) -> Positions {
    let kept = kept.copied().unwrap_or_default();
    let tested = tested::of(model);
    let usual = Profile::for_model(model).coordinates;
    let pixels = server.is_some_and(|s| s.api == Api::Anthropic || s.id == OPENAI)
        || usual == Coordinates::Pixels;
    let (automatic, by) = if let Some(found) = kept.checked.and_then(|c| c.coordinates()) {
        (found, By::Check)
    } else if let Some(tested) = tested {
        (tested.coordinates, By::Tested)
    } else if pixels {
        (Coordinates::Pixels, By::Service)
    } else {
        (Coordinates::Thousandths, By::Guess)
    };
    Positions {
        used: kept.chosen.unwrap_or(automatic),
        by: kept.chosen.map_or(by, |_| By::Person),
        automatic,
        checked: kept.checked,
        found: kept.checked.map(|c| c.found()),
        tested: tested.map(|t| t.precision),
    }
}

impl Catalog {
    /// How the model `name` (`server/model`) is asked for positions.
    pub fn positions_of(&self, name: &str) -> Positions {
        let (server, model) = name.split_once('/').unwrap_or(("", name));
        of(
            self.positions.get(name),
            self.server(server).as_ref(),
            model,
        )
    }

    fn keep(&mut self, name: &str, change: impl FnOnce(&mut Kept)) {
        let kept = self.positions.entry(name.to_owned()).or_default();
        change(kept);
        if *kept == Kept::default() {
            self.positions.remove(name);
        }
    }
}

/// The person has `name` asked so; None: as skyarch finds.
pub fn choose(paths: &Paths, name: &str, chosen: Option<Coordinates>) -> Result<()> {
    keep(paths, name, |kept| kept.chosen = chosen)
}

/// Keeps what a check of `name` found.
pub fn found(paths: &Paths, name: &str, checked: Checked) -> Result<()> {
    keep(paths, name, |kept| kept.checked = Some(checked))
}

fn keep(paths: &Paths, name: &str, change: impl FnOnce(&mut Kept)) -> Result<()> {
    Catalog::change(paths, |catalog| {
        if !crate::exists(paths, catalog, name)? {
            return Err(Error::Invalid(format!("{name} isn't in the list")));
        }
        catalog.keep(name, change);
        Ok(())
    })
}

/// Forgets it of a model that is gone: another may come under its name.
pub fn forget(paths: &Paths, name: &str) -> Result<()> {
    Catalog::change(paths, |catalog| {
        catalog.positions.remove(name);
        Ok(())
    })
}

/// A place to click: the screen, what is asked, and where it is, in its pixels: from the left, from the top, width, height.
struct Place {
    screen: &'static [u8],
    goal: &'static str,
    at: [f64; 4],
}

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
/// How far beside it a click still counts, in pixels.
const BESIDE: f64 = 3.0;
/// The most tokens of an answer, for a model that can't but think first.
const MAX_TOKENS: u32 = 2000;

/// dev/positions/make.py draws the screens and prints this. No place is one a click in the other way would hit.
const PLACES: [Place; 12] = {
    const NURSERY: &[u8] = include_bytes!("positions/nursery.png");
    const RECORDS: &[u8] = include_bytes!("positions/records.png");
    const WEEK: &[u8] = include_bytes!("positions/week.png");
    const PRINTER: &[u8] = include_bytes!("positions/printer.png");
    const LEDGER: &[u8] = include_bytes!("positions/ledger.png");
    const SEATS: &[u8] = include_bytes!("positions/seats.png");
    const fn place(screen: &'static [u8], goal: &'static str, at: [f64; 4]) -> Place {
        Place { screen, goal, at }
    }
    [
        place(
            NURSERY,
            "order more Medlar plants",
            [1186.0, 561.0, 64.0, 29.0],
        ),
        place(
            RECORDS,
            "play the record Northbound",
            [762.0, 239.0, 53.0, 29.0],
        ),
        place(
            WEEK,
            "open the entry Pottery class",
            [561.0, 453.0, 229.0, 29.0],
        ),
        place(
            PRINTER,
            "turn on the switch Share with this network",
            [968.0, 441.0, 38.0, 21.0],
        ),
        place(
            LEDGER,
            "press Larger, to zoom in",
            [1197.0, 684.0, 69.0, 29.0],
        ),
        place(SEATS, "choose the seat E5", [367.0, 319.0, 71.0, 44.0]),
        place(
            NURSERY,
            "order more of the Dwarf quince",
            [1186.0, 225.0, 64.0, 29.0],
        ),
        place(
            RECORDS,
            "play the record Second Winter",
            [1024.0, 469.0, 53.0, 29.0],
        ),
        place(WEEK, "open the entry Choir", [803.0, 636.0, 229.0, 29.0]),
        place(
            PRINTER,
            "turn on the switch Quiet mode",
            [968.0, 201.0, 38.0, 21.0],
        ),
        place(
            LEDGER,
            "go to the sheet Holidays",
            [161.0, 684.0, 84.0, 29.0],
        ),
        place(SEATS, "choose the seat G10", [762.0, 425.0, 71.0, 44.0]),
    ]
};

/// The most requests a check makes.
pub const REQUESTS: usize = PLACES.len() * (Coordinates::ALL.len() + 1);

impl Place {
    /// Whether the reply of a model with this `profile` clicks it.
    fn is_hit(&self, reply: &Value, profile: &Profile) -> bool {
        let on = |axis: &str, size: u32, from: f64, long: f64| {
            let given = reply.get(axis).and_then(Value::as_f64);
            given.is_some_and(|given| {
                let at = profile.fraction(given, size) * f64::from(size);
                at >= from - BESIDE && at <= from + long + BESIDE
            })
        };
        let [x, y, width, height] = self.at;
        on("x", WIDTH, x, width) && on("y", HEIGHT, y, height)
    }
}

/// Has a model click the places. `asked` is it, given one way or the other. Before each request `goes_on` hears how
/// many there were; false stops it. Few are needed for a model that knows but one way.
pub fn check<M: AsRef<dyn TurnModel>>(
    asked: impl Fn(Coordinates) -> Result<M>,
    mut goes_on: impl FnMut(usize) -> bool,
) -> Result<Checked> {
    let models = [
        asked(Coordinates::Thousandths)?,
        asked(Coordinates::Pixels)?,
    ];
    let mut checked = Checked::default();
    let mut answered = 0;
    let mut requests = 0;
    let mut next = || {
        requests += 1;
        match goes_on(requests - 1) {
            true => Ok(()),
            false => Err(Error::Invalid(
                "the check was stopped, as the model takes too long to answer".into(),
            )),
        }
    };
    for place in &PLACES {
        for model in &models {
            next()?;
            let model = model.as_ref();
            let profile = model.profile();
            let hit = match ask(model, place, true) {
                Ok(reply) => {
                    answered += 1;
                    place.is_hit(&reply, profile)
                }
                // One that rambles, or gives none.
                Err(Unanswered::Reply(_)) => false,
                Err(why) => return Err(Error::Invalid(why.to_string())),
            };
            match profile.coordinates {
                Coordinates::Thousandths => checked.thousandths += u32::from(hit),
                Coordinates::Pixels => checked.pixels += u32::from(hit),
            }
        }
        checked.of += 1;
        if checked.thousandths.abs_diff(checked.pixels) >= CLEAR {
            break;
        }
    }
    if checked.is_both() {
        let [thousandths, pixels] = models.each_ref().map(AsRef::as_ref);
        let mut untold = (0, 0);
        for place in &PLACES {
            next()?;
            match ask(pixels, place, false) {
                Ok(reply) => {
                    untold.0 += u32::from(place.is_hit(&reply, thousandths.profile()));
                    untold.1 += u32::from(place.is_hit(&reply, pixels.profile()));
                }
                Err(Unanswered::Reply(_)) => {}
                Err(why) => return Err(Error::Invalid(why.to_string())),
            }
            if untold.0.abs_diff(untold.1) >= CLEAR {
                break;
            }
        }
        checked.untold = Some(untold);
    }
    match answered {
        0 => Err(Error::Invalid(
            "the model gave no answer that can be used".into(),
        )),
        _ => Ok(checked),
    }
}

/// Asks for one click, `telling` in what to give it.
fn ask(
    model: &dyn TurnModel,
    place: &Place,
    telling: bool,
) -> std::result::Result<Value, Unanswered> {
    let profile = model.profile();
    let told = match telling {
        true => format!(" {}", profile.told(WIDTH, HEIGHT)),
        false => String::new(),
    };
    let axis = |size| json!({ "type": "integer", "minimum": 0, "maximum": profile.coordinate_limit(size) });
    let schema = json!({
        "type": "object",
        "properties": { "x": axis(WIDTH), "y": axis(HEIGHT) },
        "required": ["x", "y"],
        "additionalProperties": false,
    });
    let instructions = format!(
        "You operate a Linux desktop for the user, toward a goal. You see a screenshot. Reply with the click that \
         reaches the goal, as x and y.{told} Give the middle of what is to be clicked."
    );
    let turn = Turn {
        instructions: &instructions,
        text: format!("Goal: {}", place.goal),
        image: Some(place.screen),
        files: &[],
        schema: &schema,
        max_tokens: MAX_TOKENS,
        effort: None,
    };
    model.turn(&turn).map(|reply| reply.value)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use skyarch_model::Reply;

    use super::*;
    use crate::{Hosted, LOCAL, local_server};

    fn checked(thousandths: u32, pixels: u32, of: u32) -> Checked {
        Checked {
            thousandths,
            pixels,
            of,
            untold: None,
        }
    }

    /// Sees everything, and gives it in `knows`, or as it is asked; not asked, in what it `learned`.
    #[derive(Debug)]
    struct Sees {
        profile: Profile,
        knows: Option<Coordinates>,
        learned: Coordinates,
        blind: bool,
    }

    impl TurnModel for Sees {
        fn turn(&self, turn: &Turn<'_>) -> std::result::Result<Reply, Unanswered> {
            let told = turn
                .instructions
                .contains(self.profile.coordinates.as_str());
            let asked = match told {
                true => self.profile.coordinates,
                false => self.learned,
            };
            let goal = turn.text.strip_prefix("Goal: ").unwrap();
            let place = PLACES.iter().find(|place| place.goal == goal).unwrap();
            let [x, y, width, height] = place.at;
            let middle = (x + width / 2.0, y + height / 2.0);
            let given = match self.knows.unwrap_or(asked) {
                Coordinates::Pixels => middle,
                Coordinates::Thousandths => (
                    middle.0 * 1000.0 / f64::from(WIDTH),
                    middle.1 * 1000.0 / f64::from(HEIGHT),
                ),
            };
            let given = if self.blind { (1.0, 1.0) } else { given };
            Ok(Reply {
                value: json!({ "x": given.0.round(), "y": given.1.round() }),
                took: Duration::ZERO,
                prompt_tokens: None,
                reply_tokens: None,
            })
        }

        fn profile(&self) -> &Profile {
            &self.profile
        }
    }

    fn try_with(knows: Option<Coordinates>, blind: bool) -> (Checked, usize) {
        try_learned(knows, blind, Coordinates::Pixels)
    }

    fn try_learned(
        knows: Option<Coordinates>,
        blind: bool,
        learned: Coordinates,
    ) -> (Checked, usize) {
        let requests = AtomicUsize::new(0);
        let asked = |coordinates| {
            let mut profile = Profile::for_model("m");
            profile.coordinates = coordinates;
            Ok(Box::new(Sees {
                profile,
                knows,
                learned,
                blind,
            }) as Box<dyn TurnModel>)
        };
        let checked = check(asked, |_| {
            requests.fetch_add(1, Ordering::Relaxed);
            true
        });
        (checked.unwrap(), requests.into_inner())
    }

    #[test]
    fn a_check_finds_what_a_model_gives() {
        let (thousandths, requests) = try_with(Some(Coordinates::Thousandths), false);
        assert_eq!(thousandths, checked(4, 0, 4));
        assert_eq!(thousandths.found(), Found::Thousandths);
        // Only as many as it takes.
        assert_eq!(requests, 8);
        let (pixels, _) = try_with(Some(Coordinates::Pixels), false);
        assert_eq!(pixels.found(), Found::Pixels);
        // One that does as it is asked shows what it learned when it isn't.
        for (learned, untold, found) in [
            (Coordinates::Pixels, (0, 4), Found::Pixels),
            (Coordinates::Thousandths, (4, 0), Found::Thousandths),
        ] {
            let (both, requests) = try_learned(None, false, learned);
            assert_eq!((both.thousandths, both.pixels, both.of), (12, 12, 12));
            assert_eq!(both.untold, Some(untold));
            assert_eq!(both.found(), found);
            assert!(requests < REQUESTS);
        }
        assert_eq!(try_with(None, true).0.found(), Found::Unclear);
    }

    #[test]
    fn no_place_is_hit_in_the_other_way() {
        for coordinates in Coordinates::ALL {
            let mut asked = Profile::for_model("m");
            asked.coordinates = coordinates;
            for place in &PLACES {
                let [x, y, width, height] = place.at;
                let scale = |long: f64, size: u32| match coordinates {
                    Coordinates::Pixels => long * 1000.0 / f64::from(size),
                    Coordinates::Thousandths => long,
                };
                let given = json!({
                    "x": scale(x + width / 2.0, WIDTH).round(),
                    "y": scale(y + height / 2.0, HEIGHT).round(),
                });
                assert!(!place.is_hit(&given, &asked), "{}", place.goal);
            }
        }
    }

    #[test]
    fn a_check_that_tells_little_is_told_so() {
        for (hits, found) in [
            ((14, 0, 18), Found::Thousandths),
            ((13, 18, 18), Found::Pixels),
            ((17, 17, 18), Found::Either),
            ((18, 17, 18), Found::Either),
            ((3, 0, 12), Found::Unclear),
            ((6, 6, 12), Found::Unclear),
            ((0, 0, 0), Found::Unclear),
        ] {
            assert_eq!(checked(hits.0, hits.1, hits.2).found(), found, "{hits:?}");
        }
    }

    #[test]
    fn one_that_mixes_them_untold_can_do_either() {
        let mixes = Checked {
            untold: Some((4, 4)),
            ..checked(12, 12, 12)
        };
        assert_eq!(mixes.found(), Found::Either);
        // What it gives untold is no way around a clear difference.
        let clear = Checked {
            untold: Some((9, 0)),
            ..checked(8, 12, 12)
        };
        assert_eq!(clear.found(), Found::Pixels);
    }

    #[test]
    fn a_check_stops_when_told_or_when_nothing_answers() {
        #[derive(Debug)]
        struct Fails(Profile, fn() -> Unanswered);
        impl TurnModel for Fails {
            fn turn(&self, _: &Turn<'_>) -> std::result::Result<Reply, Unanswered> {
                Err((self.1)())
            }
            fn profile(&self) -> &Profile {
                &self.0
            }
        }
        let with = |why: fn() -> Unanswered| {
            move |_| Ok(Box::new(Fails(Profile::for_model("m"), why)) as Box<dyn TurnModel>)
        };
        let gone = || Unanswered::Http("gone".into());
        assert!(check(with(gone), |_| false).is_err());
        let mut requests = 0;
        let count = |_| {
            requests += 1;
            true
        };
        assert!(check(with(gone), count).is_err());
        assert_eq!(requests, 1);
        // Never a way that nothing speaks for.
        assert!(check(with(|| Unanswered::Reply("?".into())), |_| true).is_err());
    }

    #[test]
    fn the_person_comes_before_a_check_and_that_before_what_is_known() {
        let here = local_server();
        let at = |kept: Kept, model: &str| {
            let positions = of(Some(&kept), Some(&here), model);
            (positions.used, positions.by)
        };
        let (thousandths, pixels) = (Coordinates::Thousandths, Coordinates::Pixels);
        let none = Kept::default();
        assert_eq!(at(none, "Mine"), (thousandths, By::Guess));
        assert_eq!(at(none, "Inkling-2-Mini-Q8_0"), (pixels, By::Tested));
        let found = Kept {
            checked: Some(checked(5, 1, 6)),
            ..none
        };
        assert_eq!(at(found, "Inkling-2-Mini-Q8_0"), (thousandths, By::Check));
        let chosen = Kept {
            chosen: Some(pixels),
            ..found
        };
        assert_eq!(at(chosen, "Mine"), (pixels, By::Person));
        let positions = of(Some(&chosen), Some(&here), "Mine");
        assert_eq!(positions.automatic, thousandths);
        // One that takes either, or wasn't understood, is as before.
        for hits in [checked(12, 12, 12), checked(1, 0, 12)] {
            let kept = Kept {
                checked: Some(hits),
                ..none
            };
            assert_eq!(at(kept, "Inkling-2-Mini-Q8_0"), (pixels, By::Tested));
            assert_eq!(at(kept, "Mine"), (thousandths, By::Guess));
        }
        // By their services.
        let catalog = Catalog::default();
        for (name, used, by) in [
            ("openai/gpt-7", pixels, By::Service),
            ("anthropic/claude-x", pixels, By::Service),
            ("openrouter/openai/gpt-7", pixels, By::Service),
            ("openrouter/some/model", thousandths, By::Guess),
            ("openai/gpt-6-luna", pixels, By::Tested),
        ] {
            let positions = catalog.positions_of(name);
            assert_eq!((positions.used, positions.by), (used, by), "{name}");
        }
    }

    #[test]
    fn a_choice_is_kept_for_its_model_alone_and_goes_with_it() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::under(folder.path());
        let model = "openrouter/some/model";
        Catalog::change(&paths, |catalog| {
            catalog.add_hosted(Hosted {
                server: "openrouter".into(),
                model: "some/model".into(),
                window: None,
            })
        })
        .unwrap();
        let used = || Catalog::load(&paths).unwrap().positions_of(model).used;
        choose(&paths, model, Some(Coordinates::Pixels)).unwrap();
        assert_eq!(used(), Coordinates::Pixels);
        let asked = crate::named(&paths, model).unwrap().unwrap();
        assert_eq!(asked.coordinates, Coordinates::Pixels);
        assert!(choose(&paths, "openrouter/other", None).is_err());
        assert!(choose(&paths, &format!("{LOCAL}/none"), None).is_err());
        choose(&paths, model, None).unwrap();
        assert_eq!(used(), Coordinates::Thousandths);
        assert!(Catalog::load(&paths).unwrap().positions.is_empty());
        found(&paths, model, checked(0, 4, 4)).unwrap();
        assert_eq!(used(), Coordinates::Pixels);
        Catalog::change(&paths, |catalog| Ok(catalog.remove(model))).unwrap();
        assert!(Catalog::load(&paths).unwrap().positions.is_empty());
    }
}
