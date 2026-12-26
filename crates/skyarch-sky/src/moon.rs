//! The Moon: where it stands, how much of it is lit, and which way its lit side faces.
//!
//! Its position is the Astronomical Almanac's low-precision series (good to about 0.3°), with the
//! parallax that shifts it by up to a degree depending on where on Earth it is seen from. Its
//! phase follows from its angle from the Sun.

use crate::{Horizontal, J2000, Place, horizontal, separation, sun};

/// The Moon as seen from a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moon {
    /// Where it stands, parallax included; below the horizon when the altitude is negative.
    pub position: Horizontal,
    /// The share of its disc that is lit: 0 new, 0.5 a quarter, 1 full.
    pub lit: f64,
    /// Which way its lit side faces, in degrees: 0 straight up (towards higher altitude), 90
    /// towards higher azimuth (to the right, seen from below), and so on round. The lit side
    /// faces the Sun.
    pub lit_side: f64,
    /// Which way its north faces, the same way round: towards the celestial north pole. Its
    /// face (the maria) turns with it, upright when it is due south of a northern place and
    /// upside down seen from the south.
    pub north_side: f64,
}

/// The Moon at `place` at the Julian day `jd`.
pub fn moon(jd: f64, place: &Place) -> Moon {
    let (ra, dec, parallax) = equatorial(jd);
    let mut position = horizontal(ra, dec, jd, place);
    // Seen from the surface rather than the centre of the Earth, the Moon stands lower.
    position.altitude -= parallax * position.altitude.to_radians().cos();

    let (sun_ra, sun_dec) = sun(jd);
    let elongation = separation(ra, dec, sun_ra, sun_dec);
    // The phase angle (Sun–Moon–Earth) is all but the supplement of the elongation.
    let lit = (1.0 - elongation.to_radians().cos()) / 2.0;

    let lit_side = bearing(&position, &horizontal(sun_ra, sun_dec, jd, place));
    let pole = Horizontal {
        altitude: place.latitude,
        azimuth: 0.0,
    };
    Moon {
        position,
        lit,
        lit_side,
        north_side: bearing(&position, &pole),
    }
}

/// The direction from `from` towards `to` along the great circle through both, in degrees: 0
/// towards higher altitude, 90 towards higher azimuth.
fn bearing(from: &Horizontal, to: &Horizontal) -> f64 {
    let (alt1, alt2) = (from.altitude.to_radians(), to.altitude.to_radians());
    let across = (to.azimuth - from.azimuth).to_radians();
    (across.sin() * alt2.cos())
        .atan2(alt1.cos() * alt2.sin() - alt1.sin() * alt2.cos() * across.cos())
        .to_degrees()
        .rem_euclid(360.0)
}

/// The Moon's geocentric right ascension and declination of date and its horizontal parallax,
/// degrees.
fn equatorial(jd: f64) -> (f64, f64, f64) {
    let (longitude, latitude, parallax) = ecliptic(jd);
    let t = (jd - J2000) / 36_525.0;
    let eps = (23.439_291 - 0.013_004 * t).to_radians();
    let (l, b) = (longitude.to_radians(), latitude.to_radians());
    let ra = (l.sin() * eps.cos() - b.tan() * eps.sin())
        .atan2(l.cos())
        .to_degrees()
        .rem_euclid(360.0);
    let dec = (b.sin() * eps.cos() + b.cos() * eps.sin() * l.sin())
        .asin()
        .to_degrees();
    (ra, dec, parallax)
}

