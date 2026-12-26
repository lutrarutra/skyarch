//! File types by the end of a file's name, and the lists where a person's own choice of apps is kept.
//!
//! Which type a name has comes from the shared MIME database (freedesktop.org's shared-mime-info):
//! `mime/globs2` in each data directory. An ending nobody described gets a type of its own there,
//! `application/x-extension-foo`, as other desktops name such types too.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The types made here start with this, and the ending follows.
const OWN: &str = "application/x-extension-";

/// Which type the end of a name means.
#[derive(Debug, Clone, Default)]
pub struct Types {
    /// Each `*.ending`, with its weight and type.
    globs: Vec<Glob>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Glob {
    weight: u32,
    mime: String,
    ending: String,
}

impl Types {
    /// What the database says now.
    pub fn load() -> Types {
        let mut types = Types::default();
        for dir in crate::data_folders() {
            if let Ok(text) = fs::read_to_string(dir.join("mime/globs2")) {
                types.read(&text);
            }
        }
        types
    }

    /// Takes in one `globs2`: `weight:type:glob`, perhaps with flags after another colon.
    fn read(&mut self, text: &str) {
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let mut parts = line.split(':');
            let (Some(weight), Some(mime), Some(glob)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            // `cs`: only in this case, such as `*.C`. What is asked for here is in small letters.
            let exact = parts.next().is_some_and(|flags| flags.contains("cs"));
            let Some(ending) = glob.strip_prefix("*.") else {
                continue;
            };
            let plain = !ending.contains(['*', '?', '[']);
            if !plain || (exact && ending.chars().any(char::is_uppercase)) {
                continue;
            }
            let glob = Glob {
                weight: weight.parse().unwrap_or(50),
                mime: mime.to_owned(),
                ending: ending.to_lowercase(),
            };
            if !self.globs.contains(&glob) {
                self.globs.push(glob);
            }
        }
    }

    /// The types a name with this ending may have. Mostly one; more where the database can't tell by
    /// the name alone (`ts` is a film and a translation), so that a choice for the ending holds.
    pub fn of(&self, ending: &str) -> Vec<&str> {
        let said = || self.globs.iter().filter(|glob| glob.ending == ending);
        let most = said().map(|glob| glob.weight).max();
        let mut types: Vec<&str> = Vec::new();
        for glob in said().filter(|glob| Some(glob.weight) == most) {
            if !types.contains(&glob.mime.as_str()) {
                types.push(&glob.mime);
            }
        }
        types
    }

    /// The endings that mean `mime`, the shortest first: `py` before `wsgi`, `jpg` before `jpeg`.
    pub fn endings(&self, mime: &str) -> Vec<&str> {
        let mut globs: Vec<&Glob> = self.globs.iter().filter(|glob| glob.mime == mime).collect();
        globs.sort_by_key(|glob| glob.ending.len());
        let mut endings: Vec<&str> = Vec::new();
        for glob in globs {
            if !endings.contains(&glob.ending.as_str()) && self.of(&glob.ending).contains(&mime) {
                endings.push(&glob.ending);
            }
        }
        endings
    }
}

/// The ending a person means by `.py`, `py`, `*.PY` or `notes.py`: small letters, without the dot.
/// None when it can't be one.
pub fn ending(typed: &str) -> Option<String> {
    let typed = typed.trim().to_lowercase();
    let ending = match typed.strip_prefix("*.").or_else(|| typed.strip_prefix('.')) {
        Some(rest) => rest,
        None => typed.rsplit('.').next().unwrap_or_default(),
    };
    let fine = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '+' | '.');
    let whole = !ending.is_empty()
        && ending.len() <= 40
        && ending.chars().all(fine)
        && !ending.starts_with('.')
        && !ending.ends_with('.');
    whole.then(|| ending.to_owned())
}

/// Gives an ending that has no type one of its own, and says which.
pub fn make(ending: &str) -> io::Result<String> {
    let mime = make_in(&crate::data_home().join("mime"), ending)?;
    update()?;
    Ok(mime)
}

