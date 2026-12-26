//! Icons that other programs send as pixels or as PNG: checked, and made small before they are kept.

use std::fmt;
use std::io::Cursor;

/// The longest side of a picture that is looked at at all.
const LARGEST: u32 = 1024;
/// The longest side of what is kept: the bar shows 18 px, at most three times that.
const KEPT: u32 = 128;
/// The side that is enough for the bar: of several sizes, the smallest one from here on.
const ENOUGH: i32 = 54;
/// How many sizes of one icon are looked at.
const SIZES: usize = 16;
/// The largest PNG file, and what it may take to read it.
pub const PNG: usize = 1024 * 1024;
const PNG_READ: usize = 8 * 1024 * 1024;

/// A size of an icon, as a program sends it: width, height, and four bytes for each pixel (A, R, G, B).
pub type Pixmap = (i32, i32, Vec<u8>);

/// A small picture: four bytes for each pixel (R, G, B, A), not multiplied by its A.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Picture({}×{})", self.width, self.height)
    }
}

impl Picture {
    /// The size that suits the bar best, of those that are what they say.
    pub fn of_pixmaps(pixmaps: &[Pixmap]) -> Option<Picture> {
        let sound = |(width, height, data): &&Pixmap| {
            let side = 1..=LARGEST as i32;
            side.contains(width)
                && side.contains(height)
                && data.len() == *width as usize * *height as usize * 4
        };
        let sound = pixmaps.iter().take(SIZES).filter(sound);
        let (width, height, data) = sound.min_by_key(|(width, height, _)| {
            let side = *width.max(height);
            // Large enough before too small, then the nearest.
            (side < ENOUGH, (side - ENOUGH).abs())
        })?;
        let mut rgba = data.clone();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.rotate_left(1);
        }
        let picture = Picture {
            width: *width as u32,
            height: *height as u32,
            rgba,
        };
        Some(picture.kept())
    }

    /// Of a PNG file; none if it isn't one, or is too large.
    pub fn of_png(file: &[u8]) -> Option<Picture> {
        if file.len() > PNG {
            return None;
        }
        let limits = png::Limits { bytes: PNG_READ };
        let mut decoder = png::Decoder::new_with_limits(Cursor::new(file), limits);
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        // The size is known before any of the pixels is.
        let (width, height) = {
            let about = decoder.read_header_info().ok()?;
            (about.width, about.height)
        };
        if !(1..=LARGEST).contains(&width) || !(1..=LARGEST).contains(&height) {
            return None;
        }
        let mut reader = decoder.read_info().ok()?;
        let mut data = vec![0; reader.output_buffer_size()?];
        let frame = reader.next_frame(&mut data).ok()?;
        let data = data.get(..frame.buffer_size())?;
        let rgba: Vec<u8> = match frame.color_type {
            png::ColorType::Rgba => data.to_vec(),
            png::ColorType::Rgb => {
                let pixels = data.as_chunks::<3>().0.iter();
                pixels.flat_map(|&[r, g, b]| [r, g, b, 255]).collect()
            }
            png::ColorType::GrayscaleAlpha => {
                let pixels = data.as_chunks::<2>().0.iter();
                pixels
                    .flat_map(|&[grey, a]| [grey, grey, grey, a])
                    .collect()
            }
            png::ColorType::Grayscale => {
                let pixels = data.iter();
                pixels.flat_map(|&grey| [grey, grey, grey, 255]).collect()
            }
            png::ColorType::Indexed => return None,
        };
        let whole = rgba.len() == width as usize * height as usize * 4;
        whole.then(|| {
            Picture {
                width,
                height,
                rgba,
            }
            .kept()
        })
    }

    fn kept(self) -> Picture {
        match self.width.max(self.height) > KEPT {
            true => self.fitted(KEPT),
            false => self,
        }
    }

    /// The same with its longest side `side` pixels, each the mean of what it stands for.
    pub fn fitted(&self, side: u32) -> Picture {
        let longest = self.width.max(self.height);
        if longest == side || side == 0 {
            return self.clone();
        }
        let scaled = |of: u32| (of * side).div_ceil(longest).max(1);
        let (width, height) = (scaled(self.width), scaled(self.height));
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        // In 256ths of a pixel of this one, so that an edge between two is shared.
        let span = |at: u32, of: u32, from: u32| {
            let to = |at: u32| u64::from(at) * u64::from(from) * 256 / u64::from(of);
            (to(at), to(at + 1).max(to(at) + 1))
        };
        for y in 0..height {
            let (top, bottom) = span(y, height, self.height);
            for x in 0..width {
                let (left, right) = span(x, width, self.width);
                rgba.extend(self.mean((left, right), (top, bottom)));
            }
        }
        Picture {
            width,
            height,
            rgba,
        }
    }

    fn mean(&self, (left, right): (u64, u64), (top, bottom): (u64, u64)) -> [u8; 4] {
        let shares = |from: u64, to: u64| {
            (from / 256..=(to - 1) / 256).map(move |at| {
                let within = (to.min((at + 1) * 256)) - from.max(at * 256);
                (at as usize, within)
            })
        };
        let (mut colour, mut alpha, mut all) = ([0u64; 3], 0u64, 0u64);
        for (y, tall) in shares(top, bottom) {
            for (x, wide) in shares(left, right) {
                let at = (y * self.width as usize + x) * 4;
                let pixel = &self.rgba[at..at + 4];
                let share = tall * wide;
                // What isn't there has no colour.
                let weight = share * u64::from(pixel[3]);
                for (sum, part) in colour.iter_mut().zip(pixel) {
                    *sum += weight * u64::from(*part);
                }
                alpha += weight;
                all += share;
            }
        }
        let round = |sum: u64, by: u64| u8::try_from((sum + by / 2) / by.max(1)).unwrap_or(255);
        let [r, g, b] = colour.map(|sum| if alpha == 0 { 0 } else { round(sum, alpha) });
        [r, g, b, round(alpha, all)]
    }

    /// The same for a dark or a light bar: one drawn in white alone, for the other kind of bar, is turned
    /// dark there, and the other way round. One with colours stays as it is.
    pub fn on_bar(&self, dark: bool) -> Picture {
        let (mut seen, mut coloured, mut light, mut faint) = (0u32, 0u32, 0u32, 0u32);
        for [r, g, b, a] in self.rgba.as_chunks::<4>().0 {
            if *a < 32 {
                continue;
            }
            seen += 1;
            let (most, least) = (*r.max(g).max(b), *r.min(g).min(b));
            coloured += u32::from(most - least > 32);
            light += u32::from(least > 160);
            faint += u32::from(most < 96);
        }
        // All but a few: an edge has every shade.
        let nearly = |some: u32| some * 100 >= seen * 85;
        let lost = match dark {
            true => nearly(faint),
            false => nearly(light),
        };
        if seen == 0 || coloured * 50 > seen || !lost {
            return self.clone();
        }
        let mut turned = self.clone();
        for [r, g, b, _] in turned.rgba.as_chunks_mut::<4>().0 {
            for part in [r, g, b] {
                *part = 255 - *part;
            }
        }
        turned
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A square of one colour, as a program sends it.
    pub fn square(side: i32, argb: [u8; 4]) -> Pixmap {
        (side, side, argb.repeat((side * side) as usize))
    }

    pub fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rgba).unwrap();
        writer.finish().unwrap();
        file
    }

    #[test]
    fn the_size_that_suits_the_bar_is_taken() {
        let sizes = [16, 22, 64, 256].map(|side| square(side, [255, 1, 2, 3]));
        let picture = Picture::of_pixmaps(&sizes).unwrap();
        assert_eq!((picture.width, picture.height), (64, 64));
        assert_eq!(picture.rgba[..4], [1, 2, 3, 255]);
        assert_eq!(Picture::of_pixmaps(&sizes[..2]).unwrap().width, 22);
        // Larger than is ever shown isn't kept.
        assert_eq!(Picture::of_pixmaps(&sizes[3..]).unwrap().width, KEPT);
    }

    #[test]
    fn a_pixmap_that_lies_is_left_out() {
        let good = square(22, [255, 9, 9, 9]);
        let bad = [
            (64, 64, vec![0; 4]),
            (-64, -64, vec![0; 64 * 64 * 4]),
            (0, 0, vec![]),
            (i32::MAX, i32::MAX, vec![0; 4]),
            (65536, 65536, vec![]),
            (1025, 1, vec![0; 4100]),
        ];
        for one in bad {
            assert_eq!(Picture::of_pixmaps(std::slice::from_ref(&one)), None);
            let picture = Picture::of_pixmaps(&[one, good.clone()]).unwrap();
            assert_eq!(picture.width, 22);
        }
        // One that would do after too many that don't isn't looked for.
        let mut many = vec![(1, 1, vec![]); SIZES];
        many.push(good);
        assert_eq!(Picture::of_pixmaps(&many), None);
    }

    #[test]
    fn a_picture_is_made_smaller_by_its_means() {
        // Red and nothing, side by side.
        let halves = Picture {
            width: 4,
            height: 2,
            rgba: [
                [200, 0, 0, 255],
                [200, 0, 0, 255],
                [0, 0, 0, 0],
                [0, 0, 0, 0],
            ]
            .repeat(2)
            .concat(),
        };
        let small = halves.fitted(2);
        assert_eq!((small.width, small.height), (2, 1));
        assert_eq!(small.rgba, [200, 0, 0, 255, 0, 0, 0, 0]);
        // An edge in a pixel's middle keeps the colour, and half of it.
        let one = halves.fitted(1);
        assert_eq!(one.rgba, [200, 0, 0, 128]);
        let large = one.fitted(36);
        assert_eq!((large.width, large.height), (36, 36));
        assert!(
            large
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [200, 0, 0, 128])
        );
        assert_eq!(square_of(100).fitted(36).rgba.len(), 36 * 36 * 4);
    }

    fn square_of(side: i32) -> Picture {
        Picture::of_pixmaps(&[square(side, [255, 1, 2, 3])]).unwrap()
    }

    #[test]
    fn an_icon_in_white_alone_is_seen_on_a_light_bar() {
        let of = |argb| Picture::of_pixmaps(&[square(22, argb)]).unwrap();
        let first = |picture: Picture| <[u8; 4]>::try_from(&picture.rgba[..4]).unwrap();
        let (white, black, red) = (of([255; 4]), of([255, 0, 0, 0]), of([255, 220, 30, 30]));
        assert_eq!(first(white.on_bar(false)), [0, 0, 0, 255]);
        assert_eq!(first(white.on_bar(true)), [255; 4]);
        assert_eq!(first(black.on_bar(true)), [255; 4]);
        assert_eq!(first(black.on_bar(false)), [0, 0, 0, 255]);
        assert_eq!(red.on_bar(true), red);
        assert_eq!(red.on_bar(false), red);
        let clear = of([0, 255, 255, 255]);
        assert_eq!(clear.on_bar(false), clear);
    }

    #[test]
    fn a_png_is_read_only_if_it_is_small() {
        let picture = Picture::of_png(&png(2, 1, &[1, 2, 3, 255, 4, 5, 6, 0])).unwrap();
        assert_eq!((picture.width, picture.height), (2, 1));
        assert_eq!(picture.rgba, [1, 2, 3, 255, 4, 5, 6, 0]);
        // A few bytes that say they are 60000 by 60000.
        let mut bomb = png(1, 1, &[0; 4]);
        bomb[16..20].copy_from_slice(&60_000u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&60_000u32.to_be_bytes());
        assert_eq!(Picture::of_png(&bomb), None);
        let large = png(1025, 1, &[0; 4100]);
        assert_eq!(Picture::of_png(&large), None);
        assert_eq!(Picture::of_png(b"<svg/>"), None);
        assert_eq!(Picture::of_png(&png(8, 8, &[7; 256])[..60]), None);
        assert_eq!(Picture::of_png(&vec![0; PNG + 1]), None);
    }
}
