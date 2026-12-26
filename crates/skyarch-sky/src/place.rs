//! Where the sky is seen from: a city, known by its timezone.
//!
//! The timezone database (tzdata) names a principal city for every timezone and gives its
//! coordinates, in `zone1970.tab` and `zone.tab`. So the place needs no location service and no
//! city list of its own: it is the system timezone's city (`Europe/London` is London), or a city
//! the user names (`London`, `New York`, `America/New_York`), or plain coordinates
//! (`51.51, -0.13`).

use std::env;
use std::fs;
use std::path::PathBuf;

/// A place on Earth, in degrees: north and east positive.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// Its name: the city, or the coordinates as given.
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

impl Place {
    pub fn new(name: &str, latitude: f64, longitude: f64) -> Place {
        Place {
            name: name.to_owned(),
            latitude,
            longitude,
        }
    }

    /// The city of the system timezone (`TZ`, else `/etc/localtime`), if tzdata knows it.
    pub fn from_timezone() -> Option<Place> {
        find_in(&zone_tables(), &system_timezone()?)
    }

    /// A place by name: a timezone (`Europe/London`), its city (`London`, `new york`), or
    /// coordinates (`51.51, -0.13`).
    pub fn find(query: &str) -> Option<Place> {
        coordinates(query).or_else(|| find_in(&zone_tables(), query))
    }
}

/// The name of the system timezone, such as `Europe/London`.
fn system_timezone() -> Option<String> {
    let from_path = |path: &str| {
        path.split_once("zoneinfo/")
            .map(|(_, name)| name.to_owned())
    };
    if let Ok(tz) = env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if !tz.is_empty() {
            return Some(from_path(tz).unwrap_or_else(|| tz.to_owned()));
        }
    }
    let target = fs::read_link("/etc/localtime").ok()?;
    from_path(&target.to_string_lossy())
}

/// The text of tzdata's tables of timezones and their cities.
fn zone_tables() -> String {
    let dir =
        env::var_os("TZDIR").map_or_else(|| PathBuf::from("/usr/share/zoneinfo"), PathBuf::from);
    ["zone1970.tab", "zone.tab"]
        .iter()
        .filter_map(|name| fs::read_to_string(dir.join(name)).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The place `query` names in tzdata's tables (`text`): a timezone, or the city it is named after.
fn find_in(text: &str, query: &str) -> Option<Place> {
    let wanted = simplify(query);
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (_countries, at, zone) = (fields.next()?, fields.next()?, fields.next()?);
            Some((zone, at))
        })
        .find(|(zone, _)| {
            let city = zone.rsplit('/').next().unwrap_or(zone);
            simplify(zone) == wanted || simplify(city) == wanted
        })
        .and_then(|(zone, at)| {
            let (latitude, longitude) = iso6709(at)?;
            let city = zone.rsplit('/').next().unwrap_or(zone).replace('_', " ");
            Some(Place::new(&city, latitude, longitude))
        })
}

/// Lower case, with spaces for underscores and hyphens: `New_York` and `new york` match.
fn simplify(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| {
            if c == '_' || c == '-' {
                ' '
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

/// tzdata's coordinates, ISO 6709 sign-degrees-minutes[-seconds]: `+4813+01620` or
/// `+404251-0740023`.
fn iso6709(at: &str) -> Option<(f64, f64)> {
    let split = at[1..].find(['+', '-'])? + 1;
    let (lat, lon) = at.split_at(split);
    Some((angle(lat, 2)?, angle(lon, 3)?))
}

/// One signed angle of `degree_digits` degree digits, then minutes and maybe seconds.
fn angle(text: &str, degree_digits: usize) -> Option<f64> {
    let sign = match text.as_bytes().first()? {
        b'+' => 1.0,
        b'-' => -1.0,
        _ => return None,
    };
    let digits = &text[1..];
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let part =
        |from: usize, len: usize| -> Option<f64> { digits.get(from..from + len)?.parse().ok() };
    let degrees = part(0, degree_digits)?;
    let minutes = part(degree_digits, 2)?;
    let seconds = match digits.len() - degree_digits {
        2 => 0.0,
        4 => part(degree_digits + 2, 2)?,
        _ => return None,
    };
    Some(sign * (degrees + minutes / 60.0 + seconds / 3600.0))
}

/// Coordinates typed as two numbers, latitude then longitude: `51.51, -0.13` or `-33.9 151.2`.
fn coordinates(query: &str) -> Option<Place> {
    let mut numbers = query
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::parse::<f64>);
    let latitude = numbers.next()?.ok()?;
    let longitude = numbers.next()?.ok()?;
    if numbers.next().is_some() || latitude.abs() > 90.0 || longitude.abs() > 180.0 {
        return None;
    }
    Some(Place::new(query.trim(), latitude, longitude))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "# tzdata\n\
        GB\t+513030-0000731\tEurope/London\n\
        US\t+404251-0740023\tAmerica/New_York\tEastern (most areas)\n\
        AU\t-3352+15113\tAustralia/Sydney\tNew South Wales (most areas)\n";

    fn near(place: &Place, latitude: f64, longitude: f64) -> bool {
        (place.latitude - latitude).abs() < 1e-3 && (place.longitude - longitude).abs() < 1e-3
    }

    #[test]
    fn coordinates_of_tzdata() {
        assert_eq!(
            iso6709("+4852+00220"),
            Some((48.0 + 52.0 / 60.0, 2.0 + 20.0 / 60.0))
        );
        let (lat, lon) = iso6709("+404251-0740023").unwrap();
        assert!((lat - 40.714_167).abs() < 1e-5 && (lon + 74.006_389).abs() < 1e-5);
        assert_eq!(iso6709("+48a2+00220"), None);
    }

    #[test]
    fn a_city_by_its_timezone_or_its_name() {
        let london = find_in(TABLE, "Europe/London").unwrap();
        assert_eq!(london.name, "London");
        assert!(near(&london, 51.508_333, -0.125_278));
        let new_york = find_in(TABLE, "new york").unwrap();
        assert_eq!(new_york.name, "New York");
        assert!(near(
            &find_in(TABLE, "SYDNEY").unwrap(),
            -33.866_667,
            151.216_667
        ));
        assert_eq!(find_in(TABLE, "Atlantis"), None);
    }

    #[test]
    fn typed_coordinates() {
        let place = Place::find("51.51, -0.13").unwrap();
        assert!(near(&place, 51.51, -0.13));
        assert!(near(&Place::find("-33.9 151.2").unwrap(), -33.9, 151.2));
        assert_eq!(coordinates("91, 0"), None);
        assert_eq!(coordinates("London"), None);
    }
}
