//! What was taken: its pixels, cut out of a screen or of a window alone, the PNG they make, and the file.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use gtk::{gdk, glib};

use super::area::Area;

/// A picture as the compositor wrote it.
#[derive(Debug, Clone)]
pub struct Pixels {
    width: i32,
    height: i32,
    /// Bytes from one row to the next.
    stride: usize,
    /// Four bytes each: blue, green, red and the rest, or else red, green, blue and the rest.
    bgr: bool,
    /// The rest says how opaque it is, and the colours are multiplied by it. Without, everything is opaque.
    clear: bool,
    bytes: glib::Bytes,
}

impl Pixels {
    /// None where the `bytes` aren't as many as there have to be.
    pub fn new(
        [width, height]: [u32; 2],
        stride: u32,
        bgr: bool,
        clear: bool,
        bytes: Vec<u8>,
    ) -> Option<Pixels> {
        let whole = u64::from(stride) >= u64::from(width) * 4
            && bytes.len() as u64 >= u64::from(stride) * u64::from(height);
        (whole && width > 0 && height > 0).then(|| Pixels {
            width: width as i32,
            height: height as i32,
            stride: stride as usize,
            bgr,
            clear,
            bytes: glib::Bytes::from_owned(bytes),
        })
    }

    pub fn size(&self) -> [i32; 2] {
        [self.width, self.height]
    }

    pub fn texture(&self) -> gdk::Texture {
        use gdk::MemoryFormat as Is;
        let format = match (self.bgr, self.clear) {
            (true, false) => Is::B8g8r8x8,
            (false, false) => Is::R8g8b8x8,
            (true, true) => Is::B8g8r8a8Premultiplied,
            (false, true) => Is::R8g8b8a8Premultiplied,
        };
        let (width, height) = (self.width, self.height);
        gdk::MemoryTexture::new(width, height, format, &self.bytes, self.stride).into()
    }

    fn rows(&self) -> impl Iterator<Item = &[[u8; 4]]> {
        let width = self.width as usize;
        let rows = self.bytes.chunks(self.stride).take(self.height as usize);
        rows.map(move |row| &row.as_chunks::<4>().0[..width])
    }

    /// `area` of it, as far as it goes.
    pub fn cut(&self, area: Area) -> Option<Pixels> {
        let (left, top) = (area.x.max(0), area.y.max(0));
        let width = (area.x + area.width).min(self.width) - left;
        let height = (area.y + area.height).min(self.height) - top;
        if width < 1 || height < 1 {
            return None;
        }
        let from = left as usize;
        let mut bytes = Vec::with_capacity(width as usize * height as usize * 4);
        for row in self.rows().skip(top as usize).take(height as usize) {
            bytes.extend_from_slice(row[from..from + width as usize].as_flattened());
        }
        Some(Pixels {
            width,
            height,
            stride: width as usize * 4,
            bytes: glib::Bytes::from_owned(bytes),
            ..*self
        })
    }

    /// With its corners cut round, as the compositor draws the window's: it gives a window alone square.
    pub fn rounded(self, radius: f64) -> Pixels {
        let radius = radius.min(f64::from(self.width.min(self.height)) / 2.0);
        if radius < 1.0 {
            return self;
        }
        let mut bytes = self.bytes.to_vec();
        let (width, height) = (self.width as usize, self.height as usize);
        if !self.clear {
            for row in bytes.chunks_mut(self.stride) {
                for pixel in row.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
            }
        }
        let reach = radius.floor() as usize;
        for down in 0..reach {
            for across in 0..reach {
                // From the middle of the round corner to that of the pixel: what is within the radius is kept.
                let away = |at: usize| radius - at as f64 - 0.5;
                let kept = radius - away(across).hypot(away(down)) + 0.5;
                if kept >= 1.0 {
                    continue;
                }
                for (x, y) in [
                    (across, down),
                    (width - 1 - across, down),
                    (across, height - 1 - down),
                    (width - 1 - across, height - 1 - down),
                ] {
                    let at = y * self.stride + x * 4;
                    for part in &mut bytes[at..at + 4] {
                        *part = (f64::from(*part) * kept.max(0.0)).round() as u8;
                    }
                }
            }
        }
        Pixels {
            clear: true,
            bytes: glib::Bytes::from_owned(bytes),
            ..self
        }
    }

    /// The PNG: with how clear each pixel is only where one is.
    pub fn png(&self) -> io::Result<Vec<u8>> {
        let clear = self.clear
            && self
                .rows()
                .any(|row| row.iter().any(|pixel| pixel[3] != 255));
        let (red, blue) = if self.bgr { (2, 0) } else { (0, 2) };
        let mut packed = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for row in self.rows() {
            for pixel in row {
                let colour = [pixel[red], pixel[1], pixel[blue]];
                if !clear {
                    packed.extend_from_slice(&colour);
                    continue;
                }
                let opaque = u32::from(pixel[3]);
                let plain = |part: u8| match opaque {
                    0 => 0,
                    _ => ((u32::from(part) * 255 + opaque / 2) / opaque).min(255) as u8,
                };
                packed.extend_from_slice(&colour.map(plain));
                packed.push(pixel[3]);
            }
        }
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, self.width as u32, self.height as u32);
        encoder.set_color(match clear {
            true => png::ColorType::Rgba,
            false => png::ColorType::Rgb,
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder.write_header()?.write_image_data(&packed)?;
        Ok(file)
    }
}

/// Where the files go: Screenshots in the user's folder for pictures.
pub fn folder() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Pictures)
        .unwrap_or_else(|| glib::home_dir().join("Pictures"))
        .join("Screenshots")
}

