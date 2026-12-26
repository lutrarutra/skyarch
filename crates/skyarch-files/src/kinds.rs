//! Kinds of file, by extension: ours for what people ask for ("my photos", "the PDF"), and
//! ripgrep's list of file types for everything else (`rust`, `py`, `markdown`…).

use std::path::Path;

use ignore::types::{Types, TypesBuilder};

/// Our kinds, each with its extensions (lowercase). A file's kind is the first that lists its
/// extension, so `pdf` comes before `document`.
pub const KINDS: [(&str, &[&str]); 10] = [
    ("pdf", &["pdf"]),
    (
        "document",
        &[
            "pdf", "odt", "doc", "docx", "rtf", "txt", "md", "epub", "tex",
        ],
    ),
    ("spreadsheet", &["ods", "xls", "xlsx", "csv", "tsv"]),
    ("presentation", &["odp", "ppt", "pptx", "key"]),
    (
        "image",
        &[
            "png", "jpg", "jpeg", "gif", "webp", "svg", "heic", "heif", "avif", "bmp", "tif",
            "tiff", "raw", "cr2", "nef", "dng",
        ],
    ),
    (
        "audio",
        &["mp3", "flac", "ogg", "opus", "wav", "m4a", "aac", "wma"],
    ),
    ("video", &["mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv"]),
    (
        "archive",
        &["zip", "tar", "gz", "tgz", "xz", "zst", "bz2", "7z", "rar"],
    ),
    ("package", &["deb", "rpm", "appimage", "flatpakref", "iso"]),
    ("ebook", &["epub", "mobi", "azw3"]),
];

/// Words people use for our kinds: "photos" is `image`.
const SYNONYMS: [(&str, &str); 12] = [
    ("documents", "document"),
    ("docs", "document"),
    ("pdfs", "pdf"),
    ("photo", "image"),
    ("photos", "image"),
    ("picture", "image"),
    ("pictures", "image"),
    ("images", "image"),
    ("music", "audio"),
    ("song", "audio"),
    ("songs", "audio"),
    ("videos", "video"),
];

/// The kind `word` names, if it names one of ours: `photos` is `image`.
pub fn kind_named(word: &str) -> Option<&'static str> {
    let word = word.to_lowercase();
    KINDS
        .iter()
        .map(|(kind, _)| *kind)
        .find(|kind| *kind == word)
        .or_else(|| {
            SYNONYMS
                .iter()
                .find(|(synonym, _)| *synonym == word)
                .map(|(_, kind)| *kind)
        })
}

/// The kind of `path`, by its extension, if it is one of ours.
pub fn kind_of(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    KINDS
        .iter()
        .find(|(_, extensions)| extensions.contains(&extension.as_str()))
        .map(|(kind, _)| *kind)
}

/// The kinds a query asks for: any of them matches.
#[derive(Debug)]
pub struct Selection {
    ours: Vec<&'static [&'static str]>,
    ripgrep: Option<Types>,
}

impl Selection {
    pub fn new(names: &[String]) -> Result<Selection, String> {
        let mut ours = Vec::new();
        let mut theirs = Vec::new();
        for name in names {
            match kind_named(name) {
                Some(kind) => ours.extend(
                    KINDS
                        .iter()
                        .filter(|(k, _)| *k == kind)
                        .map(|(_, extensions)| *extensions),
                ),
                None => theirs.push(name.as_str()),
            }
        }
        let ripgrep = if theirs.is_empty() {
            None
        } else {
            let mut builder = TypesBuilder::new();
            builder.add_defaults();
            let known: Vec<String> = builder
                .definitions()
                .into_iter()
                .map(|d| d.name().to_owned())
                .collect();
            for name in &theirs {
                if !known.iter().any(|k| k == name) {
                    return Err(format!("no kind of file called {name:?}"));
                }
                builder.select(name);
            }
            Some(builder.build().map_err(|e| e.to_string())?)
        };
        Ok(Selection { ours, ripgrep })
    }

    pub fn matches(&self, path: &Path) -> bool {
        if self.ours.is_empty() && self.ripgrep.is_none() {
            return true;
        }
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase);
        let ours = extension
            .as_deref()
            .is_some_and(|e| self.ours.iter().any(|list| list.contains(&e)));
        ours || self
            .ripgrep
            .as_ref()
            .is_some_and(|types| types.matched(path, false).is_whitelist())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_extension_and_by_name() {
        assert_eq!(kind_of(Path::new("a/Report.PDF")), Some("pdf"));
        assert_eq!(kind_of(Path::new("notes.md")), Some("document"));
        assert_eq!(kind_of(Path::new("IMG_1.HEIC")), Some("image"));
        assert_eq!(kind_of(Path::new("main.rs")), None);
        assert_eq!(kind_named("Photos"), Some("image"));
        assert_eq!(kind_named("rust"), None);
    }
}
