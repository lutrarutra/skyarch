//! The night sky over a place: where the bright stars and the planets are, at a time.
//!
//! The wallpaper draws the real sky, so its stars are the stars above the user. This crate works
//! it out offline, with no network and no location service: the place is a city (the system
//! timezone's by default, see [`Place`]) and the stars come from the Yale Bright Star Catalogue,
//! built in. The planets (Mercury to Saturn) come from JPL's approximate orbital elements
//! (Standish, "Keplerian Elements for Approximate Positions of the Major Planets", valid
//! 1800–2050, good to well under a degree), and their brightness from the Astronomical Almanac's
//! formulas as Meeus gives them (Astronomical Algorithms, chapter 41). The Moon, with its phase,
//! comes from the Almanac's low-precision series (see [`moon`]).
//!
//! Accuracy is what a picture needs: a fraction of a degree. There is no nutation, aberration,
//! refraction or proper motion; precession from J2000 is applied, as it moves the stars by a
//! third of a degree this century.

mod moon;
mod place;
mod planets;

use std::f64::consts::PI;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub use moon::{Moon, moon};
pub use place::Place;
pub use planets::{Planet, sun};

/// The Julian day of J2000.0 (2000 January 1, 12:00 TT, here taken as UTC).
const J2000: f64 = 2_451_545.0;

/// The bright stars: right ascension and declination (degrees, J2000) and visual magnitude.
const STARS: &str = include_str!("../data/stars.txt");

/// A direction in the sky as seen from a place, in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Horizontal {
    /// Height above the horizon: 0 on it, 90 overhead, negative below it.
    pub altitude: f64,
    /// Compass direction: 0 north, 90 east, 180 south, 270 west.
    pub azimuth: f64,
}

/// What a point of light in the sky is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Star,
    Planet(Planet),
}

/// A star or planet above the horizon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub kind: Kind,
    /// Visual magnitude: smaller is brighter (Sirius −1.5, Venus about −4, the faintest stars
    /// here 5).
    pub magnitude: f64,
    pub position: Horizontal,
}

/// The stars and planets above the horizon at `place` at the Julian day `jd`, brightest first.
pub fn sky(jd: f64, place: &Place) -> Vec<Body> {
    let mut bodies: Vec<Body> = stars()
        .iter()
        .filter_map(|&(ra, dec, magnitude)| {
            let (ra, dec) = precess(ra, dec, jd);
            let position = horizontal(ra, dec, jd, place);
            (position.altitude >= 0.0).then_some(Body {
                kind: Kind::Star,
                magnitude,
                position,
            })
        })
        .collect();
    for planet in Planet::ALL {
        let seen = planet.seen(jd);
        let position = horizontal(seen.ra, seen.dec, jd, place);
        if position.altitude >= 0.0 {
            bodies.push(Body {
                kind: Kind::Planet(planet),
                magnitude: seen.magnitude,
                position,
            });
        }
    }
    bodies.sort_by(|a, b| a.magnitude.total_cmp(&b.magnitude));
    bodies
}

/// The Julian day of a moment.
pub fn julian_day(time: SystemTime) -> f64 {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64(),
        Err(before) => -before.duration().as_secs_f64(),
    };
    seconds / 86_400.0 + 2_440_587.5
}

/// The Julian day of a UTC date and time (Gregorian calendar; `hour` may have a fraction).
pub fn julian_day_utc(year: i32, month: u32, day: u32, hour: f64) -> f64 {
    // Meeus, Astronomical Algorithms, chapter 7.
    let (y, m) = if month <= 2 {
        (f64::from(year - 1), f64::from(month + 12))
    } else {
        (f64::from(year), f64::from(month))
    };
    let a = (y / 100.0).floor();
    let b = 2.0 - a + (a / 4.0).floor();
    (365.25 * (y + 4716.0)).floor()
        + (30.6001 * (m + 1.0)).floor()
        + f64::from(day)
        + hour / 24.0
        + b
        - 1524.5
}

/// Greenwich mean sidereal time, in degrees (Meeus 12.4).
pub fn sidereal_time(jd: f64) -> f64 {
    let d = jd - J2000;
    let t = d / 36_525.0;
    (280.460_618_37 + 360.985_647_366_29 * d + 0.000_387_933 * t * t - t * t * t / 38_710_000.0)
        .rem_euclid(360.0)
}

/// Equatorial coordinates of date (degrees) as seen from `place`.
pub fn horizontal(ra: f64, dec: f64, jd: f64, place: &Place) -> Horizontal {
    let hour_angle = (sidereal_time(jd) + place.longitude - ra).to_radians();
    let (lat, dec) = (place.latitude.to_radians(), dec.to_radians());
    let altitude = (lat.sin() * dec.sin() + lat.cos() * dec.cos() * hour_angle.cos()).asin();
    let azimuth = (-hour_angle.sin() * dec.cos())
        .atan2(lat.cos() * dec.sin() - lat.sin() * dec.cos() * hour_angle.cos());
    Horizontal {
        altitude: altitude.to_degrees(),
        azimuth: azimuth.to_degrees().rem_euclid(360.0),
    }
}

