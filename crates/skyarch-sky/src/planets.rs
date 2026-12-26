//! The naked-eye planets: where they are and how bright, from approximate orbital elements.

use std::f64::consts::PI;

use crate::{J2000, precess};

/// The obliquity of the ecliptic at J2000, in degrees.
const OBLIQUITY: f64 = 23.439_28;

/// A planet bright enough to see without a telescope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Planet {
    Mercury,
    Venus,
    Mars,
    Jupiter,
    Saturn,
}

/// Orbital elements at J2000 and their change per Julian century: semi-major axis (au),
/// eccentricity, inclination, mean longitude, longitude of perihelion and longitude of the
/// ascending node (degrees). Standish, table 1 (1800–2050), J2000 ecliptic and equinox.
struct Elements {
    at: [f64; 6],
    rate: [f64; 6],
}

const EARTH: Elements = Elements {
    at: [
        1.000_002_61,
        0.016_711_23,
        -0.000_015_31,
        100.464_571_66,
        102.937_681_93,
        0.0,
    ],
    rate: [
        0.000_005_62,
        -0.000_043_92,
        -0.012_946_68,
        35_999.372_449_81,
        0.323_273_64,
        0.0,
    ],
};

/// Where a planet appears from Earth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Seen {
    /// Right ascension and declination of date, degrees.
    pub ra: f64,
    pub dec: f64,
    /// Visual magnitude.
    pub magnitude: f64,
}

impl Planet {
    pub const ALL: [Planet; 5] = [
        Planet::Mercury,
        Planet::Venus,
        Planet::Mars,
        Planet::Jupiter,
        Planet::Saturn,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Planet::Mercury => "Mercury",
            Planet::Venus => "Venus",
            Planet::Mars => "Mars",
            Planet::Jupiter => "Jupiter",
            Planet::Saturn => "Saturn",
        }
    }

    fn elements(self) -> Elements {
        match self {
            Planet::Mercury => Elements {
                at: [
                    0.387_099_27,
                    0.205_635_93,
                    7.004_979_02,
                    252.250_323_50,
                    77.457_796_28,
                    48.330_765_93,
                ],
                rate: [
                    0.000_000_37,
                    0.000_019_06,
                    -0.005_947_49,
                    149_472.674_111_75,
                    0.160_476_89,
                    -0.125_340_81,
                ],
            },
            Planet::Venus => Elements {
                at: [
                    0.723_335_66,
                    0.006_776_72,
                    3.394_676_05,
                    181.979_099_50,
                    131.602_467_18,
                    76.679_842_55,
                ],
                rate: [
                    0.000_003_90,
                    -0.000_041_07,
                    -0.000_788_90,
                    58_517.815_387_29,
                    0.002_683_29,
                    -0.277_694_18,
                ],
            },
            Planet::Mars => Elements {
                at: [
                    1.523_710_34,
                    0.093_394_10,
                    1.849_691_42,
                    -4.553_432_05,
                    -23.943_629_59,
                    49.559_538_91,
                ],
                rate: [
                    0.000_018_47,
                    0.000_078_82,
                    -0.008_131_31,
                    19_140.302_684_99,
                    0.444_410_88,
                    -0.292_573_43,
                ],
            },
            Planet::Jupiter => Elements {
                at: [
                    5.202_887_00,
                    0.048_386_24,
                    1.304_396_95,
                    34.396_440_51,
                    14.728_479_83,
                    100.473_909_09,
                ],
                rate: [
                    -0.000_116_07,
                    -0.000_132_53,
                    -0.001_837_14,
                    3_034.746_127_75,
                    0.212_526_68,
                    0.204_691_06,
                ],
            },
            Planet::Saturn => Elements {
                at: [
                    9.536_675_94,
                    0.053_861_79,
                    2.485_991_87,
                    49.954_244_23,
                    92.598_878_31,
                    113.662_424_48,
                ],
                rate: [
                    -0.001_250_60,
                    -0.000_509_91,
                    0.001_936_09,
                    1_222.493_622_01,
                    -0.418_972_16,
                    -0.288_677_94,
                ],
            },
        }
    }

    /// The planet as seen from Earth at the Julian day `jd`.
    pub(crate) fn seen(self, jd: f64) -> Seen {
        let t = (jd - J2000) / 36_525.0;
        let planet = heliocentric(&self.elements(), t);
        let earth = heliocentric(&EARTH, t);
        let geocentric = [
            planet[0] - earth[0],
            planet[1] - earth[1],
            planet[2] - earth[2],
        ];
        let (ra, dec) = equatorial(geocentric);
        let (ra, dec) = precess(ra, dec, jd);
        let (r, delta, big_r) = (length(planet), length(geocentric), length(earth));
        // The phase angle: Sun–planet–Earth.
        let i = ((r * r + delta * delta - big_r * big_r) / (2.0 * r * delta))
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        let distance = 5.0 * (r * delta).log10();
        // The Astronomical Almanac's magnitudes (Meeus 41), with Saturn's rings as they tilt
        // towards us (Meeus 45).
        let magnitude = distance
            + match self {
                Planet::Mercury => -0.42 + 0.0380 * i - 0.000_273 * i * i + 0.000_002 * i * i * i,
                Planet::Venus => -4.40 + 0.0009 * i + 0.000_239 * i * i - 0.000_000_65 * i * i * i,
                Planet::Mars => -1.52 + 0.016 * i,
                Planet::Jupiter => -9.40 + 0.005 * i,
                Planet::Saturn => {
                    let tilt = ring_tilt(geocentric, t).to_radians().sin().abs();
                    -8.88 - 2.60 * tilt + 1.25 * tilt * tilt
                }
            };
        Seen { ra, dec, magnitude }
    }
}

