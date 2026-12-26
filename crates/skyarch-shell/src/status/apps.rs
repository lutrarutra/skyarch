//! The background apps' icons as entries of the bar, and until when one that wants attention has it.
//! Without GTK.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use skyarch_tray::{Item, Key, Status};

use super::entry::{Entry, Icon, Id, Opens, Place, State};

/// For how long an icon that was seen to doesn't come forward again, whatever its app says.
const SEEN: Duration = Duration::from_secs(60);

/// `pinned`: always in the bar. `wants`: it has something for the person to see.
pub fn entry(item: &Item, pinned: bool, wants: bool) -> Entry {
    let icon = |icon: &skyarch_tray::Icon| Icon::App {
        name: icon.name.clone(),
        picture: icon.picture.clone(),
        of: item.program.clone(),
    };
    let spoken = match wants {
        true => format!("{}, background app, wants attention", item.name),
        false => format!("{}, background app", item.name),
    };
    Entry {
        id: Id::App(item.key),
        icon: icon(&item.icon),
        overlay: match item.overlay.is_none() {
            true => Icon::None,
            false => icon(&item.overlay),
        },
        text: item.label.clone(),
        spoken,
        hint: match item.tooltip.is_empty() {
            true => item.name.clone(),
            false => format!("{}\n{}", item.name, item.tooltip),
        },
        state: if wants {
            State::Attention
        } else {
            State::Plain
        },
        opens: Opens::App {
            has_menu: item.has_menu,
            only_menu: item.only_menu,
        },
        place: match (item.status, wants, pinned) {
            (_, true, _) => Place::Bar(85),
            (Status::Passive, ..) => Place::Last,
            (_, _, true) => Place::Bar(20),
            _ => Place::Folded,
        },
    }
}

/// Which icons the person has seen to since they asked for attention.
#[derive(Debug, Default)]
pub struct Seen(HashMap<Key, Look>);

#[derive(Debug)]
struct Look {
    at: Instant,
    /// Whether the app said since that there is nothing.
    over: bool,
}

impl Seen {
    /// The person did something with the icon.
    pub fn mark(&mut self, key: Key, now: Instant) {
        let look = Look {
            at: now,
            over: false,
        };
        self.0.insert(key, look);
    }

    /// Takes in what the apps say now; what went isn't remembered.
    pub fn follow(&mut self, items: &[Item]) {
        self.0
            .retain(|key, _| items.iter().any(|item| item.key == *key));
        for item in items.iter().filter(|item| item.status != Status::Attention) {
            if let Some(look) = self.0.get_mut(&item.key) {
                look.over = true;
            }
        }
    }

    /// Whether the icon comes forward: its app asks, and it's news.
    pub fn wants(&self, item: &Item, now: Instant) -> bool {
        item.status == Status::Attention
            && self
                .0
                .get(&item.key)
                .is_none_or(|look| look.over && now.saturating_duration_since(look.at) >= SEEN)
    }

    /// In how long to look again: an app asks once more, too soon after it was seen to.
    pub fn next(&self, items: &[Item], now: Instant) -> Option<Duration> {
        let waiting = items.iter().filter_map(|item| {
            let look = self.0.get(&item.key)?;
            let left = SEEN.checked_sub(now.saturating_duration_since(look.at))?;
            (item.status == Status::Attention && look.over && !left.is_zero()).then_some(left)
        });
        waiting.min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(statuses: &[Status]) -> Vec<Item> {
        let made = statuses
            .iter()
            .zip((0..).map(Key))
            .map(|(status, key)| Item {
                key,
                id: format!("app/{key:?}"),
                name: "App".into(),
                program: "app".into(),
                label: String::new(),
                tooltip: "2 new".into(),
                status: *status,
                icon: skyarch_tray::Icon::default(),
                overlay: skyarch_tray::Icon::default(),
                has_menu: true,
                only_menu: false,
            });
        made.collect()
    }

    #[test]
    fn an_app_is_behind_the_arrow_unless_pinned_or_calling() {
        let all = items(&[Status::Active, Status::Passive, Status::Attention]);
        let place = |at: usize, pinned, wants| entry(&all[at], pinned, wants).place;
        assert_eq!(place(0, false, false), Place::Folded);
        assert_eq!(place(0, true, false), Place::Bar(20));
        // Nothing to see, also of a pinned one.
        assert_eq!(place(1, true, false), Place::Last);
        assert_eq!(place(2, false, true), Place::Bar(85));
        // Seen to.
        assert_eq!(place(2, false, false), Place::Folded);
        let calling = entry(&all[2], false, true);
        assert_eq!(calling.spoken, "App, background app, wants attention");
        // What the app says beyond its name isn't for those who only read the bar.
        assert_eq!(calling.hint, "App\n2 new");
    }

    #[test]
    fn an_app_has_attention_until_it_is_seen_to() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut all = items(&[Status::Attention]);
        let mut seen = Seen::default();
        seen.follow(&all);
        assert!(seen.wants(&all[0], start));
        seen.mark(all[0].key, start);
        // It goes on saying so: that is no news.
        assert!(!seen.wants(&all[0], at(600)));
        assert_eq!(seen.next(&all, at(1)), None);
        // Something else, but at once: a minute of peace.
        all[0].status = Status::Active;
        seen.follow(&all);
        all[0].status = Status::Attention;
        seen.follow(&all);
        assert!(!seen.wants(&all[0], at(10)));
        assert_eq!(seen.next(&all, at(10)), Some(Duration::from_secs(50)));
        assert!(seen.wants(&all[0], at(60)));
        assert_eq!(seen.next(&all, at(60)), None);
        seen.follow(&[]);
        assert!(seen.wants(&all[0], at(61)), "another one of the same app");
    }
}