/// Takes the type away again, if it is one that [`make`] made.
pub fn forget(mime: &str) -> io::Result<()> {
    let Some(ending) = mime.strip_prefix(OWN).filter(|e| self::ending(e).is_some()) else {
        return Ok(());
    };
    match fs::remove_file(file(&crate::data_home().join("mime"), ending)) {
        Ok(()) => update(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn file(mime_folder: &Path, ending: &str) -> PathBuf {
    mime_folder.join(format!("packages/skyarch-extension-{ending}.xml"))
}

fn make_in(mime_folder: &Path, ending: &str) -> io::Result<String> {
    // It goes into XML as it is: nothing in an ending needs escaping.
    if self::ending(&format!(".{ending}")).as_deref() != Some(ending) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not an ending"));
    }
    let mime = format!("{OWN}{ending}");
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- Made by skyarch's settings (Default apps), for an ending that had no type. -->\n\
         <mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n  \
         <mime-type type=\"{mime}\">\n    <comment>.{ending} file</comment>\n    \
         <glob pattern=\"*.{ending}\"/>\n  </mime-type>\n</mime-info>\n"
    );
    write(&file(mime_folder, ending), &xml)?;
    Ok(mime)
}

/// Has the database read its descriptions again.
fn update() -> io::Result<()> {
    let done = Command::new("update-mime-database")
        .arg(crate::data_home().join("mime"))
        .output()?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr).trim().to_owned();
    Err(io::Error::other(format!("update-mime-database: {said}")))
}

/// The types the person themselves chose an app for, with that app's desktop file ID.
pub fn chosen() -> Vec<(String, String)> {
    let text = fs::read_to_string(crate::config_home().join("mimeapps.list")).unwrap_or_default();
    let mut chosen: Vec<(String, String)> = crate::default_applications(&text)
        .into_iter()
        .filter_map(|(mime, ids)| {
            let mut ids = ids.into_iter().filter(|id| id != crate::LINK_OPENER);
            Some((mime, ids.next()?))
        })
        .collect();
    chosen.sort();
    chosen
}

/// Puts skyarch's link opener before the browser in the person's `mimeapps.list`, for links alone: every
/// other program finds it there, and it finds the browser behind it. Whoever sets another browser (the
/// settings, `xdg-settings`, a browser that asks to be the default) writes that one alone, and this puts the opener
/// back. Without skyarch the opener isn't installed, and whoever reads the list takes the browser. A list
/// that names no browser stays as it is: the system's then has both. Says whether something changed.
pub fn open_links_here() -> io::Result<bool> {
    let path = crate::config_home().join("mimeapps.list");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let new = with_opener(&text);
    if new == text {
        return Ok(false);
    }
    write(&path, &new)?;
    Ok(true)
}

/// A `mimeapps.list` with the link opener first for the links it names a browser for.
fn with_opener(list: &str) -> String {
    let defaults = crate::default_applications(list);
    let pages: Vec<&str> = defaults
        .get("text/html")
        .and_then(|ids| ids.first())
        .map(String::as_str)
        .into_iter()
        .collect();
    let mut in_defaults = false;
    let mut text = String::new();
    for line in list.split_inclusive('\n') {
        let bare = line.trim();
        if bare.starts_with('[') {
            in_defaults = bare == "[Default Applications]";
        }
        let ids = bare.split_once('=').filter(|(scheme, _)| {
            in_defaults
                && matches!(
                    scheme.trim(),
                    "x-scheme-handler/http" | "x-scheme-handler/https"
                )
        });
        let Some((scheme, ids)) = ids else {
            text += line;
            continue;
        };
        let ids: Vec<&str> = ids.split(';').map(str::trim).collect();
        let browsers = ids
            .iter()
            .filter(|id| !id.is_empty() && **id != crate::LINK_OPENER);
        let browsers: Vec<&str> = browsers.copied().collect();
        // A list with the opener alone has lost its browser, as `xdg-settings` puts back only the first of
        // those that were there: the one for pages is the browser.
        let browsers = if browsers.is_empty() {
            pages.clone()
        } else {
            browsers
        };
        if browsers.is_empty()
            || ids[0] == crate::LINK_OPENER && ids.len() > 1 && !ids[1].is_empty()
        {
            text += line;
            continue;
        }
        text += &format!(
            "{}={};{};\n",
            scheme.trim(),
            crate::LINK_OPENER,
            browsers.join(";")
        );
    }
    text
}

/// Makes `id` the default terminal, before those the person's list names already.
pub fn choose_terminal(id: &str) -> io::Result<()> {
    let folder = crate::config_home();
    // The desktop's own list comes before the general one.
    let own = crate::desktops()
        .iter()
        .map(|desktop| folder.join(format!("{desktop}-xdg-terminals.list")))
        .find(|path| path.exists());
    let path = own.unwrap_or_else(|| folder.join("xdg-terminals.list"));
    let before = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    write(&path, &first(&before, id))
}

/// An `xdg-terminals.list` with `id` before all others.
fn first(list: &str, id: &str) -> String {
    let mut text = format!("{id}\n");
    for line in list.lines() {
        let named = line.trim().trim_start_matches(['+', '-']);
        if named.split(':').next() != Some(id) {
            text += line;
            text.push('\n');
        }
    }
    text
}