/// The Sun's right ascension and declination of date, degrees.
pub fn sun(jd: f64) -> (f64, f64) {
    let earth = heliocentric(&EARTH, (jd - J2000) / 36_525.0);
    let (ra, dec) = equatorial([-earth[0], -earth[1], -earth[2]]);
    precess(ra, dec, jd)
}

/// How far Saturn's rings are tilted towards Earth, degrees, from Saturn's geocentric J2000
/// ecliptic position (Meeus 45.1–45.3, with the ecliptic of J2000 for that of date).
fn ring_tilt(geocentric: [f64; 3], t: f64) -> f64 {
    let incline = (28.075_216 - 0.012_998 * t + 0.000_004 * t * t).to_radians();
    let node = (169.508_470 + 1.394_681 * t + 0.000_412 * t * t).to_radians();
    let longitude = geocentric[1].atan2(geocentric[0]);
    let latitude = (geocentric[2] / length(geocentric)).asin();
    (incline.sin() * latitude.cos() * (longitude - node).sin() - incline.cos() * latitude.sin())
        .asin()
        .to_degrees()
}

/// Heliocentric position in au, J2000 ecliptic, `t` Julian centuries after J2000.
fn heliocentric(elements: &Elements, t: f64) -> [f64; 3] {
    let at = |k: usize| elements.at[k] + elements.rate[k] * t;
    let (a, e) = (at(0), at(1));
    let (i, l, perihelion, node) = (
        at(2).to_radians(),
        at(3).to_radians(),
        at(4).to_radians(),
        at(5).to_radians(),
    );
    let omega = perihelion - node;
    let mean_anomaly = (l - perihelion + PI).rem_euclid(2.0 * PI) - PI;
    // Kepler's equation, by Newton's method from the mean anomaly.
    let mut ecc = mean_anomaly + e * mean_anomaly.sin();
    for _ in 0..8 {
        ecc -= (ecc - e * ecc.sin() - mean_anomaly) / (1.0 - e * ecc.cos());
    }
    let x = a * (ecc.cos() - e);
    let y = a * (1.0 - e * e).sqrt() * ecc.sin();
    let (co, so, cn, sn, ci, si) = (
        omega.cos(),
        omega.sin(),
        node.cos(),
        node.sin(),
        i.cos(),
        i.sin(),
    );
    [
        (co * cn - so * sn * ci) * x + (-so * cn - co * sn * ci) * y,
        (co * sn + so * cn * ci) * x + (-so * sn + co * cn * ci) * y,
        (so * si) * x + (co * si) * y,
    ]
}

