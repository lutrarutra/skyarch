//! An attached picture made ready for an agent: at most [`SIDE`] pixels a side, the right way up, and
//! without anything else that was in its file, such as where it was taken.
//!
//! A picture may be from anywhere, so a program of its own takes it apart: this one, started again with
//! `--picture`. It is told nothing but the file's bytes, may open no file and no connection, and ends at
//! limits of memory and time. One at a time, for the memory.

use std::io::{self, Cursor, Read, Write};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage};
use rustix::process::{Resource, Rlimit, setrlimit};
use serde_json::{Value, json};
use skyarch_confine::Confinement;

/// The longest side of what an agent gets: the makers of models make larger ones smaller themselves.
pub const SIDE: u32 = 2000;
/// The longest side of the small one that the shell shows.
const THUMB: u32 = 160;
/// The most pixels taken: over what the cameras of telephones make.
const PIXELS: u64 = 64_000_000;
/// The largest PNG kept as one: a photograph is far smaller as JPEG, and words on a screen are clearer as PNG.
const MOST_PNG: usize = 1_500_000;
/// Of the program: its memory, its time on the processor, and how long it is waited for.
const MEMORY: u64 = 1 << 30;
const PROCESSOR: u64 = 15;
const WAIT: Duration = Duration::from_secs(30);
/// The most it answers with.
const ANSWER: u64 = 40_000_000;

/// The argument that starts the program.
pub const ARGUMENT: &str = "--picture";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    /// A small PNG of it.
    pub thumb: Vec<u8>,
}

fn unreadable(e: impl std::fmt::Display) -> String {
    format!("the picture can't be read: {e}")
}

/// Makes `bytes` ready, with sides of at most `side`.
pub fn ready(bytes: &[u8], side: u32) -> Result<Ready, String> {
    let format = super::picture_format(bytes).ok_or("it is no picture that skyarch knows")?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(MEMORY / 2);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > PIXELS {
        return Err(format!(
            "the picture is too large: {width} by {height}, and {} million pixels are the most",
            PIXELS / 1_000_000
        ));
    }
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    if width.max(height) > side {
        picture = picture.resize(side, side, FilterType::CatmullRom);
    }
    picture.apply_orientation(turned);
    // Eight bits a colour, which every model takes.
    let picture = match picture.color().has_alpha() {
        true => DynamicImage::ImageRgba8(picture.into_rgba8()),
        false => DynamicImage::ImageRgb8(picture.into_rgb8()),
    };
    let png = |picture: &DynamicImage| {
        let mut out = Cursor::new(Vec::new());
        let written = picture.write_to(&mut out, ImageFormat::Png);
        written.map(|()| out.into_inner()).map_err(unreadable)
    };
    let mut mime = "image/png";
    let mut bytes = png(&picture)?;
    if bytes.len() > MOST_PNG {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 88)
            .encode_image(&on_white(&picture))
            .map_err(unreadable)?;
        if out.len() < bytes.len() {
            (mime, bytes) = ("image/jpeg", out);
        }
    }
    let small = match picture.width().max(picture.height()) > THUMB {
        true => picture.thumbnail(THUMB, THUMB),
        false => picture.clone(),
    };
    Ok(Ready {
        mime,
        width: picture.width(),
        height: picture.height(),
        bytes,
        thumb: png(&small)?,
    })
}

/// As it looks on white: JPEG has no transparency.
fn on_white(picture: &DynamicImage) -> RgbImage {
    let DynamicImage::ImageRgba8(clear) = picture else {
        return picture.to_rgb8();
    };
    RgbImage::from_fn(clear.width(), clear.height(), |x, y| {
        let [r, g, b, a] = clear.get_pixel(x, y).0;
        let over = |c: u8| {
            let (c, a) = (u16::from(c), u16::from(a));
            u8::try_from((c * a + 255 * (255 - a)) / 255).unwrap_or(255)
        };
        image::Rgb([over(r), over(g), over(b)])
    })
}