/// Writes a file whole or not at all; one that is a link stays one.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut new = path.clone().into_os_string();
    new.push(".new");
    fs::write(&new, text)?;
    fs::rename(&new, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types() -> Types {
        let mut types = Types::default();
        types.read(
            "# made by hand\n60:text/x-python:*.wsgi\n60:text/x-python:*.py\n50:text/x-python3:*.py\n50:text/x-python:*.pyw\n\
             50:image/jpeg:*.jpg\n50:image/jpeg:*.jpeg\n50:video/mp2t:*.ts\n50:text/linguist:*.ts\n\
             40:application/typescript:*.ts\n50:text/x-c++src:*.C:cs\n50:text/x-csrc:*.c:cs\n\
             50:text/x-readme:readme*\n50:application/x-tar:*.tar.gz\n",
        );
        types
    }

    #[test]
    fn the_opener_stands_before_the_browser_and_nowhere_else() {
        let list = "[Added Associations]\nx-scheme-handler/https=brave.desktop;\n\n\
                    [Default Applications]\ntext/html=brave.desktop\nx-scheme-handler/https=brave.desktop\n\
                    x-scheme-handler/http=brave.desktop;firefox.desktop;\n";
        let new = with_opener(list);
        assert_eq!(
            new,
            "[Added Associations]\nx-scheme-handler/https=brave.desktop;\n\n\
             [Default Applications]\ntext/html=brave.desktop\n\
             x-scheme-handler/https=ai.skyarch.Links.desktop;brave.desktop;\n\
             x-scheme-handler/http=ai.skyarch.Links.desktop;brave.desktop;firefox.desktop;\n"
        );
        // Once: who writes and is told of it writes no more.
        assert_eq!(with_opener(&new), new);
        // Where only the opener is left, the browser is the one for pages.
        let lost = "[Default Applications]\ntext/html=brave.desktop\nx-scheme-handler/http=ai.skyarch.Links.desktop\n";
        assert!(with_opener(lost).ends_with("http=ai.skyarch.Links.desktop;brave.desktop;\n"));
        // Without a browser there is nothing to stand before.
        let none = "[Default Applications]\nimage/png=loupe.desktop\n";
        assert_eq!(with_opener(none), none);
    }

    #[test]
    fn an_ending_has_the_surest_type_or_all_that_are_as_sure() {
        let types = types();
        assert_eq!(types.of("py"), ["text/x-python"]);
        assert_eq!(types.of("ts"), ["video/mp2t", "text/linguist"]);
        assert_eq!(types.of("c"), ["text/x-csrc"]);
        assert_eq!(types.of("tar.gz"), ["application/x-tar"]);
        assert!(types.of("foo").is_empty());
    }

    #[test]
    fn a_type_knows_the_endings_that_mean_it() {
        let types = types();
        assert_eq!(types.endings("text/x-python"), ["py", "pyw", "wsgi"]);
        assert_eq!(types.endings("image/jpeg"), ["jpg", "jpeg"]);
        // Every `.py` is taken for the other type.
        assert!(types.endings("text/x-python3").is_empty());
        assert!(types.endings("x-scheme-handler/https").is_empty());
    }

    #[test]
    fn an_ending_is_read_as_people_type_it() {
        for typed in [".py", "py", "*.PY", " notes.py "] {
            assert_eq!(ending(typed).as_deref(), Some("py"), "{typed}");
        }
        assert_eq!(ending(".tar.gz").as_deref(), Some("tar.gz"));
        for typed in ["", ".", "*.", "a b", ".x/y", ".<x>", "..", ".py."] {
            assert_eq!(ending(typed), None, "{typed}");
        }
    }

    #[test]
    fn a_new_type_is_described_for_the_database() {
        let folder = std::env::temp_dir().join(format!("skyarch-types-{}", std::process::id()));
        assert_eq!(
            make_in(&folder, "foo").unwrap(),
            "application/x-extension-foo"
        );
        let xml = fs::read_to_string(file(&folder, "foo")).unwrap();
        assert!(xml.contains("<glob pattern=\"*.foo\"/>"), "{xml}");
        assert!(make_in(&folder, "../foo").is_err());
        assert!(make_in(&folder, "a\"b").is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_chosen_terminal_comes_first_and_the_rest_stays() {
        let list = "# mine\nkitty.desktop\n-foot.desktop\n/execarg_default\n";
        assert_eq!(
            first(list, "foot.desktop"),
            "foot.desktop\n# mine\nkitty.desktop\n/execarg_default\n"
        );
        assert_eq!(first("", "kitty.desktop"), "kitty.desktop\n");
        let mut terminals = crate::Terminals::default();
        terminals.read(&first(list, "foot.desktop"));
        assert_eq!(terminals.chosen, ["foot.desktop", "kitty.desktop"]);
        assert!(terminals.excluded.is_empty());
    }
}