/// J2000 ecliptic coordinates to J2000 right ascension and declination, degrees.
fn equatorial(v: [f64; 3]) -> (f64, f64) {
    let eps = OBLIQUITY.to_radians();
    let (x, y, z) = (
        v[0],
        v[1] * eps.cos() - v[2] * eps.sin(),
        v[1] * eps.sin() + v[2] * eps.cos(),
    );
    let ra = y.atan2(x).to_degrees().rem_euclid(360.0);
    let dec = (z / length([x, y, z])).asin().to_degrees();
    (ra, dec)
}

fn length(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{julian_day_utc, separation};

    /// The angle between a planet and the Sun, degrees.
    fn elongation(planet: Planet, jd: f64) -> f64 {
        let seen = planet.seen(jd);
        let (ra, dec) = sun(jd);
        separation(seen.ra, seen.dec, ra, dec)
    }

    #[test]
    fn the_sun_at_the_equinox_and_the_solstice() {
        // March equinox 2024 March 20, 03:06 UTC: on the equator, at right ascension 0.
        let (ra, dec) = sun(julian_day_utc(2024, 3, 20, 3.1));
        assert!(dec.abs() < 0.05, "{dec}");
        assert!(ra < 0.1 || ra > 359.9, "{ra}");
        // June solstice 2024 June 20, 20:51 UTC: the tropic of Cancer.
        let (_, dec) = sun(julian_day_utc(2024, 6, 20, 20.85));
        assert!((dec - 23.44).abs() < 0.05, "{dec}");
    }

    #[test]
    fn the_great_conjunction_of_2020() {
        // Jupiter and Saturn, 2020 December 21: 0.1° apart, the closest since 1623.
        let jd = julian_day_utc(2020, 12, 21, 18.0);
        let (j, s) = (Planet::Jupiter.seen(jd), Planet::Saturn.seen(jd));
        let apart = separation(j.ra, j.dec, s.ra, s.dec);
        assert!(apart < 0.25, "{apart}");
        assert!((j.magnitude + 2.0).abs() < 0.3, "{}", j.magnitude);
        assert!((s.magnitude - 0.6).abs() < 0.4, "{}", s.magnitude);
    }

    #[test]
    fn mars_at_opposition() {
        // 2020 October 13: opposite the Sun, magnitude −2.6.
        let jd = julian_day_utc(2020, 10, 13, 23.0);
        assert!(elongation(Planet::Mars, jd) > 175.0);
        let magnitude = Planet::Mars.seen(jd).magnitude;
        assert!((magnitude + 2.6).abs() < 0.3, "{magnitude}");
    }

    #[test]
    fn venus_at_greatest_elongation() {
        // 2020 March 24: 46.1° east of the Sun, magnitude −4.4.
        let jd = julian_day_utc(2020, 3, 24, 1.0);
        let angle = elongation(Planet::Venus, jd);
        assert!((angle - 46.1).abs() < 0.5, "{angle}");
        let magnitude = Planet::Venus.seen(jd).magnitude;
        assert!((magnitude + 4.4).abs() < 0.3, "{magnitude}");
    }

    #[test]
    fn mercury_at_greatest_elongation() {
        // 2024 March 24: 18.7° east of the Sun.
        let angle = elongation(Planet::Mercury, julian_day_utc(2024, 3, 24, 23.0));
        assert!((angle - 18.7).abs() < 0.5, "{angle}");
    }
}
