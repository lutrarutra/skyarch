//! skyarch's picture: a sun setting over the sea under the real night sky. The shell's wallpaper and the login
//! screen draw it.
//!
//! It is the "Dusk horizon" design (the half sun on the horizon, its reflection broken into ripples) and
//! over it the stars, planets and Moon as they stand above a city now, from
//! `skyarch-sky`: looking south from the northern hemisphere and north from the southern one,
//! about 120° of sky across a 16:9 screen, up to overhead (drawn shallower the higher it is).
//! The bright planets are the sparkles, the brightest the biggest; the Moon shows its phase, lit
//! on the side facing the Sun. The sun on the horizon is the design's, not the real one: the time
//! of day only moves the sky.

use std::f64::consts::PI;

use cairo::{Context, Gradient, LinearGradient, RadialGradient};
use skyarch_sky::{Horizontal, Kind, Moon, Place};

/// The design is drawn for a 1080-pixel-high screen and scaled to the monitor's height.
const DESIGN_HEIGHT: f64 = 1080.0;
/// The horizon, as a share of the height from the top.
const HORIZON: f64 = 640.0 / DESIGN_HEIGHT;
/// Degrees of sky the height of the sky would hold at the scale it has on the horizon (and
/// across the whole width). Higher up the scale shrinks, so that overhead is the top of the
/// screen: the Moon and planets can stand high, and the low sky keeps its true shape.
const SKY_DEGREES: f64 = 42.0;
/// Planets dimmer than this stay out: only the bright ones are drawn, as sparkles.
const PLANET_LIMIT: f64 = 2.0;
/// Where the place falls back to when neither the setting nor the timezone names one.
const FALLBACK: (&str, f64, f64) = ("Greenwich", 51.48, 0.0);

/// The colours of one look.
#[derive(Debug)]
pub struct Palette {
    /// The ground: the gap between sky and sea.
    ground: u32,
    sky_top: u32,
    sky_horizon: u32,
    /// The sun's glow along the horizon and its halo around it, their strongest alphas.
    glow: f64,
    halo: f64,
    /// The sun: its top, its body, its rim, and the red it turns low down; its sunspots.
    sun_top: u32,
    sun: u32,
    sun_rim: u32,
    sun_low: u32,
    sunspot: u32,
    sea: u32,
    ripples: u32,
    star: u32,
    planet: u32,
    /// The Moon's lit side: brightest under the Sun, `moon` across most of it, `moon_shade`
    /// towards the terminator. How strongly its dark side shows; its maria and halo, with
    /// their strongest alphas.
    moon_high: u32,
    moon: u32,
    moon_shade: u32,
    moon_dark: f64,
    maria: (u32, f64),
    moon_halo: (u32, f64),
}

pub const DARK: Palette = Palette {
    ground: 0x09090b,
    sky_top: 0x050a1a,
    sky_horizon: 0x172554,
    glow: 0.16,
    halo: 0.10,
    sun_top: 0xfb923c,
    sun: 0xf97316,
    sun_rim: 0xc2410c,
    sun_low: 0xdc2626,
    sunspot: 0x7c2d12,
    sea: 0x0c1638,
    ripples: 0xf97316,
    star: 0xffffff,
    planet: 0xfacc15,
    moon_high: 0xffffff,
    moon: 0xe4e4e7,
    moon_shade: 0x71717a,
    moon_dark: 0.10,
    maria: (0x71717a, 0.45),
    moon_halo: (0xe4e4e7, 0.06),
};

pub const LIGHT: Palette = Palette {
    ground: 0xfafafa,
    sky_top: 0xd6e2f8,
    sky_horizon: 0xf4ece3,
    glow: 0.24,
    halo: 0.14,
    sun_top: 0xfb923c,
    sun: 0xf97316,
    sun_rim: 0xc2410c,
    sun_low: 0xdc2626,
    sunspot: 0x7c2d12,
    sea: 0xc8d6f0,
    ripples: 0xea580c,
    star: 0x1e3a8a,
    planet: 0xd97706,
    moon_high: 0x64748b,
    moon: 0x475569,
    moon_shade: 0x1e293b,
    moon_dark: 0.10,
    maria: (0x1e293b, 0.40),
    moon_halo: (0xffffff, 0.25),
};

