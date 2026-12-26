//! Pictures of many icons at once, for an agent to look at, and what can be told of them in numbers for one that can't.

use std::fmt::Write;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::imageops::{self, FilterType};
use image::{ImageFormat, RgbaImage};
use skyarch_icons::Kind;

use crate::render;

/// How many a [`close`] look shows at most, and an [overview].
pub const CLOSE: usize = 8;
pub const MANY: usize = 60;
/// What icons lie on: the desktop's own surfaces, light and dark.
const GROUNDS: [&str; 2] = ["#f4f4f5", "#18181b"];
const WORDS: [&str; 2] = ["#3f3f46", "#d4d4d8"];
/// Of an app's own icon, in bytes.
const LARGEST: u64 = 4 << 20;
/// The side of an icon's grid.
const GRID: u32 = 128;

/// An icon on a sheet.
#[derive(Debug, Clone, Default)]
pub struct Item {
    pub name: String,
    /// In the light theme and in the dark one.
    pub looks: [Option<Look>; 2],
}

#[derive(Debug, Clone)]
pub enum Look {
    /// As `skyarch_icons::svg` wrote it: nothing else may be put here, as it becomes a part of the sheet itself.
    Checked(String),
    Png(Vec<u8>),
}

impl Look {
    /// The picture of a set.
    pub fn of(shot: &skyarch_icons::Shot) -> Option<Look> {
        // It may have been put there by hand.
        match skyarch_icons::Picture::from_file(&shot.path).ok()? {
            skyarch_icons::Picture::Svg(text) => Some(Look::Checked(text)),
            skyarch_icons::Picture::Png(bytes) => Some(Look::Png(bytes)),
        }
    }