/// The program: a picture on its standard input, and what became of it on its standard output, as a line of
/// JSON and then the bytes of both pictures.
pub fn program(side: Option<&str>) -> ExitCode {
    let limit = |resource, most| {
        let most = Some(most);
        setrlimit(
            resource,
            Rlimit {
                current: most,
                maximum: most,
            },
        )
    };
    let limited = limit(Resource::As, MEMORY)
        .and_then(|()| limit(Resource::Cpu, PROCESSOR))
        .and_then(|()| limit(Resource::Core, 0));
    if limited.is_err() {
        return ExitCode::FAILURE;
    }
    let side = side.and_then(|side| side.parse().ok()).unwrap_or(SIDE);
    let mut bytes = Vec::new();
    let read = io::stdin()
        .lock()
        .take(super::MOST_PICTURE + 1)
        .read_to_end(&mut bytes);
    let ready = read
        .map_err(|e| e.to_string())
        .and_then(|_| ready(&bytes, side));
    let mut out = io::stdout().lock();
    let written = match ready {
        Ok(ready) => {
            let line = json!({
                "mime": ready.mime,
                "width": ready.width,
                "height": ready.height,
                "bytes": ready.bytes.len(),
            });
            writeln!(out, "{line}")
                .and_then(|()| out.write_all(&ready.bytes))
                .and_then(|()| out.write_all(&ready.thumb))
        }
        Err(why) => writeln!(out, "{}", json!({ "error": why })),
    };
    match written.and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// What the program answered.
fn answered(answer: &[u8]) -> Option<Result<Ready, String>> {
    let end = answer.iter().position(|b| *b == b'\n')?;
    let line: Value = serde_json::from_slice(&answer[..end]).ok()?;
    if let Some(why) = line["error"].as_str() {
        return Some(Err(why.to_owned()));
    }
    let number = |name: &str| line[name].as_u64();
    let (bytes, thumb) = answer[end + 1..].split_at_checked(number("bytes")? as usize)?;
    Some(Ok(Ready {
        mime: match line["mime"].as_str()? {
            "image/jpeg" => "image/jpeg",
            _ => "image/png",
        },
        width: number("width")? as u32,
        height: number("height")? as u32,
        bytes: bytes.to_vec(),
        thumb: thumb.to_vec(),
    }))
}

/// [`ready`], by the program. Takes up to [`WAIT`]: not for a thread that others wait for.
pub fn apart(bytes: Vec<u8>, side: u32) -> Result<Ready, String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    // Also once an update put another file in its place.
    let mut command = Command::new("/proc/self/exe");
    command
        .args([ARGUMENT, &side.to_string()])
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    confine(&mut command)?;
    asked(command, bytes)
}

/// Has the program start with no way to files and connections.
fn confine(command: &mut Command) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Confinement::new()
        .and_then(|c| c.run_program(exe))
        .and_then(|c| c.on(command))
        .map_err(|e| format!("pictures can't be read safely on this computer: {e}"))
}