/// Sunspots, as the sun's own latitude and longitude of their middles and their radii, degrees:
/// a group of two and a lone one, in the belts either side of the equator where they appear.
const SUNSPOTS: [(f64, f64, f64); 3] = [(17.0, -32.0, 4.5), (14.0, -24.0, 2.8), (24.0, 38.0, 3.6)];
/// How many granules, the small bright cells of the sun's surface, cover the face it turns to
/// us (only those above the horizon show), and their radius in radians.
const GRANULES: u32 = 760;
const GRANULE: f64 = 0.042;

/// The Moon's maria, the dark plains of its near side: selenographic latitude and longitude (east
/// towards Mare Crisium) of their middles and their rough radii, degrees.
const MARIA: [(f64, f64, f64); 14] = [
    (28.0, -52.0, 17.0), // Oceanus Procellarum, north
    (5.0, -55.0, 14.0),  // Oceanus Procellarum, south
    (33.0, -16.0, 16.0), // Imbrium
    (56.0, -8.0, 6.0),   // Frigoris
    (57.0, 18.0, 5.0),   // Frigoris, east
    (28.0, 17.5, 9.0),   // Serenitatis
    (13.0, 3.6, 4.5),    // Vaporum
    (8.5, 31.4, 10.0),   // Tranquillitatis
    (17.0, 59.0, 7.0),   // Crisium
    (-8.0, 51.0, 8.5),   // Fecunditatis
    (-15.0, 35.0, 5.0),  // Nectaris
    (-21.0, -17.0, 9.5), // Nubium
    (-10.0, -23.0, 5.0), // Cognitum
    (-24.0, -39.0, 5.5), // Humorum
];

/// One line of the sun's reflection, in design pixels: how far below the horizon, its width,
/// how far it is shifted from the middle, its opacity, and maybe a shorter piece beside it
/// (its offset from the middle and width).
struct Ripple {
    below: f64,
    width: f64,
    shift: f64,
    alpha: f64,
    side: Option<(f64, f64)>,
}

const RIPPLES: [Ripple; 13] = [
    Ripple {
        below: 30.0,
        width: 212.2,
        shift: 1.5,
        alpha: 0.9,
        side: None,
    },
    Ripple {
        below: 60.0,
        width: 227.7,
        shift: -11.6,
        alpha: 0.83,
        side: Some((135.0, 51.3)),
    },
    Ripple {
        below: 90.0,
        width: 167.1,
        shift: -17.7,
        alpha: 0.77,
        side: None,
    },
    Ripple {
        below: 120.0,
        width: 156.8,
        shift: 0.5,
        alpha: 0.71,
        side: None,
    },
    Ripple {
        below: 150.0,
        width: 186.7,
        shift: 7.0,
        alpha: 0.64,
        side: Some((129.5, 58.9)),
    },
    Ripple {
        below: 180.0,
        width: 156.4,
        shift: -6.3,
        alpha: 0.57,
        side: None,
    },
    Ripple {
        below: 210.0,
        width: 115.3,
        shift: 12.3,
        alpha: 0.51,
        side: None,
    },
    Ripple {
        below: 240.0,
        width: 123.5,
        shift: -14.0,
        alpha: 0.45,
        side: Some((85.5, 43.5)),
    },
    Ripple {
        below: 270.0,
        width: 120.1,
        shift: -14.1,
        alpha: 0.38,
        side: None,
    },
    Ripple {
        below: 300.0,
        width: 94.3,
        shift: 16.9,
        alpha: 0.32,
        side: None,
    },
    Ripple {
        below: 330.0,
        width: 65.2,
        shift: -4.1,
        alpha: 0.25,
        side: Some((89.3, 63.9)),
    },
    Ripple {
        below: 360.0,
        width: 56.1,
        shift: -8.7,
        alpha: 0.18,
        side: None,
    },
    Ripple {
        below: 390.0,
        width: 44.2,
        shift: -16.2,
        alpha: 0.12,
        side: None,
    },
];

