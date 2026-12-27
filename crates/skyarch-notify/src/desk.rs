//! What came and wasn't seen to, and which of it is on the screen now.
//!
//! One comes up for some seconds and then waits in the list, where it stays until the person removes it. An urgent one stays up
//! until they have seen to it. While they aren't to be disturbed, the screen is locked or a window is fullscreen, one goes to
//! the list at once; only over a fullscreen window an urgent one comes all the same. Any program can call its own urgent,
//! so that counts neither for "do not disturb" nor for the lock screen.

use std::time::{Duration, Instant};

use crate::{Note, Urgency};

/// How long one is up that doesn't say, and the least and the most of one that does.
const STAYS: Duration = Duration::from_secs(7);
const LEAST: Duration = Duration::from_secs(3);
const MOST: Duration = Duration::from_secs(30);
/// How long all stay at least once the pointer has left them.
const AFTER: Duration = Duration::from_secs(3);
/// How many are kept in all, and of one program.
const KEPT: usize = 100;
const EACH: usize = 20;

/// Why one is over, as the specification counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Why {
    Expired = 1,
    Dismissed = 2,
    TakenBack = 3,
}

/// One that is over for its program, which has to be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End(pub u32, pub Why);

/// What there is room for on the screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Room {
    /// The person isn't to be disturbed.
    pub quiet: bool,
    pub locked: bool,
    /// A window is fullscreen where they are.
    pub full: bool,
    /// Something else of the shell's is where notifications come up: they wait for that.
    pub busy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Up {
    /// Until then; without a time until the person has seen to it.
    Until(Option<Instant>),
    /// Once there is room.
    Soon,
    No,
}

#[derive(Debug, Clone)]
pub struct Kept {
    pub note: Note,
    pub came: Instant,
    /// The person saw it: in the list, or with the pointer on it.
    pub seen: bool,
    up: Up,
    /// Its program still wants to hear of it.
    open: bool,
}

impl Kept {
    pub fn is_up(&self) -> bool {
        matches!(self.up, Up::Until(_))
    }

    fn time(&self) -> Option<Duration> {
        match (self.note.urgency, self.note.expires) {
            (Urgency::Critical, _) => None,
            (_, None | Some(0)) => Some(STAYS),
            (_, Some(asked)) => Some(Duration::from_millis(asked.into()).clamp(LEAST, MOST)),
        }
    }

    /// It is up no more.
    fn goes_down(&mut self, ends: &mut Vec<End>) {
        self.up = Up::No;
        // One that asked for an end has it then. What it says stays in the list, without its buttons.
        if self.open && self.note.expires.is_some_and(|asked| asked > 0) {
            self.open = false;
            self.note.left();
            ends.push(End(self.note.id, Why::Expired));
        }
    }
}

/// All that is kept, the latest last.
#[derive(Debug, Default)]
pub struct Desk {
    notes: Vec<Kept>,
    room: Room,
    /// The pointer is on them, or an answer is being written.
    held: bool,
}

impl Desk {
    /// Takes in a new one, or one in the place of another.
    #[must_use]
    pub fn came(&mut self, note: Note, now: Instant) -> Vec<End> {
        let mut ends = Vec::new();
        let before = self.at(note.id).map(|at| self.notes.remove(at));
        let mut kept = Kept {
            note,
            came: now,
            seen: false,
            up: Up::No,
            open: true,
        };
        let stays_away = self.room.quiet
            || self.room.locked
            || self.room.full && kept.note.urgency != Urgency::Critical;
        // One that only counts on, such as a download, doesn't come up again for each step.
        let counts_on = kept.note.value.is_some()
            && before
                .as_ref()
                .is_some_and(|before| !before.is_up() && before.note.value.is_some());
        if let Some(before) = before.filter(|_| counts_on) {
            kept.seen = before.seen;
        } else if !stays_away {
            kept.up = match self.room.busy {
                true => Up::Soon,
                false => Up::Until(kept.time().map(|time| now + time)),
            };
        }
        if kept.up == Up::No && kept.note.transient {
            return vec![End(kept.note.id, Why::Expired)];
        }
        let own = kept.note.from.own;
        self.notes.push(kept);
        let key = self.notes.last().map(|last| last.note.from.key());
        let of = |kept: &&Kept| Some(kept.note.from.key()) == key;
        let oldest = match !own && self.notes.iter().filter(of).count() > EACH {
            true => self.notes.iter().find(of).map(|kept| kept.note.id),
            false => {
                let mut programs = self.notes.iter().filter(|kept| !kept.note.from.own);
                let oldest = programs.next().map(|kept| kept.note.id);
                oldest.filter(|_| self.notes.len() > KEPT)
            }
        };
        if let Some(id) = oldest {
            ends.extend(self.remove(id, Why::Expired));
        }
        ends
    }

