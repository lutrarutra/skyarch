//! Local models: the folders under the models folder, read the way `llama-server --models-dir`
//! reads them, so the list here is the list the server serves.
//!
//! A folder is a model whose id is the folder's name. Its GGUF files are the weights (one file,
//! or the parts of a split one, `-00001-of-00003`), and an `mmproj*.gguf` among them is the
//! projector that lets it see images.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{Error, Paths, Result, valid_id};

/// A model in the models folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Local {
    /// The folder's name: the id the server knows it by.
    pub id: String,
    pub folder: PathBuf,
    /// The weights, in order (the parts of a split file).
    pub weights: Vec<PathBuf>,
    /// The projector, if it sees images.
    pub mmproj: Option<PathBuf>,
    /// Bytes of every GGUF file in it.
    pub size: u64,
}

/// The models in `models`, by name. A folder without weights isn't one. No folder: none.
pub fn list(models: &Path) -> Result<Vec<Local>> {
    let entries = match fs::read_dir(models) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if id.starts_with('.') || !entry.file_type()?.is_dir() {
            continue;
        }
        if let Some(model) = read(&entry.path(), id)? {
            found.push(model);
        }
    }
    found.sort_by_key(|m| m.id.to_lowercase());
    Ok(found)
}

/// The model in one folder, if it holds weights.
fn read(folder: &Path, id: String) -> Result<Option<Local>> {
    let mut weights = Vec::new();
    let mut mmproj = None;
    let mut size = 0;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.to_lowercase().ends_with(".gguf") || !entry.file_type()?.is_file() {
            continue;
        }
        size += entry.metadata()?.len();
        if is_mmproj(name) {
            mmproj.get_or_insert(path);
        } else {
            weights.push(path);
        }
    }
    if weights.is_empty() {
        return Ok(None);
    }
    weights.sort();
    Ok(Some(Local {
        id,
        folder: folder.to_path_buf(),
        weights,
        mmproj,
        size,
    }))
}

/// Whether a GGUF file is a vision projector rather than weights.
pub fn is_mmproj(file_name: &str) -> bool {
    file_name.to_lowercase().contains("mmproj")
}

/// `name` without a split file's part suffix: `M-Q4_K_M-00001-of-00003` → `M-Q4_K_M`, with the
/// part number and the count. None: not a split file.
pub fn split_part(stem: &str) -> Option<(&str, u32, u32)> {
    let (rest, count) = stem.rsplit_once("-of-")?;
    let (base, part) = rest.rsplit_once('-')?;
    let digits = |s: &str| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(part) || !digits(count) {
        return None;
    }
    Some((base, part.parse().ok()?, count.parse().ok()?))
}

/// Brings GGUF files into the models folder as the model `id`: `source` is a GGUF file (the
/// first part of a split file brings every part) or a folder of them; `mmproj` adds a projector
/// kept elsewhere. Files are hard-linked when they are on the same file system, else copied; the
/// originals stay where they are.
pub fn import(
    paths: &Paths,
    source: &Path,
    id: Option<&str>,
    mmproj: Option<&Path>,
) -> Result<Local> {
    let mut files = if source.is_dir() {
        let mut files = Vec::new();
        for entry in fs::read_dir(source)? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
                && path.is_file()
            {
                files.push(path);
            }
        }
        files
    } else {
        parts_of(source)?
    };
    if let Some(mmproj) = mmproj {
        if !mmproj.is_file() {
            return Err(Error::Invalid(format!(
                "{}: no such file",
                mmproj.display()
            )));
        }
        files.push(mmproj.to_path_buf());
    }
    if !files.iter().any(|f| {
        !f.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_mmproj)
    }) {
        return Err(Error::Invalid(format!(
            "{}: no GGUF weights there",
            source.display()
        )));
    }

    let id = match id {
        Some(id) => id.to_string(),
        None => default_id(source)?,
    };
    if !valid_id(&id) {
        return Err(Error::Invalid(format!(
            "{id:?}: a model's name is letters, digits, '-', '_' and '.'"
        )));
    }
    let folder = paths.models.join(&id);
    if folder.exists() {
        return Err(Error::Invalid(format!(
            "there is already a model named {id}"
        )));
    }

    // Build it in the downloads folder, then rename it in: the server never sees half a model.
    let building = paths.downloads.join(format!("{id}.importing"));
    if building.exists() {
        fs::remove_dir_all(&building)?;
    }
    fs::create_dir_all(&building)?;
    fs::create_dir_all(&paths.models)?;
    let result = (|| -> Result<()> {
        for file in &files {
            let name = file
                .file_name()
                .ok_or_else(|| Error::Invalid(format!("{}: not a file", file.display())))?;
            let target = building.join(name);
            if fs::hard_link(file, &target).is_err() {
                fs::copy(file, &target)?;
            }
        }
        fs::rename(&building, &folder)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&building);
    }
    result?;
    read(&folder, id)?.ok_or_else(|| Error::Invalid("the import holds no weights".into()))
}