/// The place `city` names, else the system timezone's city, else Greenwich.
pub fn find_place(city: &str) -> Place {
    let city = city.trim();
    let found = if city.is_empty() {
        Place::from_timezone()
    } else {
        Place::find(city).or_else(|| {
            eprintln!("skyarch: no city {city:?} in the timezone database; using the timezone's");
            Place::from_timezone()
        })
    };
    found.unwrap_or_else(|| {
        let (name, latitude, longitude) = FALLBACK;
        eprintln!("skyarch: the timezone names no city; the sky is {name}'s");
        Place::new(name, latitude, longitude)
    })
}

/// How far up the sky's height an altitude stands, 0 on the horizon to 1 overhead: true to scale
/// near the horizon, shallower higher up, `1 − (1 − altitude/90)^p` with `p` = 90/SKY_DEGREES.
fn height_share(altitude: f64) -> f64 {
    1.0 - (1.0 - altitude.clamp(0.0, 90.0) / 90.0).powf(90.0 / SKY_DEGREES)
}

/// How many lines the sun's reflection has.
pub const LINES: usize = RIPPLES.len();

/// Draws the picture, `width` × `height` pixels, with the sky over `place` at the Julian day
/// `jd`, and the first `lines` of the sun's reflection: all ([`LINES`]), unless something stands there.
pub fn draw(
    cr: &Context,
    (width, height): (f64, f64),
    palette: &Palette,
    place: &Place,
    jd: f64,
    lines: usize,
) {
    let scale = height / DESIGN_HEIGHT;
    let horizon = height * HORIZON;
    let middle = width / 2.0;

    paint(cr, palette.ground, 1.0);
    let _ = cr.paint();

    // The sky, darkest at the top, and the sun's glow along the horizon.
    let sky = LinearGradient::new(0.0, 0.0, 0.0, horizon);
    stop(&sky, 0.0, palette.sky_top, 1.0);
    stop(&sky, 1.0, palette.sky_horizon, 1.0);
    let _ = cr.set_source(&sky);
    cr.rectangle(0.0, 0.0, width, horizon);
    let _ = cr.fill();
    let glow_height = 160.0 * scale;
    let glow = LinearGradient::new(0.0, horizon - glow_height, 0.0, horizon);
    stop(&glow, 0.0, palette.sun, 0.0);
    stop(&glow, 1.0, palette.sun, palette.glow);
    let _ = cr.set_source(&glow);
    cr.rectangle(0.0, horizon - glow_height, width, glow_height);
    let _ = cr.fill();

    // The stars and planets above the city, looking towards the equator.
    let facing = if place.latitude >= 0.0 { 180.0 } else { 0.0 };
    let per_degree = horizon / SKY_DEGREES;
    let project = |position: &Horizontal| {
        let across = (position.azimuth - facing + 540.0).rem_euclid(360.0) - 180.0;
        (
            middle + across * per_degree,
            horizon - horizon * height_share(position.altitude),
        )
    };
    for body in skyarch_sky::sky(jd, place) {
        let (x, y) = project(&body.position);
        if !(-20.0..width + 20.0).contains(&x) || y > horizon - 3.0 * scale {
            continue;
        }
        match body.kind {
            Kind::Star => {
                let radius = (2.6 - 0.38 * body.magnitude).clamp(0.7, 3.0) * scale;
                let alpha = (1.0 - 0.13 * (body.magnitude + 1.0)).clamp(0.25, 1.0);
                paint(cr, palette.star, alpha);
                cr.arc(x, y, radius, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
            Kind::Planet(_) if body.magnitude <= PLANET_LIMIT => {
                let radius = (13.0 - 2.5 * body.magnitude).clamp(7.0, 20.0) * scale;
                paint(cr, palette.planet, 1.0);
                sparkle(cr, x, y, radius);
                let _ = cr.fill();
            }
            Kind::Planet(_) => {}
        }
    }

    // The Moon, larger than life like the planets, so its phase and face show.
    let moon = skyarch_sky::moon(jd, place);
    let (x, y) = project(&moon.position);
    let radius = 24.0 * scale;
    if moon.position.altitude > 0.0
        && y < horizon - radius
        && (-radius..width + radius).contains(&x)
    {
        moon_disc(cr, x, y, radius, &moon, palette);
    }

    // The sun, half set: its halo fading into the sky; its body brighter at the top, redder low
    // down where its light crosses the most air, its surface grained and spotted, and deeper at
    // the rim.
    let sun = 110.0 * scale;
    let halo = RadialGradient::new(middle, horizon, sun, middle, horizon, sun * 1.9);
    stop(&halo, 0.0, palette.sun, palette.halo);
    stop(&halo, 1.0, palette.sun, 0.0);
    let _ = cr.set_source(&halo);
    cr.rectangle(
        middle - sun * 1.9,
        horizon - sun * 1.9,
        sun * 3.8,
        sun * 1.9,
    );
    let _ = cr.fill();
    let _ = cr.save();
    cr.arc(middle, horizon, sun, PI, 2.0 * PI);
    cr.close_path();
    cr.clip();
    let body = LinearGradient::new(0.0, horizon - sun, 0.0, horizon);
    stop(&body, 0.0, palette.sun_top, 1.0);
    stop(&body, 0.5, palette.sun, 1.0);
    stop(&body, 1.0, palette.sun, 1.0);
    let low = LinearGradient::new(0.0, horizon - sun * 0.6, 0.0, horizon);
    stop(&low, 0.0, palette.sun_low, 0.0);
    stop(&low, 1.0, palette.sun_low, 0.4);
    let rim = RadialGradient::new(middle, horizon, sun * 0.7, middle, horizon, sun);
    stop(&rim, 0.0, palette.sun_rim, 0.0);
    stop(&rim, 1.0, palette.sun_rim, 0.45);
    let _ = cr.set_source(&body);
    let _ = cr.paint();
    let _ = cr.set_source(&low);
    let _ = cr.paint();
    let _ = cr.save();
    cr.translate(middle, horizon);
    // The granules, spread evenly over the face (a Fibonacci lattice: even steps of the share
    // facing us, a golden angle round each time), their sizes varied but always the same.
    paint(cr, palette.sun_top, 0.16);
    let golden = PI * (3.0 - 5.0_f64.sqrt());
    for n in 0..GRANULES {
        let facing = 1.0 - (f64::from(n) + 0.5) / f64::from(GRANULES);
        let round = (1.0 - facing * facing).sqrt();
        let turn = f64::from(n) * golden;
        let (across, up) = (round * turn.cos(), round * turn.sin());
        if up <= 0.0 {
            continue;
        }
        let vary = f64::from(n.wrapping_mul(2_654_435_761) >> 24) / 255.0;
        sphere_spot(cr, sun, across, up, facing, GRANULE * (0.7 + 0.6 * vary));
    }
    for (latitude, longitude, radius) in SUNSPOTS {
        let (across, up, facing) = on_sphere(latitude, longitude);
        paint(cr, palette.sunspot, 0.35);
        sphere_spot(cr, sun, across, up, facing, radius.to_radians());
        paint(cr, palette.sunspot, 0.7);
        sphere_spot(cr, sun, across, up, facing, radius.to_radians() * 0.5);
    }
    let _ = cr.restore();
    let _ = cr.set_source(&rim);
    let _ = cr.paint();
    let _ = cr.restore();

    // The sea, a gap of ground below the horizon, and the sun's broken reflection.
    let sea_top = horizon + 12.0 * scale;
    paint(cr, palette.sea, 1.0);
    cr.rectangle(0.0, sea_top, width, height - sea_top);
    let _ = cr.fill();
    let thickness = 7.0 * scale;
    for ripple in RIPPLES.iter().take(lines) {
        let y = horizon + ripple.below * scale;
        if y > height {
            break;
        }
        let x = middle + (ripple.shift - ripple.width / 2.0) * scale;
        paint(cr, palette.ripples, ripple.alpha);
        bar(cr, x, y, ripple.width * scale, thickness);
        let _ = cr.fill();
        if let Some((offset, width)) = ripple.side {
            paint(cr, palette.ripples, ripple.alpha * 0.5);
            bar(cr, middle + offset * scale, y, width * scale, thickness);
            let _ = cr.fill();
        }
    }
}

/// Sets a colour, `0xRRGGBB`, with an opacity.
fn paint(cr: &Context, rgb: u32, alpha: f64) {
    let (r, g, b) = channels(rgb);
    cr.set_source_rgba(r, g, b, alpha);
}

fn stop(gradient: &Gradient, offset: f64, rgb: u32, alpha: f64) {
    let (r, g, b) = channels(rgb);
    gradient.add_color_stop_rgba(offset, r, g, b, alpha);
}

fn channels(rgb: u32) -> (f64, f64, f64) {
    let channel = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
    (channel(16), channel(8), channel(0))
}

/// A bar with round ends, its top-left corner at (`x`, `y`).
fn bar(cr: &Context, x: f64, y: f64, width: f64, height: f64) {
    let r = height / 2.0;
    cr.new_sub_path();
    cr.arc(x + width - r, y + r, r, -PI / 2.0, PI / 2.0);
    cr.arc(x + r, y + r, r, PI / 2.0, 3.0 * PI / 2.0);
    cr.close_path();
}

/// The Moon as it is lit: a halo as bright as it is full, its whole disc faint, and the lit
/// part shaded like a ball lit from the Sun's side, with its maria turned the way its north
/// faces.
fn moon_disc(cr: &Context, x: f64, y: f64, r: f64, moon: &Moon, palette: &Palette) {
    let (halo_rgb, halo_alpha) = palette.moon_halo;
    let halo = RadialGradient::new(x, y, r, x, y, r * 2.2);
    stop(&halo, 0.0, halo_rgb, halo_alpha * moon.lit);
    stop(&halo, 1.0, halo_rgb, 0.0);
    let _ = cr.set_source(&halo);
    cr.arc(x, y, r * 2.2, 0.0, 2.0 * PI);
    let _ = cr.fill();

    paint(cr, palette.moon, palette.moon_dark);
    cr.arc(x, y, r, 0.0, 2.0 * PI);
    let _ = cr.fill();
    if moon.lit < 0.005 {
        return;
    }
    // Turned so that +x points at the lit side (0° up, 90° towards higher azimuth, which is
    // right on the screen).
    let towards = moon.lit_side.to_radians();
    let turn = (-towards.cos()).atan2(towards.sin());
    let _ = cr.save();
    cr.translate(x, y);
    cr.rotate(turn);
    // The lit part: the half disc towards +x, then back along the terminator, half an ellipse
    // through (r·(1 − 2·lit), 0): the far edge when full, the near edge when new.
    cr.arc(0.0, 0.0, r, -PI / 2.0, PI / 2.0);
    let bulge = 1.0 - 2.0 * moon.lit;
    const STEPS: u32 = 32;
    for step in 1..=STEPS {
        let t = PI / 2.0 - PI * f64::from(step) / f64::from(STEPS);
        cr.line_to(bulge * r * t.cos(), r * t.sin());
    }
    cr.close_path();
    cr.clip();
    // Brightest where the Sun stands overhead: the middle when full, the limb at a quarter
    // (r·sin of the phase angle along +x), darker away from there.
    let overhead = r * (1.0 - (2.0 * moon.lit - 1.0).powi(2)).max(0.0).sqrt();
    let ball = RadialGradient::new(overhead, 0.0, 0.0, overhead, 0.0, r * 1.7);
    stop(&ball, 0.0, palette.moon_high, 1.0);
    stop(&ball, 0.4, palette.moon, 1.0);
    stop(&ball, 1.0, palette.moon_shade, 1.0);
    let _ = cr.set_source(&ball);
    let _ = cr.paint();
    // The maria, north up and east to the right as the Moon's own north stands, each drawn
    // narrower towards the limb, as it is seen more and more edge-on.
    cr.rotate(moon.north_side.to_radians() - turn);
    let (maria_rgb, maria_alpha) = palette.maria;
    paint(cr, maria_rgb, maria_alpha);
    for (latitude, longitude, radius) in MARIA {
        let (across, up, facing) = on_sphere(latitude, longitude);
        sphere_spot(cr, r, across, up, facing, radius.to_radians());
    }
    let _ = cr.restore();
}

/// Where a latitude and longitude (degrees; north up, east to the right) stand on a ball seen
/// face on: how far across and up its face, and how much it faces us, all out of 1.
fn on_sphere(latitude: f64, longitude: f64) -> (f64, f64, f64) {
    let (latitude, longitude) = (latitude.to_radians(), longitude.to_radians());
    (
        latitude.cos() * longitude.sin(),
        latitude.sin(),
        latitude.cos() * longitude.cos(),
    )
}

/// Fills a round spot `size` radians across on a ball of radius `r` centred on the origin, at a
/// point `on_sphere` gives: narrower towards the limb, where it is seen more and more edge-on.
fn sphere_spot(cr: &Context, r: f64, across: f64, up: f64, facing: f64, size: f64) {
    let size = r * size.sin();
    let _ = cr.save();
    cr.translate(across * r, -up * r);
    cr.rotate((-up).atan2(across));
    cr.scale(size * facing.max(0.05), size);
    cr.arc(0.0, 0.0, 1.0, 0.0, 2.0 * PI);
    let _ = cr.restore();
    let _ = cr.fill();
}

/// The four-pointed sparkle of the skyarch mark, centred on (`cx`, `cy`).
fn sparkle(cr: &Context, cx: f64, cy: f64, r: f64) {
    // Each side is a quadratic curve pulled in towards the centre; cairo draws cubics, so each
    // control point stands two thirds of the way from an end to the quadratic's.
    let k = r * 0.12;
    let points = [(0.0, -r), (r, 0.0), (0.0, r), (-r, 0.0)];
    let pulls = [(k, -k), (k, k), (-k, k), (-k, -k)];
    cr.move_to(cx, cy - r);
    for side in 0..4 {
        let (x0, y0) = points[side];
        let (x1, y1) = points[(side + 1) % 4];
        let (qx, qy) = pulls[side];
        cr.curve_to(
            cx + x0 + 2.0 / 3.0 * (qx - x0),
            cy + y0 + 2.0 / 3.0 * (qy - y0),
            cx + x1 + 2.0 / 3.0 * (qx - x1),
            cy + y1 + 2.0 / 3.0 * (qy - y1),
            cx + x1,
            cy + y1,
        );
    }
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairo::{Format, ImageSurface};

    /// The colour of one pixel of an RGB24 surface, `0xRRGGBB`.
    fn pixel(surface: &mut ImageSurface, x: usize, y: usize) -> u32 {
        let stride = surface.stride() as usize;
        let data = surface.data().expect("the surface's pixels");
        let at = y * stride + x * 4;
        // Native-endian 32-bit xRGB: little-endian B, G, R, x.
        u32::from(data[at + 2]) << 16 | u32::from(data[at + 1]) << 8 | u32::from(data[at])
    }

    /// Draws both looks for London on a winter evening and checks the design's landmarks. With
    /// `SKYARCH_WALLPAPER_PNG` set to a folder, also writes them there as PNGs to look at.
    #[test]
    fn both_looks() {
        let london = Place::new("London", 51.51, -0.13);
        let jd = skyarch_sky::julian_day_utc(2026, 12, 20, 20.0);
        for (name, palette) in [("dark", &DARK), ("light", &LIGHT)] {
            let mut surface = ImageSurface::create(Format::Rgb24, 1920, 1080).unwrap();
            {
                let cr = Context::new(&surface).unwrap();
                draw(&cr, (1920.0, 1080.0), palette, &london, jd, LINES);
            }
            surface.flush();
            if let Some(dir) = std::env::var_os("SKYARCH_WALLPAPER_PNG") {
                let path = std::path::Path::new(&dir).join(format!("wallpaper-{name}.png"));
                let mut file = std::fs::File::create(path).unwrap();
                surface.write_to_png(&mut file).unwrap();
            }
            // The sun, above the horizon in the middle, still orange; the gap; the sea.
            let (r, g, b) = channels(pixel(&mut surface, 960, 560));
            assert!(
                r > 0.85 && (0.25..0.65).contains(&g) && b < 0.3,
                "{name}: {r} {g} {b}"
            );
            assert_eq!(pixel(&mut surface, 400, 646), palette.ground, "{name}");
            assert_eq!(pixel(&mut surface, 100, 1000), palette.sea, "{name}");
            // The Moon, 85% lit and high in the south (57.7° up at 161.1°, as PyEphem has it), its lit side toward the set Sun:
            // far from the sky's shade.
            let shade = |rgb| {
                let (r, g, b) = channels(rgb);
                0.2126 * r + 0.7152 * g + 0.0722 * b
            };
            let moon = shade(pixel(&mut surface, 672, 71));
            let sky = shade(pixel(&mut surface, 672, 176));
            assert!((moon - sky).abs() > 0.3, "{name}: {moon} {sky}");
        }
    }
}