    /// Its program took it back.
    pub fn gone(&mut self, id: u32) {
        self.notes.retain(|kept| kept.note.id != id);
    }

    /// Their program has ended: what they say stays.
    pub fn left(&mut self, ids: &[u32]) {
        for kept in &mut self.notes {
            if ids.contains(&kept.note.id) {
                kept.open = false;
                kept.note.left();
            }
        }
    }

    /// Changes what there is room for.
    #[must_use]
    pub fn set_room(&mut self, room: Room, now: Instant) -> Vec<End> {
        self.room = room;
        let mut ends = Vec::new();
        for kept in &mut self.notes {
            let away =
                room.quiet || room.locked || room.full && kept.note.urgency != Urgency::Critical;
            match kept.up {
                Up::Until(_) | Up::Soon if away => kept.goes_down(&mut ends),
                Up::Until(_) if room.busy => kept.up = Up::Soon,
                Up::Soon if !room.busy => {
                    kept.up = Up::Until(kept.time().map(|time| now + time));
                }
                _ => (),
            }
        }
        self.drop_passing(&mut ends);
        ends
    }

    pub fn room(&self) -> Room {
        self.room
    }

    /// The pointer came upon them, or left: meanwhile none goes.
    pub fn hold(&mut self, held: bool, now: Instant) {
        self.held = held;
        for kept in &mut self.notes {
            if let Up::Until(until) = &mut kept.up {
                kept.seen = true;
                if let Some(until) = until.as_mut().filter(|_| !held) {
                    *until = (*until).max(now + AFTER);
                }
            }
        }
    }

    /// Those whose time is over go.
    #[must_use]
    pub fn tick(&mut self, now: Instant) -> Vec<End> {
        let mut ends = Vec::new();
        for kept in &mut self.notes {
            if !self.held && matches!(kept.up, Up::Until(Some(until)) if until <= now) {
                kept.goes_down(&mut ends);
            }
        }
        self.drop_passing(&mut ends);
        ends
    }

    /// When to look again.
    pub fn next(&self) -> Option<Instant> {
        let until = |kept: &Kept| match kept.up {
            Up::Until(until) => until,
            _ => None,
        };
        self.notes
            .iter()
            .filter(|_| !self.held)
            .filter_map(until)
            .min()
    }

    /// Its card goes, and it stays in the list, seen.
    pub fn put_down(&mut self, id: u32) {
        if let Some(at) = self.at(id) {
            self.notes[at].seen = true;
            self.notes[at].up = Up::No;
        }
    }

    /// The person has done with it.
    #[must_use]
    pub fn dismiss(&mut self, id: u32) -> Vec<End> {
        self.remove(id, Why::Dismissed).into_iter().collect()
    }

    /// They pressed one of its buttons, or answered: it goes, unless it wants to stay.
    #[must_use]
    pub fn used(&mut self, id: u32) -> Vec<End> {
        match self.at(id).map(|at| &mut self.notes[at]) {
            Some(kept) if kept.note.resident => {
                kept.seen = true;
                Vec::new()
            }
            _ => self.dismiss(id),
        }
    }

