//! The models that hear: whisper's, as whisper.cpp reads them, each with Silero's voice detection
//! beside it; and those that speak: Phonon, with a voice. They aren't models to talk to, so they are no part of [`crate::list`], and live in a
//! folder of their own (`~/.local/share/skyarch/speech`), which `llama-server` doesn't serve. A
//! package may put them in `/usr/share/skyarch/speech`.
//!
//! Which ones there are is fixed here, with the size and SHA-256 of each file: a download that is
//! anything else is refused, whatever the server says it is.

use std::fs;
use std::path::{Path, PathBuf};

use crate::hf::{Hub, Progress, RepoFile};
use crate::{Error, Paths, Result};

/// Where a package puts speech models.
const SYSTEM: &str = "/usr/share/skyarch/speech";

/// A file of a speech model or a voice, on Hugging Face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechFile {
    pub repo: &'static str,
    /// The commit it is taken from.
    pub revision: &'static str,
    /// Its path in the repo.
    pub path: &'static str,
    /// Its name here, as no other file has it.
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

impl SpeechFile {
    /// A file of a repo as it was at the commit `revision`, under the name it has there.
    const fn at(
        repo: &'static str,
        revision: &'static str,
        path: &'static str,
        size: u64,
        sha256: &'static str,
    ) -> SpeechFile {
        SpeechFile {
            repo,
            revision,
            path,
            name: path,
            size,
            sha256,
        }
    }

    /// Where it is on this computer, if it is.
    pub fn find(&self, paths: &Paths) -> Option<PathBuf> {
        [paths.speech.as_path(), Path::new(SYSTEM)]
            .iter()
            .map(|folder| folder.join(self.name))
            .find(|file| fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() == self.size))
    }
}

/// A model that turns speech to text, or a voice that does the reverse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechModel {
    /// `base`, `small-en`, `phonon-harper`. No two have the same, voices included.
    pub id: &'static str,
    /// `Whisper base`, `Harper`.
    pub name: &'static str,
    /// What it is good for, in a few words.
    pub about: &'static str,
    /// The languages it knows, as ISO 639 codes.
    pub languages: &'static [&'static str],
    /// The licence it is under, as SPDX names it.
    pub licence: &'static str,
    /// Its own file, then what else it needs. A voice's: its own, then the model's weights, its
    /// configuration and its words.
    pub files: &'static [SpeechFile],
}

impl SpeechModel {
    /// Bytes in all.
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Whether every file of it is on this computer.
    pub fn is_here(&self, paths: &Paths) -> bool {
        self.files.iter().all(|f| f.find(paths).is_some())
    }
}

const WHISPER: &str = "ggerganov/whisper.cpp";
const WHISPER_AT: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

/// Tells speech from silence and other sounds; every model comes with it.
pub const SILERO: SpeechFile = SpeechFile::at(
    "ggml-org/whisper-vad",
    "9ffd54a1e1ee413ddf265af9913beaf518d1639b",
    "ggml-silero-v6.2.0.bin",
    885_098,
    "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
);

/// The languages whisper's multilingual models know.
#[rustfmt::skip]
const MANY: &[&str] = &[
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it",
    "id", "hi", "fi", "vi", "he", "uk", "el", "ms", "cs", "ro", "da", "hu", "ta", "no", "th", "ur",
    "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn", "sr", "az", "sl", "kn",
    "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si",
    "km", "sn", "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo",
    "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl", "mg", "as", "tt", "haw", "ln", "ha",
    "ba", "jw", "su",
];