/// A GGUF file, or every part of the split file whose first part it is.
fn parts_of(file: &Path) -> Result<Vec<PathBuf>> {
    if !file.is_file() {
        return Err(Error::Invalid(format!("{}: no such file", file.display())));
    }
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let Some((base, _, count)) = split_part(stem) else {
        return Ok(vec![file.to_path_buf()]);
    };
    let folder = file.parent().unwrap_or(Path::new("."));
    (1..=count)
        .map(|part| {
            let path = folder.join(format!("{base}-{part:05}-of-{count:05}.gguf"));
            if path.is_file() {
                Ok(path)
            } else {
                Err(Error::Invalid(format!(
                    "{}: a part is missing",
                    path.display()
                )))
            }
        })
        .collect()
}

/// A folder's name, or a file's stem without its split suffix.
fn default_id(source: &Path) -> Result<String> {
    let name = if source.is_dir() {
        source.file_name().and_then(|n| n.to_str())
    } else {
        source.file_stem().and_then(|n| n.to_str())
    };
    let name =
        name.ok_or_else(|| Error::Invalid(format!("{}: no name to use", source.display())))?;
    Ok(split_part(name)
        .map_or(name, |(base, _, _)| base)
        .to_string())
}

/// Deletes a local model's folder.
pub fn remove(models: &Path, id: &str) -> Result<()> {
    if !valid_id(id) {
        return Err(Error::Invalid(format!("{id:?} isn't a model's name")));
    }
    let folder = models.join(id);
    if !folder.is_dir() {
        return Err(Error::Invalid(format!(
            "there is no local model named {id}"
        )));
    }
    fs::remove_dir_all(folder)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_parts_are_recognised() {
        assert_eq!(
            split_part("Qwen4-35B-A3B-Q4_K_M-00001-of-00003"),
            Some(("Qwen4-35B-A3B-Q4_K_M", 1, 3))
        );
        assert_eq!(split_part("Qwen3VL-8B-Instruct-Q8_0"), None);
        assert_eq!(split_part("x-1-of-3"), None);
    }

    #[test]
    fn folders_with_weights_are_models() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path();
        fs::create_dir_all(models.join("Vision")).unwrap();
        fs::write(models.join("Vision/v-Q8_0.gguf"), b"GGUF1").unwrap();
        fs::write(models.join("Vision/mmproj-v-F16.gguf"), b"GGUF22").unwrap();
        fs::create_dir_all(models.join("empty")).unwrap();
        fs::write(models.join("empty/mmproj-only.gguf"), b"GGUF").unwrap();
        fs::create_dir_all(models.join(".partial")).unwrap();
        fs::write(models.join(".partial/x.gguf"), b"GGUF").unwrap();
        fs::write(models.join("loose.gguf"), b"GGUF").unwrap();

        let found = list(models).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "Vision");
        assert_eq!(found[0].size, 11);
        assert!(
            found[0]
                .mmproj
                .as_ref()
                .unwrap()
                .ends_with("mmproj-v-F16.gguf")
        );
        assert_eq!(list(&models.join("missing")).unwrap(), []);
    }

    #[test]
    fn importing_a_split_file_brings_every_part() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let paths = Paths::under(root.path());
        let models = &paths.models;
        fs::create_dir_all(&source).unwrap();
        for part in 1..=2 {
            fs::write(
                source.join(format!("Big-Q4_K_M-0000{part}-of-00002.gguf")),
                b"GGUF",
            )
            .unwrap();
        }
        fs::write(source.join("mmproj-Big-F16.gguf"), b"GGUF").unwrap();

        let model = import(
            &paths,
            &source.join("Big-Q4_K_M-00001-of-00002.gguf"),
            None,
            Some(&source.join("mmproj-Big-F16.gguf")),
        )
        .unwrap();
        assert_eq!(model.id, "Big-Q4_K_M");
        assert_eq!(model.weights.len(), 2);
        assert!(model.mmproj.is_some());
        assert!(source.join("Big-Q4_K_M-00002-of-00002.gguf").exists());
        assert!(
            import(
                &paths,
                &source.join("Big-Q4_K_M-00001-of-00002.gguf"),
                None,
                None
            )
            .is_err()
        );

        fs::remove_file(source.join("Big-Q4_K_M-00002-of-00002.gguf")).unwrap();
        assert!(
            import(
                &paths,
                &source.join("Big-Q4_K_M-00001-of-00002.gguf"),
                Some("Other"),
                None
            )
            .is_err()
        );
        assert!(!paths.downloads.join("Other.importing").exists());

        remove(models, "Big-Q4_K_M").unwrap();
        assert_eq!(list(models).unwrap(), []);
        assert!(remove(models, "../source").is_err());
    }
}