    /// All of programs go. What skyarch itself says stays until it is settled.
    #[must_use]
    pub fn clear(&mut self) -> Vec<End> {
        let programs = self.notes.extract_if(.., |kept| !kept.note.from.own);
        let all = programs.filter(|kept| kept.open);
        all.map(|kept| End(kept.note.id, Why::Dismissed)).collect()
    }

    /// The person looks at the list, where all of them are: none is up beside it.
    #[must_use]
    pub fn looked(&mut self) -> Vec<End> {
        let mut ends = Vec::new();
        for kept in &mut self.notes {
            kept.seen = true;
            if kept.up != Up::No {
                kept.goes_down(&mut ends);
            }
        }
        self.drop_passing(&mut ends);
        ends
    }

    pub fn get(&self, id: u32) -> Option<&Kept> {
        self.at(id).map(|at| &self.notes[at])
    }

    /// Those that are up, by program: the latest first, but urgent ones before all.
    pub fn up(&self) -> Vec<Vec<&Kept>> {
        let mut groups = grouped(self.notes.iter().filter(|kept| kept.is_up()));
        let calm = |kept: &&Kept| kept.note.urgency != Urgency::Critical;
        for group in &mut groups {
            group.sort_by_key(calm);
        }
        groups.sort_by_key(|group| calm(&group[0]));
        groups
    }

