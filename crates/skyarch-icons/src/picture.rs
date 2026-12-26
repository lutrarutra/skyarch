//! A picture for an icon: read from a file that may be anything, and held only as it was written anew.

use std::fmt;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, Limits, RgbaImage};

use crate::svg;

/// The sides that a PNG is kept and put into a theme in.
pub const SIDES: [u32; 6] = [32, 48, 64, 128, 256, 512];
/// Of a PNG that is read, in pixels and in bytes: one from a camera isn't an icon.
const WIDEST: u32 = 4096;
const LARGEST: u64 = 16 << 20;

/// What a file of a set holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Svg,
    Png,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Svg, Kind::Png];

    pub fn ending(self) -> &'static str {
        match self {
            Kind::Svg => "svg",
            Kind::Png => "png",
        }
    }
}

/// A picture as this crate wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picture {
    Svg(String),
    /// Square, with one of [`SIDES`].
    Png(Vec<u8>),
}

/// Why a file can't be an icon, as a sentence for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn refused<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(why.into()))
}

impl Picture {
    /// The picture in the file at `path`.
    pub fn from_file(path: &Path) -> Result<Picture, Refused> {
        let unreadable = |e| Refused(format!("The file can't be read: {e}."));
        // A pipe would be waited for.
        if !path.metadata().map_err(unreadable)?.is_file() {
            return refused("That isn't a file.");
        }
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take(LARGEST + 1).read_to_end(&mut bytes))
            .map_err(unreadable)?;
        Picture::read(&bytes)
    }

    /// The picture that `bytes` are, whatever the file's name said.
    pub fn read(bytes: &[u8]) -> Result<Picture, Refused> {
        if bytes.len() as u64 > LARGEST {
            return refused("The file is too large for an icon.");
        }
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return png(bytes);
        }
        let text = std::str::from_utf8(bytes)
            .ok()
            .filter(|text| text.contains('<'));
        let Some(text) = text else {
            return refused("Only SVG and PNG pictures can be icons.");
        };
        svg::clean(text).map(Picture::Svg).map_err(|why| {
            Refused(format!(
                "This SVG can't be an icon: {why}. Save the picture as a PNG, and choose that."
            ))
        })
    }

    pub fn kind(&self) -> Kind {
        match self {
            Picture::Svg(_) => Kind::Svg,
            Picture::Png(_) => Kind::Png,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Picture::Svg(text) => text.as_bytes(),
            Picture::Png(bytes) => bytes,
        }
    }
}

/// A PNG written anew: square, clear around a picture that isn't, and no larger than an icon is shown.
fn png(bytes: &[u8]) -> Result<Picture, Refused> {
    let broken = |_| Refused("This PNG can't be read. It may be broken or too large.".into());
    let picture = decode(bytes).map_err(broken)?;
    let (width, height) = (picture.width(), picture.height());
    let larger = width.max(height);
    if larger == 0 || width.min(height) * 8 < larger {
        return refused("The picture is too narrow for an icon.");
    }
    let fits = SIDES.iter().rev().find(|side| **side <= larger);
    let side = *fits.unwrap_or(&SIDES[0]);
    let small = picture
        .resize(side, side, FilterType::CatmullRom)
        .into_rgba8();
    let mut square = RgbaImage::new(side, side);
    let (x, y) = ((side - small.width()) / 2, (side - small.height()) / 2);
    image::imageops::replace(&mut square, &small, x.into(), y.into());
    encode(&square.into()).map(Picture::Png).map_err(broken)
}

/// A PNG of a set in each of the [`SIDES`] up to its own.
pub(crate) fn sides(png: &[u8]) -> Result<Vec<(u32, Vec<u8>)>, image::ImageError> {
    let picture = decode(png)?;
    let own = picture.width();
    let sides = SIDES.into_iter().filter(|side| *side <= own);
    let scaled = sides.map(|side| {
        let small = picture.resize_exact(side, side, FilterType::CatmullRom);
        Ok((side, encode(&small)?))
    });
    scaled.collect()
}

fn decode(bytes: &[u8]) -> Result<DynamicImage, image::ImageError> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(WIDEST);
    limits.max_image_height = Some(WIDEST);
    // Four bytes for each pixel, or eight, and what the decoder needs.
    limits.max_alloc = Some(u64::from(WIDEST) * u64::from(WIDEST) * 10);
    reader.limits(limits);
    // Eight bits a channel: more isn't seen in an icon.
    Ok(reader.decode()?.into_rgba8().into())
}

fn encode(picture: &DynamicImage) -> Result<Vec<u8>, image::ImageError> {
    let mut bytes = Cursor::new(Vec::new());
    picture.write_to(&mut bytes, ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn a_png(width: u32, height: u32) -> Vec<u8> {
        let red = image::Rgba([200, 30, 30, 255]);
        encode(&RgbaImage::from_pixel(width, height, red).into()).unwrap()
    }

    fn side(picture: &Picture) -> (u32, u32) {
        let picture = decode(picture.bytes()).unwrap();
        (picture.width(), picture.height())
    }

    #[test]
    fn a_png_comes_out_square_and_no_larger_than_an_icon() {
        for (width, height, out) in [
            (1000, 500, 512),
            (300, 300, 256),
            (20, 20, 32),
            (64, 64, 64),
        ] {
            let picture = Picture::read(&a_png(width, height)).unwrap();
            assert_eq!(picture.kind(), Kind::Png);
            assert_eq!(side(&picture), (out, out), "{width}x{height}");
        }
        // Clear above and below, not stretched.
        let wide = Picture::read(&a_png(128, 64)).unwrap();
        let wide = decode(wide.bytes()).unwrap().into_rgba8();
        assert_eq!(wide.get_pixel(64, 10).0[3], 0);
        assert_eq!(wide.get_pixel(64, 64).0[3], 255);
        let all = sides(&a_png(128, 128)).unwrap();
        let all: Vec<u32> = all.into_iter().map(|(side, _)| side).collect();
        assert_eq!(all, [32, 48, 64, 128]);
    }

    #[test]
    fn what_isnt_an_icon_is_refused() {
        assert!(Picture::read(&a_png(400, 10)).is_err());
        // It says that it is large: nothing is made room for.
        let mut huge = a_png(16, 16);
        huge[16..24].copy_from_slice(&[0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff]);
        assert!(Picture::read(&huge).is_err());
        let whole = a_png(64, 64);
        assert!(Picture::read(&whole[..whole.len() / 2]).is_err());
        for bytes in [
            &b""[..],
            b"GIF89a",
            b"\x1f\x8b\x08svgz",
            b"words",
            b"<html></html>",
        ] {
            assert!(Picture::read(bytes).is_err(), "{bytes:?}");
        }
        assert!(Picture::from_file(Path::new("/dev/zero")).is_err());
        assert!(Picture::from_file(Path::new("/nowhere/at.all")).is_err());
    }
}