    /// An app's own icon, whatever is in it: an SVG is drawn on its own.
    pub fn own(path: &Path) -> Option<Look> {
        let mut bytes = Vec::new();
        // A pipe would be waited for.
        path.metadata().ok().filter(|there| there.is_file())?;
        let file = File::open(path).ok()?;
        file.take(LARGEST + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LARGEST {
            return None;
        }
        if bytes.starts_with(b"\x89PNG") {
            return Some(Look::Png(bytes));
        }
        let text = String::from_utf8(bytes).ok()?;
        render::png(&text, Some(GRID)).ok().map(Look::Png)
    }

    /// At a place of the sheet. `number` is no other's on it.
    fn put(&self, out: &mut String, number: usize, [x, y, side]: [u32; 3]) {
        let place = format!(r#"x="{x}" y="{y}" width="{side}" height="{side}""#);
        // Writing to a string doesn't fail.
        let _ = match self {
            Look::Png(bytes) => {
                write!(
                    out,
                    r#"<image {place} href="data:image/png;base64,{}"/>"#,
                    STANDARD.encode(bytes)
                )
            }
            Look::Checked(text) => {
                let Some(at) = text.find("viewBox=") else {
                    return;
                };
                // Its gradients are called g1, g2 and so on in each.
                let inside = text[at..]
                    .replace("id=\"g", &format!("id=\"i{number}g"))
                    .replace("url(#g", &format!("url(#i{number}g"))
                    .replace("href=\"#g", &format!("href=\"#i{number}g"));
                write!(out, "<svg {place} {inside}")
            }
        };
    }
}

/// Where an app's own icon is, which its entry calls `icon`: in the theme that all apps put theirs in.
pub fn own_icon(icon: &str) -> Option<PathBuf> {
    let folder = |variable: &str| std::env::var_os(variable).filter(|value| !value.is_empty());
    let home = folder("HOME").map(PathBuf::from).unwrap_or_default();
    let data = folder("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    let dirs = folder("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let dirs: Vec<PathBuf> = [data]
        .into_iter()
        .chain(std::env::split_paths(&dirs))
        .collect();
    own_icon_in(&dirs, icon)
}

fn own_icon_in(dirs: &[PathBuf], icon: &str) -> Option<PathBuf> {
    if Path::new(icon).is_absolute() {
        return Some(PathBuf::from(icon)).filter(|path| path.is_file());
    }
    // A name, and no way out of the folders.
    skyarch_icons::Key::new(icon)?;
    let sizes = [
        "scalable", "512x512", "256x256", "192x192", "128x128", "96x96", "64x64", "48x48",
    ];
    let themed = sizes.iter().flat_map(|size| {
        Kind::ALL.map(|kind| format!("icons/hicolor/{size}/apps/{icon}.{}", kind.ending()))
    });
    let loose = Kind::ALL.map(|kind| format!("pixmaps/{icon}.{}", kind.ending()));
    let places: Vec<String> = themed.chain(loose).collect();
    places
        .iter()
        .flat_map(|place| dirs.iter().map(move |dir| dir.join(place)))
        .find(|path| path.is_file())
}

/// A name under an icon, safe in an SVG.
fn label(out: &mut String, name: &str, [x, y]: [u32; 2], dark: usize, most: usize) {
    let short: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect();
    let short = short.replace('&', "&amp;").replace('<', "&lt;");
    let color = WORDS[dark];
    let _ = write!(
        out,
        r#"<text x="{x}" y="{y}" fill="{color}" font-family="sans-serif" font-size="11" text-anchor="middle">{short}</text>"#
    );
}

fn whole(width: u32, height: u32, inside: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}">{inside}</svg>"#
    )
}

/// The themes that any of `items` has a look for.
fn themes(items: &[Item]) -> Vec<usize> {
    let has = |dark: &usize| items.iter().any(|item| item.looks[*dark].is_some());
    [0, 1].into_iter().filter(has).collect()
}

/// A few icons, each at 128, 32 and 18 pixels, and those 18 four times as large, on the light desktop and the dark one.
pub fn close(items: &[Item]) -> Result<Vec<u8>, String> {
    const CELL: u32 = 140;
    const BLOCK: u32 = 326;
    /// The tops of the rows, their sides, and where the enlarged one goes.
    const ROWS: [[u32; 2]; 3] = [[8, 128], [158, 32], [198, 18]];
    const LARGE: u32 = 238;
    const TIMES: u32 = 4;
    let items = &items[..items.len().min(CLOSE)];
    let themes = themes(items);
    if themes.is_empty() {
        return Err("there is nothing to show".into());
    }
    let width = CELL * items.len() as u32;
    let height = BLOCK * themes.len() as u32;
    let left = |column: usize, side: u32| CELL * column as u32 + (CELL - side) / 2;
    let mut out = String::new();
    let mut number = 0;
    for (block, &dark) in themes.iter().enumerate() {
        let top = BLOCK * block as u32;
        let ground = GROUNDS[dark];
        let _ = write!(
            out,
            r#"<rect y="{top}" width="{width}" height="{BLOCK}" fill="{ground}"/>"#
        );
        for (column, item) in items.iter().enumerate() {
            label(
                &mut out,
                &item.name,
                [CELL * column as u32 + CELL / 2, top + 150],
                dark,
                22,
            );
            let Some(look) = &item.looks[dark] else {
                continue;
            };
            for [y, side] in ROWS {
                number += 1;
                look.put(&mut out, number, [left(column, side), top + y, side]);
            }
        }
    }
    let mut sheet = read(&render::png(&whole(width, height, &out), None)?)?;
    let [small, side] = ROWS[2];
    for block in 0..themes.len() as u32 {
        for column in 0..items.len() {
            let part = imageops::crop_imm(
                &sheet,
                left(column, side),
                BLOCK * block + small,
                side,
                side,
            );
            let large = side * TIMES;
            let large_part = imageops::resize(&part.to_image(), large, large, FilterType::Nearest);
            let (x, y) = (left(column, large), BLOCK * block + LARGE);
            imageops::replace(&mut sheet, &large_part, x.into(), y.into());
        }
    }
    written(&sheet)
}

/// Many icons in rows, each at 64 pixels and at 18, by number: the first of `items` is `first`.
pub fn overview(items: &[Item], first: usize) -> Result<Vec<u8>, String> {
    const CELL: [u32; 2] = [100, 116];
    const COLUMNS: usize = 12;
    let items = &items[..items.len().min(MANY)];
    let themes = themes(items);
    if themes.is_empty() {
        return Err("there is nothing to show".into());
    }
    let rows = items.len().div_ceil(COLUMNS) as u32;
    let width = CELL[0] * items.len().min(COLUMNS) as u32;
    let block = CELL[1] * rows;
    let mut out = String::new();
    let mut number = 0;
    for (at, &dark) in themes.iter().enumerate() {
        let top = block * at as u32;
        let ground = GROUNDS[dark];
        let _ = write!(
            out,
            r#"<rect y="{top}" width="{width}" height="{block}" fill="{ground}"/>"#
        );
        for (i, item) in items.iter().enumerate() {
            let x = CELL[0] * (i % COLUMNS) as u32;
            let y = top + CELL[1] * (i / COLUMNS) as u32;
            let name = format!("{} {}", first + i, item.name);
            label(&mut out, &name, [x + CELL[0] / 2, y + 90], dark, 15);
            let Some(look) = &item.looks[dark] else {
                continue;
            };
            for place in [[x + 6, y + 10, 64], [x + 76, y + 56, 18]] {
                number += 1;
                look.put(&mut out, number, place);
            }
        }
    }
    render::png(&whole(width, block * themes.len() as u32, &out), None)
}

/// What an icon's own shapes come to, on the grid of 128.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measure {
    pub width: u32,
    pub height: u32,
    /// The middle of them.
    pub middle: [u32; 2],
    /// How much of the icon they cover, in percent.
    pub covers: u32,
}

