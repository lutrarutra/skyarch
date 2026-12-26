//! Files in which skyarch keeps what the person chose, in `$XDG_CONFIG_HOME/skyarch`. People edit
//! them too, and another version of skyarch may have written them: what isn't understood is left as
//! it is, and a file that is no JSON is moved aside before a new one is written.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

/// Where the file of this name is; none without a home directory.
pub fn file(name: &str) -> Option<PathBuf> {
    Some(config()?.join("skyarch").join(name))
}

/// The folder a variable names, if it does so in full.
fn folder(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// The person's folder for settings.
pub(crate) fn config() -> Option<PathBuf> {
    folder("XDG_CONFIG_HOME").or_else(|| Some(folder("HOME")?.join(".config")))
}

/// The folders programs' data is in, the person's own first.
pub(crate) fn data() -> Vec<PathBuf> {
    let own = folder("XDG_DATA_HOME").or_else(|| Some(folder("HOME")?.join(".local/share")));
    let dirs = std::env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
    let dirs = dirs.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let dirs = std::env::split_paths(&dirs).filter(|dir| dir.is_absolute());
    own.into_iter().chain(dirs).collect()
}

/// What a file has.
#[derive(Debug)]
pub enum Has {
    Fields(Map<String, Value>),
    /// It's no JSON, or none of ours, and why.
    Nonsense(String),
}

/// The fields of the file at `path`; none when there is no file.
pub fn read(path: &Path) -> io::Result<Has> {
    let bytes = match fs::read(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Has::Fields(Map::new())),
        bytes => bytes?,
    };
    // Emptied by hand, or by a computer that went off.
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Has::Fields(Map::new()));
    }
    Ok(match serde_json::from_slice(&bytes) {
        Ok(Value::Object(fields)) => Has::Fields(fields),
        Ok(_) => Has::Nonsense("it isn't a JSON object".into()),
        Err(e) => Has::Nonsense(e.to_string()),
    })
}

/// `value` as a `T`; without those of its fields that aren't understood, if there are any.
pub fn understood<T: DeserializeOwned + Default>(value: &Value) -> T {
    if let Ok(all) = T::deserialize(value) {
        return all;
    }
    let fields = value.as_object().into_iter().flatten();
    let good: Map<String, Value> = fields
        .filter(|(name, value)| T::deserialize(json!({ name.as_str(): value })).is_ok())
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    T::deserialize(Value::Object(good)).unwrap_or_default()
}

/// Makes `change` in the file at `path`, and nothing else: what isn't understood stays as it is.
/// `of` makes what is understood from the fields. Where the file went, if it couldn't be read.
pub fn change<T: Serialize>(
    path: &Path,
    of: impl FnOnce(&Map<String, Value>) -> T,
    change: impl FnOnce(&mut T),
) -> io::Result<Option<PathBuf>> {
    let path = &target(path)?;
    let (mut fields, aside) = match read(path)? {
        Has::Fields(fields) => (fields, None),
        Has::Nonsense(_) => {
            let aside = free(path);
            fs::rename(path, &aside)?;
            (Map::new(), Some(aside))
        }
    };
    let mut kept = of(&fields);
    let before = serde_json::to_value(&kept)?;
    change(&mut kept);
    let after = serde_json::to_value(&kept)?;
    if let (Value::Object(before), Value::Object(after)) = (&before, &after) {
        merge(&mut fields, before, after);
    }
    write(path, &serde_json::to_vec_pretty(&fields)?)?;
    Ok(aside)
}

/// Brings into `fields` what differs from `before` to `after`. What goes takes only what `before`
/// has of it along.
fn merge(fields: &mut Map<String, Value>, before: &Map<String, Value>, after: &Map<String, Value>) {
    fields.retain(|name, field| match (field, before.get(name)) {
        _ if after.contains_key(name) => true,
        (Value::Object(field), Some(Value::Object(before))) => {
            merge(field, before, &Map::new());
            !field.is_empty()
        }
        (_, before) => before.is_none(),
    });
    for (name, new) in after {
        let old = before.get(name);
        if old == Some(new) {
            continue;
        }
        match (fields.get_mut(name), new) {
            (Some(Value::Object(fields)), Value::Object(new)) => {
                let nothing = Map::new();
                merge(
                    fields,
                    old.and_then(Value::as_object).unwrap_or(&nothing),
                    new,
                );
            }
            _ => {
                fields.insert(name.clone(), new.clone());
            }
        }
    }
}

/// The file itself where `path` is a link to it, as for those who keep their settings elsewhere.
pub fn target(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_owned();
    // As many links as Linux follows.
    for _ in 0..40 {
        match fs::read_link(&path) {
            Ok(to) => path = path.parent().unwrap_or(Path::new("/")).join(to),
            // No link, or nothing there.
            Err(_) => return Ok(path),
        }
    }
    Err(io::Error::other("the link to the settings leads nowhere"))
}

/// A name beside `path` that isn't taken.
pub fn free(path: &Path) -> PathBuf {
    let mut names = (1..).map(|n| match n {
        1 => path.with_extension("json.unreadable"),
        n => path.with_extension(format!("json.unreadable-{n}")),
    });
    // There is always another number.
    names
        .find(|name| fs::symlink_metadata(name).is_err())
        .unwrap_or_else(|| path.with_extension("json.unreadable"))
}

/// Writes the file whole, through another renamed into its place, so a reader never sees half.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("json.partial");
    let mut file = fs::File::create(&partial)?;
    if let Ok(before) = fs::metadata(path) {
        file.set_permissions(before.permissions())?;
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&partial, path)
}
