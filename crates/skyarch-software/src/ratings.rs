//! How many people have rated each app: the sign that many use it, which no catalogue has.
//!
//! The Open Desktop Ratings Service of GNOME's collects the ratings that GNOME Software and Discover
//! ask people for, and publishes how many each app has in one file, for such programs to fetch as a
//! whole. So nobody learns from it what is looked for here. Anybody can rate, and an app that comes
//! with many desktops has more than its share: it is one part of the order things are found in, and
//! nothing else is decided by it.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use serde::Deserialize;

/// Where the file is.
pub const RATINGS_URL: &str = "https://odrs.gnome.org/1.0/reviews/api/ratings";
/// The most that is read of it. It is 2 MB in December 2026.
pub const MAX_RATINGS: u64 = 32 << 20;

/// How many ratings each app has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ratings {
    /// By the app's ID as [`plain`] has it.
    total: HashMap<String, u32>,
}

/// What the file says of an app: the ratings of each number of stars, and of all.
#[derive(Debug, Deserialize)]
struct Rated {
    total: u32,
}

impl Ratings {
    pub fn read(path: &Path) -> Result<Ratings, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        Ratings::parse(BufReader::new(file.take(MAX_RATINGS)))
    }

    pub fn parse(json: impl Read) -> Result<Ratings, String> {
        let rated: HashMap<String, Rated> =
            serde_json::from_reader(json).map_err(|e| format!("not the ratings of apps: {e}"))?;
        let mut total: HashMap<String, u32> = HashMap::with_capacity(rated.len());
        for (id, Rated { total: more }) in rated {
            // `org.gimp.GIMP` and `org.gimp.GIMP.desktop` are one app, in newer and older clients.
            let sum = total.entry(plain(&id)).or_default();
            *sum = sum.saturating_add(more);
        }
        Ok(Ratings { total })
    }

    /// How many ratings the app `id` has.
    pub fn of(&self, id: &str) -> u32 {
        self.total.get(&plain(id)).copied().unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.total.is_empty()
    }
}

fn plain(id: &str) -> String {
    let id = id.to_lowercase();
    id.strip_suffix(".desktop").unwrap_or(&id).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_has_the_ratings_of_both_its_ids() {
        let json = r#"{
            "org.gimp.GIMP": {"star0":0,"star1":1,"star2":0,"star3":0,"star4":2,"star5":7,"total":10},
            "org.gimp.GIMP.desktop": {"star0":0,"star1":0,"star2":0,"star3":0,"star4":0,"star5":5,"total":5},
            "kitty.desktop": {"total":3}}"#;
        let ratings = Ratings::parse(json.as_bytes()).unwrap();
        assert_eq!(ratings.of("org.gimp.GIMP"), 15);
        assert_eq!(ratings.of("kitty"), 3);
        assert_eq!(ratings.of("org.example.None"), 0);
    }

    #[test]
    fn another_file_is_an_error() {
        for wrong in ["", "<html></html>", "[1]", r#"{"a":{"total":-1}}"#] {
            assert!(Ratings::parse(wrong.as_bytes()).is_err(), "{wrong}");
        }
    }
}