/// Measures the shapes of icons: each comes with them, and as its bare frame. None where nothing of them is seen.
pub fn measure(icons: &[(String, String)]) -> Result<Vec<Option<Measure>>, String> {
    const COLUMNS: usize = 8;
    /// The least that two colours differ by for the eye, over all channels.
    const SEEN: u32 = 48;
    let icons = &icons[..icons.len().min(MANY)];
    if icons.is_empty() {
        return Ok(Vec::new());
    }
    let place = |i: usize| [(i % COLUMNS) as u32 * GRID, (i / COLUMNS) as u32 * GRID];
    let (width, height) = (
        COLUMNS as u32 * GRID,
        icons.len().div_ceil(COLUMNS) as u32 * GRID,
    );
    let draw = |which: &dyn Fn(&(String, String)) -> String| {
        let mut out = String::new();
        for (i, icon) in icons.iter().enumerate() {
            let [x, y] = place(i);
            Look::Checked(which(icon)).put(&mut out, i, [x, y, GRID]);
        }
        read(&render::png(&whole(width, height, &out), None)?)
    };
    let (with, bare) = (draw(&|icon| icon.0.clone())?, draw(&|icon| icon.1.clone())?);
    let one = |i: usize| {
        let [left, top] = place(i);
        let mut seen = 0;
        let mut edges: Option<[u32; 4]> = None;
        for (x, y) in (0..GRID).flat_map(|y| (0..GRID).map(move |x| (x, y))) {
            let [a, b] = [&with, &bare].map(|sheet| sheet.get_pixel(left + x, top + y).0);
            let apart: u32 = a.iter().zip(b).map(|(a, b)| u32::from(a.abs_diff(b))).sum();
            if apart < SEEN {
                continue;
            }
            seen += 1;
            let [x0, y0, x1, y1] = edges.unwrap_or([x, y, x, y]);
            edges = Some([x0.min(x), y0.min(y), x1.max(x), y1.max(y)]);
        }
        let [x0, y0, x1, y1] = edges?;
        Some(Measure {
            width: x1 - x0 + 1,
            height: y1 - y0 + 1,
            middle: [(x0 + x1).div_ceil(2), (y0 + y1).div_ceil(2)],
            covers: seen * 100 / (GRID * GRID),
        })
    };
    Ok((0..icons.len()).map(one).collect())
}

/// Whether the bare frame of icons is a tile that they lie on.
pub fn is_tile(bare: &str) -> bool {
    let nothing = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"></svg>"#;
    let measured = measure(&[(bare.to_owned(), nothing.to_owned())]);
    let tile = measured.ok().and_then(|all| all.into_iter().next()?);
    tile.is_some_and(|tile| tile.covers >= 50)
}

fn read(png: &[u8]) -> Result<RgbaImage, String> {
    let picture = image::load_from_memory_with_format(png, ImageFormat::Png);
    picture
        .map(|picture| picture.into_rgba8())
        .map_err(|e| e.to_string())
}