/// The speech models to choose from, the recommended one first, and those for English before the others.
pub const MODELS: &[SpeechModel] = &[
    SpeechModel {
        id: "base-en",
        name: "Whisper base, English",
        about: "quick, understands plain requests in English",
        languages: &["en"],
        licence: "MIT",
        files: &[
            SpeechFile::at(
                WHISPER,
                WHISPER_AT,
                "ggml-base.en-q5_1.bin",
                59_721_011,
                "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f",
            ),
            SILERO,
        ],
    },
    SpeechModel {
        id: "small-en",
        name: "Whisper small, English",
        about: "the most exact in English, about four times slower",
        languages: &["en"],
        licence: "MIT",
        files: &[
            SpeechFile::at(
                WHISPER,
                WHISPER_AT,
                "ggml-small.en-q5_1.bin",
                190_098_681,
                "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30",
            ),
            SILERO,
        ],
    },
    SpeechModel {
        id: "base",
        name: "Whisper base",
        about: "quick, in a hundred languages, a little less exact in English",
        languages: MANY,
        licence: "MIT",
        files: &[
            SpeechFile::at(
                WHISPER,
                WHISPER_AT,
                "ggml-base-q5_1.bin",
                59_707_625,
                "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
            ),
            SILERO,
        ],
    },
    SpeechModel {
        id: "small",
        name: "Whisper small",
        about: "more exact in a hundred languages, about four times slower",
        languages: MANY,
        licence: "MIT",
        files: &[
            SpeechFile::at(
                WHISPER,
                WHISPER_AT,
                "ggml-small-q5_1.bin",
                190_085_487,
                "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
            ),
            SILERO,
        ],
    },
];

const PHONON: &str = "gradium/phonon-31m-en";
const PHONON_AT: &str = "0a1604157a6c659480e779361a61f809451d0d49";

const PHONON_WEIGHTS: SpeechFile = SpeechFile {
    repo: PHONON,
    revision: PHONON_AT,
    path: "model.safetensors",
    name: "phonon-31m-en.safetensors",
    size: 102_823_920,
    sha256: "8a04cf833cfe69b67c2ec968b2d31244655b9accc84ade9c0ebcc176f2074607",
};

const PHONON_CONFIG: SpeechFile = SpeechFile {
    repo: PHONON,
    revision: PHONON_AT,
    path: "config.json",
    name: "phonon-31m-en.json",
    size: 4634,
    sha256: "b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85",
};

const PHONON_WORDS: SpeechFile = SpeechFile {
    repo: PHONON,
    revision: PHONON_AT,
    path: "tokenizer.json",
    name: "phonon-31m-en-tokenizer.json",
    size: 277_967,
    sha256: "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936",
};

/// A voice of Phonon's catalogue, by its path there.
const fn phonon(path: &'static str, name: &'static str, sha256: &'static str) -> SpeechFile {
    SpeechFile {
        repo: "gradium/phonon-voices",
        revision: "48cc4f312168a83651a71485b58640f09ad4bc36",
        path,
        name,
        size: 256_136,
        sha256,
    }
}

/// The voices to choose from, the recommended one first.
pub const VOICES: &[SpeechModel] = &[
    SpeechModel {
        id: "phonon-harper",
        name: "Harper",
        about: "a woman's voice, American English",
        languages: &["en"],
        licence: "Apache-2.0",
        files: &[
            phonon(
                "voices/4SZHfMpw-p46Ywgs.safetensors",
                "phonon-voice-harper.safetensors",
                "6b3da6e2d796a20c51af892c482bd6509fb88267a221aff83c870843dee2a123",
            ),
            PHONON_WEIGHTS,
            PHONON_CONFIG,
            PHONON_WORDS,
        ],
    },
    SpeechModel {
        id: "phonon-hugh",
        name: "Hugh",
        about: "a man's voice, British English",
        languages: &["en"],
        licence: "Apache-2.0",
        files: &[
            phonon(
                "voices/YyKcxPG7iIgS3jsK.safetensors",
                "phonon-voice-hugh.safetensors",
                "3169d74b47a54d1eb15e4c243f56393abe9fe90c7e1c308ecf96ee67618b152a",
            ),
            PHONON_WEIGHTS,
            PHONON_CONFIG,
            PHONON_WORDS,
        ],
    },
    SpeechModel {
        id: "phonon-maeve",
        name: "Maeve",
        about: "a woman's voice, British English",
        languages: &["en"],
        licence: "Apache-2.0",
        files: &[
            phonon(
                "voices/6PWnV0Nq4wu7RVBT.safetensors",
                "phonon-voice-maeve.safetensors",
                "56494ee67d533ad227ff0dfd0b1c13ff5aa91f1ad6e596e66c2986ba3005e844",
            ),
            PHONON_WEIGHTS,
            PHONON_CONFIG,
            PHONON_WORDS,
        ],
    },
    SpeechModel {
        id: "phonon-miles",
        name: "Miles",
        about: "a man's voice, American English",
        languages: &["en"],
        licence: "Apache-2.0",
        files: &[
            phonon(
                "voices/d9XCyhjo4JhkHF1d.safetensors",
                "phonon-voice-miles.safetensors",
                "eab20e4f159b48cfbc01b1885804e24f681f80e7a64f909182763a4e3361bee8",
            ),
            PHONON_WEIGHTS,
            PHONON_CONFIG,
            PHONON_WORDS,
        ],
    },
];