    /// All, by program, the latest first.
    pub fn all(&self) -> Vec<Vec<&Kept>> {
        grouped(self.notes.iter())
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    /// Whether there is something that [`Desk::clear`] removes.
    pub fn has_programs(&self) -> bool {
        self.notes.iter().any(|kept| !kept.note.from.own)
    }

    /// Whether some wait for room.
    pub fn waits(&self) -> bool {
        self.notes.iter().any(|kept| kept.up == Up::Soon)
    }

    /// How many the person hasn't seen, and whether one of them is urgent.
    pub fn missed(&self) -> (usize, bool) {
        let missed = || self.notes.iter().filter(|kept| !kept.seen && !kept.is_up());
        let urgent = missed().any(|kept| kept.note.urgency == Urgency::Critical);
        (missed().count(), urgent)
    }

    fn at(&self, id: u32) -> Option<usize> {
        self.notes.iter().position(|kept| kept.note.id == id)
    }

    fn remove(&mut self, id: u32, why: Why) -> Option<End> {
        let kept = self.notes.remove(self.at(id)?);
        kept.open.then_some(End(id, why))
    }

    /// Those that are for the moment only aren't kept once they are down.
    fn drop_passing(&mut self, ends: &mut Vec<End>) {
        self.notes.retain(|kept| {
            let goes = kept.up == Up::No && kept.note.transient;
            if goes && kept.open {
                ends.push(End(kept.note.id, Why::Expired));
            }
            !goes
        });
    }
}

fn grouped<'a>(notes: impl DoubleEndedIterator<Item = &'a Kept>) -> Vec<Vec<&'a Kept>> {
    let mut groups: Vec<Vec<&Kept>> = Vec::new();
    for kept in notes.rev() {
        let key = kept.note.from.key();
        match groups
            .iter_mut()
            .find(|group| group[0].note.from.key() == key)
        {
            Some(group) => group.push(kept),
            None => groups.push(vec![kept]),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Body, Button, From};

    fn note(id: u32, program: &str) -> Note {
        Note {
            id,
            from: From {
                program: program.into(),
                ..From::default()
            },
            title: "Title".into(),
            body: Body::default(),
            picture: None,
            icon: None,
            default: Some("default".into()),
            buttons: vec![Button {
                key: "open".into(),
                label: "Open".into(),
            }],
            reply: None,
            urgency: Urgency::Normal,
            expires: None,
            resident: false,
            transient: false,
            value: None,
        }
    }

    fn urgent(id: u32) -> Note {
        Note {
            urgency: Urgency::Critical,
            ..note(id, "disk")
        }
    }

    fn ids(groups: &[Vec<&Kept>]) -> Vec<Vec<u32>> {
        let ids = |group: &Vec<&Kept>| group.iter().map(|kept| kept.note.id).collect();
        groups.iter().map(ids).collect()
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn one_goes_to_the_list_after_a_while_and_an_urgent_one_stays() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        assert!(desk.came(note(1, "mail"), now).is_empty());
        assert!(desk.came(urgent(2), now).is_empty());
        assert!(desk.came(note(3, "mail"), now + SECOND).is_empty());
        assert_eq!(ids(&desk.up()), [vec![2], vec![3, 1]]);
        // Nor does another of the same program hide it.
        let _ = desk.came(note(4, "disk"), now);
        assert_eq!(ids(&desk.up()), [vec![2, 4], vec![3, 1]]);
        desk.gone(4);
        assert_eq!(desk.missed(), (0, false));
        assert_eq!(desk.next(), Some(now + STAYS));
        // It is still there for its program, which hears nothing.
        assert!(desk.tick(now + STAYS).is_empty());
        assert_eq!(ids(&desk.up()), [vec![2], vec![3]]);
        assert!(desk.tick(now + 60 * SECOND).is_empty());
        assert_eq!((ids(&desk.up()), desk.next()), (vec![vec![2]], None));
        assert_eq!(ids(&desk.all()), [vec![3, 1], vec![2]]);
        assert_eq!(desk.missed(), (2, false));
        assert!(desk.looked().is_empty());
        assert_eq!(desk.missed(), (0, false));
        assert_eq!(desk.dismiss(1), [End(1, Why::Dismissed)]);
        assert_eq!(desk.dismiss(1), []);
        assert_eq!(desk.clear().len(), 2);
        assert!(desk.is_empty());
    }

    #[test]
    fn one_that_asks_for_an_end_has_it_and_its_words_stay() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let asks = |id, expires| Note {
            expires: Some(expires),
            ..note(id, "mail")
        };
        let _ = desk.came(asks(1, 5000), now);
        let _ = desk.came(asks(2, 0), now);
        let _ = desk.came(asks(3, 1), now);
        assert_eq!(
            desk.tick(now + LEAST),
            [End(3, Why::Expired)],
            "long enough to be read"
        );
        assert_eq!(desk.tick(now + 5 * SECOND), [End(1, Why::Expired)]);
        assert!(desk.get(1).unwrap().note.buttons.is_empty());
        // "Never" is for the program: it leaves the screen, and isn't over.
        assert_eq!(desk.tick(now + STAYS), []);
        assert_eq!(desk.get(2).unwrap().note.buttons.len(), 1);
        assert_eq!(desk.clear(), [End(2, Why::Dismissed)]);
    }

    #[test]
    fn nothing_comes_up_where_it_would_disturb() {
        let (now, room) = (Instant::now(), Room::default());
        for (room, shows) in [
            (
                Room {
                    quiet: true,
                    ..room
                },
                [false, false],
            ),
            (
                Room {
                    locked: true,
                    ..room
                },
                [false, false],
            ),
            (Room { full: true, ..room }, [false, true]),
            (Room { busy: true, ..room }, [false, false]),
        ] {
            let mut desk = Desk::default();
            let _ = desk.set_room(room, now);
            let _ = desk.came(note(1, "mail"), now);
            let _ = desk.came(urgent(2), now);
            let up = [1, 2].map(|id| desk.get(id).unwrap().is_up());
            assert_eq!(up, shows, "{room:?}");
            // The same for those that are up when it begins.
            let mut desk = Desk::default();
            let _ = desk.came(note(1, "mail"), now);
            let _ = desk.came(urgent(2), now);
            let _ = desk.set_room(room, now);
            let up = [1, 2].map(|id| desk.get(id).unwrap().is_up());
            assert_eq!(up, shows, "{room:?}");
            // What only waited comes afterwards, with all its time; the rest was missed.
            let later = now + 60 * SECOND;
            let _ = desk.set_room(Room::default(), later);
            assert_eq!(desk.get(1).unwrap().is_up(), room.busy);
            assert_eq!(desk.missed().0 > 0, !room.busy);
            if room.busy {
                assert_eq!(desk.next(), Some(later + STAYS));
            }
        }
    }

    #[test]
    fn one_for_the_moment_is_not_kept() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let passing = |id| Note {
            transient: true,
            ..note(id, "player")
        };
        let _ = desk.came(passing(1), now);
        assert_eq!(desk.tick(now + STAYS), [End(1, Why::Expired)]);
        assert!(desk.is_empty());
        let quiet = Room {
            quiet: true,
            ..Room::default()
        };
        let _ = desk.set_room(quiet, now);
        assert_eq!(desk.came(passing(2), now), [End(2, Why::Expired)]);
    }

    #[test]
    fn none_goes_under_the_pointer() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let _ = desk.came(note(1, "mail"), now);
        desk.hold(true, now + SECOND);
        assert_eq!(desk.next(), None);
        let _ = desk.tick(now + 60 * SECOND);
        assert!(desk.get(1).unwrap().is_up());
        desk.hold(false, now + 60 * SECOND);
        assert_eq!(desk.next(), Some(now + 60 * SECOND + AFTER));
        let _ = desk.tick(now + 63 * SECOND);
        assert_eq!(
            (desk.up().len(), desk.missed().0),
            (0, 0),
            "they had seen it"
        );
    }

    #[test]
    fn another_takes_the_place_of_one_and_a_count_does_not_come_up_again() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let _ = desk.came(note(1, "mail"), now);
        let _ = desk.came(note(1, "mail"), now + 5 * SECOND);
        assert_eq!(desk.all()[0].len(), 1);
        assert_eq!(desk.next(), Some(now + 5 * SECOND + STAYS));
        let loads = |value| Note {
            value: Some(value),
            ..note(2, "files")
        };
        let _ = desk.came(loads(10), now);
        let _ = desk.tick(now + 60 * SECOND);
        let _ = desk.came(loads(20), now + 61 * SECOND);
        assert!(!desk.get(2).unwrap().is_up());
        // Done.
        let _ = desk.came(note(2, "files"), now + 62 * SECOND);
        assert!(desk.get(2).unwrap().is_up());
    }

    #[test]
    fn a_button_ends_it_unless_it_wants_to_stay_and_a_program_that_left_has_none() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let _ = desk.came(note(1, "mail"), now);
        let player = Note {
            resident: true,
            ..note(2, "player")
        };
        let _ = desk.came(player, now);
        assert_eq!(desk.used(1), [End(1, Why::Dismissed)]);
        assert_eq!(desk.used(2), []);
        desk.left(&[2]);
        let kept = desk.get(2).unwrap();
        assert!(kept.note.buttons.is_empty() && kept.note.default.is_none());
        assert_eq!(desk.clear(), [], "nobody hears it");
    }

    #[test]
    fn what_skyarch_says_stays_until_it_is_settled() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let own = Note {
            from: From::skyarch(),
            ..note(crate::OWN_IDS, "")
        };
        let _ = desk.came(own, now);
        for id in 1..=KEPT as u32 + 5 {
            let _ = desk.came(note(id, &id.to_string()), now);
        }
        assert_eq!(desk.notes.len(), KEPT);
        desk.put_down(crate::OWN_IDS);
        assert!(!desk.get(crate::OWN_IDS).unwrap().is_up());
        assert!(desk.has_programs());
        let _ = desk.clear();
        assert!(!desk.is_empty() && !desk.has_programs());
        let _ = desk.dismiss(crate::OWN_IDS);
        assert!(desk.is_empty());
    }

    #[test]
    fn there_is_an_end_to_them() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let _ = desk.came(note(1, "mail"), now);
        for id in 2..=EACH as u32 + 1 {
            let _ = desk.came(note(id, "loud"), now);
        }
        assert_eq!(desk.came(note(500, "loud"), now), [End(2, Why::Expired)]);
        for id in 1000..1200 {
            let _ = desk.came(note(id, &id.to_string()), now);
        }
        assert_eq!(desk.notes.len(), KEPT);
    }
}