/// The file's name without its ending, for one taken now.
pub fn name() -> String {
    // No colons: some disks take none.
    let now = glib::DateTime::now_local().and_then(|now| now.format("%Y-%m-%d %H-%M-%S"));
    match now {
        Ok(now) => format!("Screenshot {now}"),
        Err(_) => "Screenshot".to_owned(),
    }
}

/// Writes `png` into `folder` as `name`, or with a number after it where there is one already, and says where.
/// Nothing is left of one that couldn't be written to its end.
pub fn save(folder: &Path, name: &str, png: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let mut number = 1;
    let (mut file, path) = loop {
        let path = folder.join(match number {
            1 => format!("{name}.png"),
            number => format!("{name} ({number}).png"),
        });
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (file, path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && number < 1000 => number += 1,
            Err(e) => return Err(e),
        }
    };
    match file.write_all(png) {
        Ok(()) => Ok(path),
        Err(e) => {
            let _ = fs::remove_file(&path);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// So many pixels, blue first, each telling its place; with four bytes more in each row.
    fn pixels(width: u32, height: u32, clear: bool) -> Pixels {
        let stride = width * 4 + 4;
        let rest = if clear { 255 } else { 0 };
        let row = |y: u32| {
            let pixels = (0..width).flat_map(move |x| [1, y as u8, x as u8, rest]);
            pixels.chain([9; 4])
        };
        let bytes = (0..height).flat_map(row).collect();
        Pixels::new([width, height], stride, true, clear, bytes).unwrap()
    }

    fn read(png: &[u8]) -> (png::ColorType, [u32; 2], Vec<u8>) {
        let decoder = png::Decoder::new(io::Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut bytes).unwrap();
        (info.color_type, [info.width, info.height], bytes)
    }

    #[test]
    fn an_area_is_cut_out_to_the_pixel() {
        let area = Area {
            x: 2,
            y: 1,
            width: 2,
            height: 9,
        };
        let cut = pixels(5, 3, false).cut(area).unwrap();
        assert_eq!(cut.size(), [2, 2]);
        let (colour, size, bytes) = read(&cut.png().unwrap());
        assert_eq!((colour, size), (png::ColorType::Rgb, [2, 2]));
        assert_eq!(bytes, [2, 1, 1, 3, 1, 1, 2, 2, 1, 3, 2, 1]);
        assert!(pixels(5, 3, false).cut(Area { x: 5, ..area }).is_none());
        assert!(Pixels::new([2, 2], 8, true, false, vec![0; 15]).is_none());
    }

    #[test]
    fn a_windows_corners_are_clear_and_the_rest_is_whole() {
        for clear in [true, false] {
            let round = pixels(40, 30, clear).rounded(8.0);
            let (colour, _, bytes) = read(&round.png().unwrap());
            assert_eq!(colour, png::ColorType::Rgba);
            let at = |x: usize, y: usize| &bytes[(y * 40 + x) * 4..][..4];
            for corner in [(0, 0), (39, 0), (0, 29), (39, 29)] {
                assert_eq!(at(corner.0, corner.1)[3], 0);
            }
            assert_eq!(at(20, 0), [20, 0, 1, 255]);
            assert_eq!(at(0, 15), [0, 15, 1, 255]);
            assert_eq!(at(8, 8), [8, 8, 1, 255]);
            // On the edge a pixel is partly there.
            let partly = |x: usize| at(x, 2)[3] > 0 && at(x, 2)[3] < 255;
            assert!((0..8).any(partly));
        }
        // A square one has nothing clear, and says so.
        let square = pixels(4, 4, true).rounded(0.0);
        assert_eq!(read(&square.png().unwrap()).0, png::ColorType::Rgb);
    }

    #[test]
    fn a_file_never_takes_the_place_of_another() {
        let folder = std::env::temp_dir().join(format!("skyarch-shots-{}", std::process::id()));
        let deep = folder.join("Pictures/Screenshots");
        let first = save(&deep, "Screenshot", b"one").unwrap();
        let second = save(&deep, "Screenshot", b"two").unwrap();
        assert!(first.ends_with("Screenshot.png") && second.ends_with("Screenshot (2).png"));
        assert_eq!(fs::read(first).unwrap(), b"one");
        // A file is where the folder has to be.
        assert!(save(&second, "Screenshot", b"three").is_err());
        fs::remove_dir_all(folder).unwrap();
        assert!(!name().contains([':', '/']));
    }
}