/// Ecliptic longitude and latitude of date and horizontal parallax, degrees: the Astronomical
/// Almanac's low-precision formulas.
fn ecliptic(jd: f64) -> (f64, f64, f64) {
    let t = (jd - J2000) / 36_525.0;
    let sin = |a: f64, b: f64| (a + b * t).to_radians().sin();
    let cos = |a: f64, b: f64| (a + b * t).to_radians().cos();
    let longitude = 218.32 + 481_267.881 * t + 6.29 * sin(135.0, 477_198.87)
        - 1.27 * sin(259.3, -413_335.36)
        + 0.66 * sin(235.7, 890_534.22)
        + 0.21 * sin(269.9, 954_397.74)
        - 0.19 * sin(357.5, 35_999.05)
        - 0.11 * sin(186.5, 966_404.03);
    let latitude = 5.13 * sin(93.3, 483_202.02) + 0.28 * sin(228.2, 960_400.89)
        - 0.28 * sin(318.3, 6_003.15)
        - 0.17 * sin(217.6, -407_332.21);
    let parallax = 0.9508
        + 0.0518 * cos(135.0, 477_198.87)
        + 0.0095 * cos(259.3, -413_335.36)
        + 0.0078 * cos(235.7, 890_534.22)
        + 0.0028 * cos(269.9, 954_397.74);
    (longitude.rem_euclid(360.0), latitude, parallax)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::julian_day_utc;

    #[test]
    fn where_meeus_finds_it() {
        // Meeus example 47.a: 1992 April 12, 0h TD: λ 133.162655°, β −3.229126°, π 0.991990°.
        let (longitude, latitude, parallax) = ecliptic(julian_day_utc(1992, 4, 12, 0.0));
        assert!((longitude - 133.162_655).abs() < 0.3, "{longitude}");
        assert!((latitude + 3.229_126).abs() < 0.2, "{latitude}");
        assert!((parallax - 0.991_990).abs() < 0.01, "{parallax}");
    }

    #[test]
    fn the_phases_of_january_2024() {
        let london = Place::new("London", 51.51, -0.13);
        let at = |day: u32, hour: f64| moon(julian_day_utc(2024, 1, day, hour), &london).lit;
        // New moon January 11, 11:57 UTC; first quarter January 18, 03:53; full January 25, 17:54.
        assert!(at(11, 11.95) < 0.01);
        assert!((at(18, 3.88) - 0.5).abs() < 0.03);
        assert!(at(25, 17.9) > 0.99);
    }

    #[test]
    fn a_waxing_moon_is_lit_towards_the_setting_sun() {
        // A few days after new moon, at dusk in London: the Moon low in the south-west, lit on its
        // lower right, where the Sun went down.
        let london = Place::new("London", 51.51, -0.13);
        let crescent = moon(julian_day_utc(2024, 1, 14, 17.0), &london);
        // As PyEphem has it: 21.8° up, at 209.2°, 14% lit.
        let Horizontal { altitude, azimuth } = crescent.position;
        assert!((altitude - 21.8).abs() < 1.0, "{crescent:?}");
        assert!((azimuth - 209.2).abs() < 1.0, "{crescent:?}");
        assert!((90.0..200.0).contains(&crescent.lit_side), "{crescent:?}");
        assert!((crescent.lit - 0.14).abs() < 0.03, "{crescent:?}");
    }

    #[test]
    fn its_north_is_up_due_south_and_down_from_the_south() {
        let at = |altitude, azimuth| Horizontal { altitude, azimuth };
        // Due south of a northern place, the pole is straight up over the zenith; west of south
        // it leans towards higher azimuth, east of south the other way.
        assert!(
            bearing(&at(30.0, 180.0), &at(48.0, 0.0))
                .min(360.0 - bearing(&at(30.0, 180.0), &at(48.0, 0.0)))
                < 1e-9
        );
        let west = bearing(&at(30.0, 200.0), &at(48.0, 0.0));
        let east = bearing(&at(30.0, 160.0), &at(48.0, 0.0));
        assert!((0.0..90.0).contains(&west), "{west}");
        assert!((west + east - 360.0).abs() < 1e-9, "{west} {east}");
        // Due north of a southern place, the north pole is below the horizon behind it: down.
        let south = bearing(&at(30.0, 0.0), &at(-34.0, 0.0));
        assert!((south - 180.0).abs() < 1e-9, "{south}");
    }
}