fn written(sheet: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut bytes = Cursor::new(Vec::new());
    sheet
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::compose;
    use crate::style::tests::{drawing, style};

    fn item(name: &str) -> Item {
        let look = |dark| Some(Look::Checked(compose(&style(), &drawing(), dark).unwrap()));
        Item {
            name: name.into(),
            looks: [look(false), look(true)],
        }
    }

    #[test]
    fn a_close_look_shows_each_size_in_both_themes() {
        if !render::can() {
            return;
        }
        let sheet = read(&close(&[item("A & B"), item("<C>")]).unwrap()).unwrap();
        assert_eq!(sheet.dimensions(), (280, 652));
        // The black tile at the left, the white one below, and the enlarged ones.
        for (y, tile) in [(70, 0), (270, 0), (70 + 326, 255), (270 + 326, 255)] {
            assert_eq!(sheet.get_pixel(48, y).0[0], tile, "{y}");
        }
        assert!(close(&[Item::default()]).is_err());
        // No wider than models take in.
        let many: Vec<Item> = (0..20).map(|_| item("x")).collect();
        assert!(read(&close(&many).unwrap()).unwrap().width() <= 1200);
        let all: Vec<Item> = (0..MANY + 9).map(|_| item("x")).collect();
        let (width, height) = read(&overview(&all, 1).unwrap()).unwrap().dimensions();
        assert!(width <= 1200 && height <= 1200, "{width}x{height}");
    }

    fn bare_of(frame: &str) -> String {
        let mut style = style();
        style.frame = frame.into();
        let nothing = crate::Drawing {
            icon: r#"<rect width="0" height="0"/>"#.into(),
            ..Default::default()
        };
        compose(&style, &nothing, false).unwrap()
    }

    #[test]
    fn shapes_are_measured_without_their_frame() {
        if !render::can() {
            return;
        }
        let mut plain = style();
        plain.frame = plain.frame.replace("translate(0 4)", "translate(0 0)");
        let mut wide = drawing();
        wide.icon = r#"<rect x="24" y="40" width="80" height="40"/>"#.into();
        wide.detail.clear();
        let mut bare = wide.clone();
        bare.icon = "<g/><rect width=\"0\" height=\"0\"/>".into();
        let [with, bare] = [&wide, &bare].map(|d| compose(&plain, d, false).unwrap());
        let measured = measure(&[(with.clone(), bare.clone()), (bare.clone(), bare)]).unwrap();
        let wide = measured[0].unwrap();
        assert_eq!((wide.width, wide.height, wide.middle), (80, 40, [64, 60]));
        assert_eq!(wide.covers, 19);
        assert!(measured[1].is_none());
        let empty =
            bare_of("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 128 128'>{icon}</svg>");
        assert!(is_tile(&bare_of(&plain.frame)) && !is_tile(&empty));
    }

    #[test]
    fn an_apps_own_icon_is_found_where_apps_put_it() {
        let home = tempfile::tempdir().unwrap();
        let put = |place: &str| {
            let path = home.path().join(place);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "x").unwrap();
            path
        };
        let small = put("icons/hicolor/48x48/apps/one.png");
        let dirs = [home.path().join("none"), home.path().to_owned()];
        assert_eq!(own_icon_in(&dirs, "one"), Some(small.clone()));
        let large = put("icons/hicolor/scalable/apps/one.svg");
        assert_eq!(own_icon_in(&dirs, "one"), Some(large));
        assert_eq!(own_icon_in(&dirs, small.to_str().unwrap()), Some(small));
        put("secret.png");
        assert_eq!(own_icon_in(&dirs, "../../secret"), None);
    }

    #[test]
    fn an_apps_own_icon_may_be_anything() {
        assert!(Look::own(Path::new("/dev/zero")).is_none());
        assert!(Look::own(Path::new("/nowhere.svg")).is_none());
        let home = tempfile::tempdir().unwrap();
        let bad = home.path().join("bad.svg");
        std::fs::write(&bad, "<svg><script>").unwrap();
        assert!(Look::own(&bad).is_none());
    }
}