/// J2000 right ascension and declination (degrees) moved to the equinox of `jd` (Meeus 21.2–21.4).
pub fn precess(ra: f64, dec: f64, jd: f64) -> (f64, f64) {
    let t = (jd - J2000) / 36_525.0;
    let arcsec = |s: f64| (s / 3600.0).to_radians();
    let zeta = arcsec(2306.2181 * t + 0.30188 * t * t + 0.017_998 * t * t * t);
    let z = arcsec(2306.2181 * t + 1.09468 * t * t + 0.018_203 * t * t * t);
    let theta = arcsec(2004.3109 * t - 0.42665 * t * t - 0.041_833 * t * t * t);
    let (ra0, dec0) = (ra.to_radians(), dec.to_radians());
    let a = dec0.cos() * (ra0 + zeta).sin();
    let b = theta.cos() * dec0.cos() * (ra0 + zeta).cos() - theta.sin() * dec0.sin();
    let c = theta.sin() * dec0.cos() * (ra0 + zeta).cos() + theta.cos() * dec0.sin();
    let ra = (a.atan2(b) + z).rem_euclid(2.0 * PI);
    (ra.to_degrees(), c.clamp(-1.0, 1.0).asin().to_degrees())
}

/// The angle between two directions given as right ascension and declination, in degrees.
pub fn separation(ra1: f64, dec1: f64, ra2: f64, dec2: f64) -> f64 {
    let (ra1, dec1, ra2, dec2) = (
        ra1.to_radians(),
        dec1.to_radians(),
        ra2.to_radians(),
        dec2.to_radians(),
    );
    (dec1.sin() * dec2.sin() + dec1.cos() * dec2.cos() * (ra1 - ra2).cos())
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

/// The catalogue, read once.
fn stars() -> &'static [(f64, f64, f64)] {
    static PARSED: OnceLock<Vec<(f64, f64, f64)>> = OnceLock::new();
    PARSED.get_or_init(|| {
        STARS
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut fields = line.split_whitespace().map(str::parse::<f64>);
                Some((
                    fields.next()?.ok()?,
                    fields.next()?.ok()?,
                    fields.next()?.ok()?,
                ))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_is_all_there() {
        let stars = stars();
        assert_eq!(stars.len(), 1630);
        // Sirius, the brightest, first.
        let (ra, dec, magnitude) = stars[0];
        assert!((ra - 101.287).abs() < 1e-9 && (dec + 16.716).abs() < 1e-9);
        assert!((magnitude + 1.46).abs() < 1e-9);
    }

    #[test]
    fn julian_days() {
        assert_eq!(julian_day_utc(2000, 1, 1, 12.0), J2000);
        // Meeus example 7.a: 1957 October 4.81.
        assert!((julian_day_utc(1957, 10, 4, 0.81 * 24.0) - 2_436_116.31).abs() < 1e-6);
        assert_eq!(julian_day(UNIX_EPOCH), 2_440_587.5);
    }

    #[test]
    fn sidereal_time_at_j2000() {
        assert!((sidereal_time(J2000) - 280.460_618_37).abs() < 1e-9);
        // Meeus example 12.a: 1987 April 10, 0h UT, 13h10m46.3668s.
        let gmst = sidereal_time(julian_day_utc(1987, 4, 10, 0.0));
        assert!((gmst - 197.693_195).abs() < 1e-4, "{gmst}");
    }

    #[test]
    fn precession_matches_meeus() {
        // Meeus example 21.b, without proper motion: θ Persei to 2028 November 13.19.
        let jd = julian_day_utc(2028, 11, 13, 0.19 * 24.0);
        let (ra, dec) = precess(41.049_942, 49.228_467, jd);
        assert!((ra - 41.547_214).abs() < 0.01, "{ra}");
        assert!((dec - 49.348_483).abs() < 0.01, "{dec}");
    }

    #[test]
    fn polaris_stands_at_the_latitude() {
        let london = Place::new("London", 51.51, -0.13);
        let jd = julian_day_utc(2026, 12, 20, 21.0);
        let (ra, dec) = precess(37.954, 89.264, jd);
        let polaris = horizontal(ra, dec, jd, &london);
        assert!((polaris.altitude - 51.51).abs() < 1.0, "{polaris:?}");
        assert!(
            polaris.azimuth < 2.0 || polaris.azimuth > 358.0,
            "{polaris:?}"
        );
    }

    #[test]
    fn the_sky_over_a_city() {
        let london = Place::new("London", 51.51, -0.13);
        let bodies = sky(julian_day_utc(2026, 12, 20, 21.0), &london);
        // About half the catalogue is up at any time; brightest first; all above the horizon.
        assert!((600..1100).contains(&bodies.len()), "{}", bodies.len());
        assert!(bodies.windows(2).all(|w| w[0].magnitude <= w[1].magnitude));
        assert!(bodies.iter().all(|b| b.position.altitude >= 0.0));
    }
}