/// The model that hears named `id`.
pub fn model(id: &str) -> Option<&'static SpeechModel> {
    MODELS.iter().find(|m| m.id == id)
}

/// The voice named `id`.
pub fn voice(id: &str) -> Option<&'static SpeechModel> {
    VOICES.iter().find(|v| v.id == id)
}

/// All of them.
fn all() -> impl Iterator<Item = &'static SpeechModel> {
    MODELS.iter().chain(VOICES)
}

/// Whether some model knows the language with this code.
pub fn knows_language(code: &str) -> bool {
    MANY.contains(&code)
}

/// The model to hear with: `chosen` if it is here, else the first that is.
pub fn active(paths: &Paths, chosen: Option<&str>) -> Option<&'static SpeechModel> {
    chosen
        .and_then(model)
        .filter(|m| m.is_here(paths))
        .or_else(|| MODELS.iter().find(|m| m.is_here(paths)))
}

/// The voice to speak with, likewise.
pub fn active_voice(paths: &Paths, chosen: Option<&str>) -> Option<&'static SpeechModel> {
    chosen
        .and_then(voice)
        .filter(|v| v.is_here(paths))
        .or_else(|| VOICES.iter().find(|v| v.is_here(paths)))
}

/// Downloads the `files` that aren't here yet. `progress` is told how it goes, over all of them;
/// returning false stops it, and downloading them again resumes.
pub fn pull(
    hub: &Hub,
    paths: &Paths,
    files: &[SpeechFile],
    progress: &mut dyn FnMut(Progress<'_>) -> bool,
) -> Result<()> {
    fs::create_dir_all(&paths.speech)?;
    let total = files.iter().map(|f| f.size).sum();
    let mut done = 0;
    for file in files {
        if file.find(paths).is_none() {
            let wanted = RepoFile {
                path: file.path.into(),
                size: file.size,
                sha256: Some(file.sha256.into()),
            };
            // A folder each: many are called config.json where they come from.
            let partial = paths.downloads.join("speech").join(file.name);
            fs::create_dir_all(&partial)?;
            let from = (file.repo, file.revision);
            hub.download(from, &wanted, &partial, done, total, progress)?;
            fs::rename(partial.join(wanted.name()), paths.speech.join(file.name))?;
            fs::remove_dir(&partial)?;
        }
        done += file.size;
        if !progress(Progress {
            file: file.name,
            done,
            total,
        }) && done < total
        {
            return Err(Error::Cancelled);
        }
    }
    Ok(())
}

/// Deletes the `files`, but for those that something in `kept` needs too. What a package installed
/// stays: that is the package manager's.
pub fn remove(paths: &Paths, files: &[SpeechFile], kept: &[SpeechFile]) -> Result<()> {
    for file in files.iter().filter(|f| !kept.contains(f)) {
        let path = paths.speech.join(file.name);
        if path.exists() {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// The files of the models and voices on this computer, without the one named `id`.
pub fn files_beside(paths: &Paths, id: &str) -> Vec<SpeechFile> {
    all()
        .filter(|m| m.id != id && m.is_here(paths))
        .flat_map(|m| m.files.iter().copied())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `file` as if it was downloaded: as long, and empty.
    fn put(paths: &Paths, file: &SpeechFile) {
        fs::create_dir_all(&paths.speech).unwrap();
        let made = fs::File::create(paths.speech.join(file.name)).unwrap();
        made.set_len(file.size).unwrap();
    }

    #[test]
    fn a_model_is_here_once_all_its_files_are_whole() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let base = model("base").unwrap();
        assert!(active(&paths, None).is_none());
        put(&paths, &base.files[0]);
        assert!(!base.is_here(&paths));
        put(&paths, &SILERO);
        assert!(base.is_here(&paths));
        // One that isn't here gives way to one that is.
        assert_eq!(active(&paths, Some("small")).unwrap().id, "base");
        // Cut short: not it.
        fs::write(paths.speech.join(base.files[0].name), "x").unwrap();
        assert!(!base.is_here(&paths));
    }

    #[test]
    fn every_file_is_of_a_commit() {
        for file in MODELS.iter().chain(VOICES).flat_map(|m| m.files) {
            let hex = file.revision.bytes().all(|b| b.is_ascii_hexdigit());
            assert!(hex && file.revision.len() == 40, "{}", file.name);
        }
    }

    #[test]
    fn removing_a_model_leaves_what_another_needs() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let (base, small) = (model("base").unwrap(), model("small").unwrap());
        for file in base.files.iter().chain(small.files) {
            put(&paths, file);
        }
        remove(&paths, small.files, &files_beside(&paths, "small")).unwrap();
        assert!(base.is_here(&paths) && !small.is_here(&paths));
        remove(&paths, base.files, &files_beside(&paths, "base")).unwrap();
        assert_eq!(fs::read_dir(&paths.speech).unwrap().count(), 0);
        // Of two voices of a model, one goes and the model stays.
        let (harper, hugh) = (
            voice("phonon-harper").unwrap(),
            voice("phonon-hugh").unwrap(),
        );
        for file in harper.files.iter().chain(hugh.files) {
            put(&paths, file);
        }
        assert_eq!(active_voice(&paths, Some("phonon-hugh")), Some(hugh));
        remove(&paths, hugh.files, &files_beside(&paths, hugh.id)).unwrap();
        assert!(harper.is_here(&paths) && !hugh.is_here(&paths));
        assert_eq!(active_voice(&paths, Some("phonon-hugh")), Some(harper));
    }

    #[test]
    #[ignore = "needs the network"]
    fn a_file_that_is_another_than_expected_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let other = SpeechFile {
            sha256: MODELS[0].files[0].sha256,
            ..SILERO
        };
        let refused = pull(&Hub::new(None), &paths, &[other], &mut |_| true).unwrap_err();
        assert!(refused.to_string().contains("SHA-256"), "{refused}");
        assert!(!paths.speech.join(SILERO.name).exists());
        // Nothing of it is left to go on from, and the right one comes.
        pull(&Hub::new(None), &paths, &[SILERO], &mut |_| true).unwrap();
        assert!(SILERO.find(&paths).is_some());
        // From a commit, under another name.
        let voice = voice("phonon-harper").unwrap().files[0];
        pull(&Hub::new(None), &paths, &[voice], &mut |_| true).unwrap();
        assert!(voice.find(&paths).is_some());
        assert_eq!(
            fs::read_dir(paths.downloads.join("speech"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn the_catalog_is_sound() {
        let mut ids = Vec::new();
        for model in all() {
            assert!(model.languages.contains(&"en"), "{}", model.id);
            let hears = model.files.contains(&SILERO);
            assert!(hears == MODELS.contains(model), "{}", model.id);
            for file in model.files {
                assert!(file.sha256.len() == 64 && crate::valid_id(file.name));
                // What has the same name is the same.
                let same = |f: &&SpeechFile| f.name == file.name;
                let mut others = all().flat_map(|m| m.files).filter(same);
                assert!(others.all(|f| f == file), "{}", file.name);
            }
            assert!(!ids.contains(&model.id));
            ids.push(model.id);
        }
    }
}