fn asked(mut command: Command, bytes: Vec<u8>) -> Result<Ready, String> {
    const NOT: &str = "the picture can't be read: it is damaged, or too much for skyarch";
    let mut child =
        crate::start::spawn(&mut command).map_err(|e| format!("can't read pictures: {e}"))?;
    let mut input = child.stdin.take().expect("piped");
    let output = child.stdout.take().expect("piped");
    // Each ends with the program at the latest.
    thread::spawn(move || {
        let _ = input.write_all(&bytes);
    });
    let answer = thread::spawn(move || {
        let mut answer = Vec::new();
        let read = output.take(ANSWER).read_to_end(&mut answer);
        read.map(|_| answer).unwrap_or_default()
    });
    let until = Instant::now() + WAIT;
    let ended = loop {
        match child.try_wait() {
            Ok(Some(ended)) => break ended.success(),
            Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let answer = answer.join().unwrap_or_default();
    match answered(&answer).filter(|_| ended) {
        Some(ready) => ready,
        None => Err(NOT.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture that no maker of PNG makes small.
    fn noise(width: u32, height: u32) -> DynamicImage {
        let mut state = 7u32;
        DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |_, _| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            image::Rgb([(state >> 16) as u8, (state >> 8) as u8, (state >> 24) as u8])
        }))
    }

    fn written(picture: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        picture.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// A JPEG with EXIF: `turn` as its orientation, and a place.
    fn with_exif(jpeg: &[u8], turn: u8) -> Vec<u8> {
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        exif.extend([turn, 0, 0, 0, 0, 0, 0]);
        exif.extend(b"GPS 60.1699 N 24.9384 E");
        let length = u16::try_from(exif.len() + 2).unwrap().to_be_bytes();
        let mut out = jpeg[..2].to_vec();
        out.extend([0xff, 0xe1]);
        out.extend(length);
        out.extend(exif);
        out.extend(&jpeg[2..]);
        out
    }

    #[test]
    fn every_kind_becomes_one_that_all_models_take() {
        let picture = noise(60, 40);
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
        ] {
            let ready = ready(&written(&picture, format), SIDE).unwrap();
            assert_eq!((ready.width, ready.height), (60, 40), "{format:?}");
            assert_eq!(ready.mime, "image/png");
            assert!(ready.bytes.starts_with(b"\x89PNG"));
        }
    }

    #[test]
    fn a_photograph_is_made_smaller_and_turned_and_loses_its_place() {
        let jpeg = with_exif(&written(&noise(300, 200), ImageFormat::Jpeg), 6);
        assert!(jpeg.windows(3).any(|w| w == b"GPS"));
        let small = ready(&jpeg, 150).unwrap();
        // It lay on its side.
        assert_eq!((small.width, small.height), (100, 150));
        assert!(!small.bytes.windows(3).any(|w| w == b"GPS"));
        assert!(!small.bytes.windows(4).any(|w| w == b"eXIf" || w == b"Exif"));
        let thumb = image::load_from_memory(&small.thumb).unwrap();
        assert!(thumb.width().max(thumb.height()) <= THUMB);
        // One of much detail is a JPEG.
        let large = ready(&written(&noise(900, 900), ImageFormat::Png), SIDE).unwrap();
        assert_eq!(large.mime, "image/jpeg");
    }

    #[test]
    fn what_is_clear_is_white_where_there_is_no_clearness() {
        let clear = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
        let white = on_white(&DynamicImage::ImageRgba8(clear));
        assert_eq!(white.get_pixel(0, 0).0, [255; 3]);
    }

    #[test]
    fn a_hostile_picture_is_an_error() {
        let png = written(&noise(20, 20), ImageFormat::Png);
        assert!(ready(&png[..png.len() / 2], SIDE).is_err());
        assert!(ready(b"\x89PNG\r\n\x1a\nnothing", SIDE).is_err());
        assert!(ready(b"GIF89a", SIDE).is_err());
        assert!(ready(b"", SIDE).is_err());
        // One that says it is 60,000 pixels a side, in a few bytes.
        let mut huge = png.clone();
        huge[16..20].copy_from_slice(&60_000u32.to_be_bytes());
        huge[20..24].copy_from_slice(&60_000u32.to_be_bytes());
        assert!(ready(&huge, SIDE).is_err());
    }

    #[test]
    fn a_program_that_fails_or_says_nothing_is_an_error() {
        let answer = b"{\"mime\":\"image/png\",\"width\":3,\"height\":2,\"bytes\":2}\nabcd";
        let ready = answered(answer).unwrap().unwrap();
        assert_eq!((ready.width, ready.height), (3, 2));
        assert_eq!(
            (&ready.bytes[..], &ready.thumb[..]),
            (&b"ab"[..], &b"cd"[..])
        );
        assert_eq!(answered(b"{\"error\":\"x\"}\n"), Some(Err("x".into())));
        for bad in [&b""[..], b"{}\n", b"no line", b"{\"bytes\":9}\nabc"] {
            assert_eq!(answered(bad), None);
        }
        let run = |script: &str| {
            let mut command = Command::new("sh");
            command
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            asked(command, vec![0; 100_000])
        };
        assert!(run("exit 1").is_err());
        assert!(run("echo '{\"error\":\"no\"}'").unwrap_err() == "no");
        assert!(run("kill -9 $$").is_err());
    }
}
