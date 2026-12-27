//! The picture of a notification: its pixels in the message itself, or a file that it names.

use std::fs;
use std::io::Read;
use std::path::Path;

use serde::de::{Deserialize, Deserializer, Error, Visitor};
use skyarch_tray::Picture;
use zbus::zvariant::{Signature, Type};

/// The longest side that is looked at, and that of what is kept.
const LARGEST: i32 = 1024;
const KEPT: u32 = 128;
/// The most bytes: a picture of that size with four each.
const BYTES: usize = 1024 * 1024 * 4;
/// The largest file.
const FILE: u64 = 1024 * 1024;

/// Width, height, bytes a row, whether it is see-through, bits, channels, and the pixels.
pub type Sent = (i32, i32, i32, bool, i32, i32, Bytes);

/// Bytes as they come, and none where there are too many: read as a list of numbers they would take a hundred times the
/// room.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl Type for Bytes {
    const SIGNATURE: &'static Signature = <[u8]>::SIGNATURE;
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Bytes, D::Error> {
        struct Taken;
        impl Visitor<'_> for Taken {
            type Value = Bytes;

            fn expecting(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                to.write_str("bytes")
            }

            fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Bytes, E> {
                Ok(match bytes.len() <= BYTES {
                    true => Bytes(bytes.to_vec()),
                    false => Bytes::default(),
                })
            }
        }
        from.deserialize_bytes(Taken)
    }
}

/// Of the pixels in a message, if they are what it says.
pub fn of_pixels(
    (width, height, row, clear, bits, channels, Bytes(bytes)): &Sent,
) -> Option<Picture> {
    let side = 1..=LARGEST;
    let each = if *clear { 4 } else { 3 };
    if !side.contains(width) || !side.contains(height) || *bits != 8 || *channels != each {
        return None;
    }
    let (wide, high) = (*width as usize, *height as usize);
    let line = wide * each as usize;
    let row = usize::try_from(*row).ok().filter(|row| *row >= line)?;
    // The last row may end with its last pixel.
    if bytes.len() < row.checked_mul(high - 1)?.checked_add(line)? {
        return None;
    }
    let mut rgba = Vec::with_capacity(wide * high * 4);
    for y in 0..high {
        let line = &bytes[y * row..y * row + line];
        match clear {
            true => rgba.extend_from_slice(line),
            false => (line.as_chunks::<3>().0.iter())
                .for_each(|&[r, g, b]| rgba.extend_from_slice(&[r, g, b, 255])),
        }
    }
    let picture = Picture {
        width: *width as u32,
        height: *height as u32,
        rgba,
    };
    Some(match picture.width.max(picture.height) > KEPT {
        true => picture.fitted(KEPT),
        false => picture,
    })
}

/// Of a file by its path or `file://` address: PNG only, which is read in safe code. None of anything else.
pub fn of_file(named: &str) -> Option<Picture> {
    let path = match named.strip_prefix("file://") {
        Some(rest) => unquoted(rest)?,
        None => named.to_owned(),
    };
    let path = Path::new(&path);
    // A pipe or a device would never end.
    if !path.is_absolute() || !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = Vec::new();
    let from = fs::File::open(path).ok()?;
    from.take(FILE + 1).read_to_end(&mut file).ok()?;
    Picture::of_png(&file)
}

/// `%20` and the like, read.
fn unquoted(address: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(address.len());
    let mut rest = address.as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        if *first != b'%' {
            bytes.push(*first);
            continue;
        }
        let code = std::str::from_utf8(after.get(..2)?).ok()?;
        bytes.push(u8::from_str_radix(code, 16).ok()?);
        rest = &after[2..];
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_is_not_what_it_says_is_left_out() {
        let sent = |width, row, clear, channels, bytes| {
            of_pixels(&(width, 2, row, clear, 8, channels, Bytes(vec![9; bytes])))
        };
        let small = sent(2, 8, true, 4, 16).unwrap();
        assert_eq!((small.width, small.height, small.rgba.len()), (2, 2, 16));
        // Three bytes each, with an empty one at the end of the first row only.
        assert_eq!(sent(2, 7, false, 3, 13).unwrap().rgba[..4], [9, 9, 9, 255]);
        assert!(sent(2, 7, false, 3, 12).is_none());
        assert!(sent(2, 7, true, 4, 16).is_none(), "rows too short");
        assert!(sent(2, -8, true, 4, 16).is_none());
        assert!(sent(2, i32::MAX, true, 4, 16).is_none());
        assert!(sent(5000, 20000, true, 4, 16).is_none());
        assert!(sent(0, 8, true, 4, 16).is_none());
        assert!(sent(2, 8, false, 4, 16).is_none(), "three or four");
        let large = sent(1000, 4000, true, 4, 8000).unwrap();
        assert_eq!((large.width, large.height), (128, 1));
    }

    #[test]
    fn a_file_is_read_by_its_address_and_only_a_file() {
        let folder = std::env::temp_dir().join(format!("skyarch notify {}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.png");
        let mut png = png::Encoder::new(fs::File::create(&file).unwrap(), 1, 1);
        png.set_color(png::ColorType::Rgba);
        let mut writer = png.write_header().unwrap();
        writer.write_image_data(&[1, 2, 3, 255]).unwrap();
        writer.finish().unwrap();
        let path = file.to_str().unwrap();
        assert_eq!(of_file(path).unwrap().rgba, [1, 2, 3, 255]);
        let address = format!("file://{}", path.replace(' ', "%20"));
        assert!(of_file(&address).is_some());
        for not in ["/dev/zero", "/", "a.png", "file://%", "file:///none%zz", ""] {
            assert!(of_file(not).is_none(), "{not}");
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
