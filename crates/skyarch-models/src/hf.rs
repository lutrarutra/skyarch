//! Hugging Face: finding GGUF repos and downloading one quantisation into the models folder.
//!
//! Uses the Hub's public HTTP API: `/api/models?search=` to find repos, `/api/models/{repo}/tree`
//! for their files with sizes and SHA-256 sums, `/{repo}/resolve/main/{file}` for the bytes. A
//! download goes to the downloads folder, resumes where it stopped, is checked against its sum,
//! and moves into the models folder whole. `HF_ENDPOINT` points it at a mirror, as it does for
//! Hugging Face's own tools.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::local::{self, Local, is_mmproj, split_part};
use crate::{Error, Paths, Result, valid_id};

const ENDPOINT: &str = "https://huggingface.co";
/// The branch a repo's files are taken from.
pub(crate) const MAIN: &str = "main";
/// A page of the API: a slow server is waited for this long.
const API_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A download that sends nothing for this long has stalled.
pub(crate) const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// A client for the Hub.
#[derive(Debug)]
pub struct Hub {
    endpoint: String,
    token: Option<String>,
    api: ureq::Agent,
    files: ureq::Agent,
}

/// A repo found by a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    pub id: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub likes: u64,
    #[serde(default)]
    pub pipeline_tag: Option<String>,
}

impl Repo {
    /// Whether the repo says its model reads images.
    pub fn vision(&self) -> bool {
        self.pipeline_tag.as_deref() == Some("image-text-to-text")
    }
}

/// A file in a repo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoFile {
    pub path: String,
    pub size: u64,
    /// The SHA-256 of a file kept in LFS (every GGUF file is).
    pub sha256: Option<String>,
}

impl RepoFile {
    /// The name without folders.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// One quantisation of the weights: a file, or the parts of a split one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Quant {
    /// `Q4_K_M`, `UD-Q4_K_XL`, `BF16`; a file's stem when it names none.
    pub name: String,
    pub files: Vec<RepoFile>,
}

impl Quant {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// How far a download has got.
#[derive(Debug, Clone, Copy)]
pub struct Progress<'a> {
    /// The file being fetched.
    pub file: &'a str,
    /// Bytes of every file so far, and of them all.
    pub done: u64,
    pub total: u64,
}

impl Hub {
    /// A client, with a token for gated and private repos if there is one.
    pub fn new(token: Option<String>) -> Hub {
        let endpoint = std::env::var("HF_ENDPOINT")
            .ok()
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| ENDPOINT.into());
        Hub {
            endpoint: endpoint.trim_end_matches('/').into(),
            token: token.filter(|t| !t.is_empty()),
            api: skyarch_model::http_agent(Some(API_TIMEOUT), CONNECT_TIMEOUT, None),
            files: skyarch_model::http_agent(None, CONNECT_TIMEOUT, Some(STALL_TIMEOUT)),
        }
    }

    fn get(
        &self,
        agent: &ureq::Agent,
        url: &str,
    ) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let request = agent.get(url);
        match &self.token {
            Some(token) => request.header("Authorization", format!("Bearer {token}")),
            None => request,
        }
    }

    /// GGUF repos matching `query`, most downloaded first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Repo>> {
        let url = format!("{}/api/models", self.endpoint);
        let mut response = self
            .get(&self.api, &url)
            .query("search", query)
            .query("filter", "gguf")
            .query("sort", "downloads")
            .query("limit", limit.to_string())
            .call()?;
        check(&mut response)?;
        Ok(response.body_mut().read_json()?)
    }

    /// Every file in a repo's main branch.
    pub fn files(&self, repo: &str) -> Result<Vec<RepoFile>> {
        check_repo(repo)?;
        let url = format!("{}/api/models/{repo}/tree/main", self.endpoint);
        let mut response = self.get(&self.api, &url).query("recursive", "1").call()?;
        check(&mut response)?;
        let entries: Vec<TreeEntry> = response.body_mut().read_json()?;
        Ok(entries
            .into_iter()
            .filter(|e| e.kind == "file")
            .map(|e| RepoFile {
                path: e.path,
                size: e.lfs.as_ref().map_or(e.size, |l| l.size),
                sha256: e.lfs.map(|l| l.oid),
            })
            .collect())
    }

    /// Downloads one quantisation of `repo` (and a projector, if it has one) as the local model
    /// `id`, by default the repo's name and the quantisation: `Qwen3-VL-8B-Instruct-Q4_K_M`.
    /// `mmproj` names the projector file to take; by default the most precise one. `progress` is
    /// told how it goes; returning false stops the download, which a later pull resumes.
    pub fn pull(
        &self,
        paths: &Paths,
        repo: &str,
        quant: &str,
        id: Option<&str>,
        mmproj: Option<&str>,
        progress: &mut dyn FnMut(Progress<'_>) -> bool,
    ) -> Result<Local> {
        let files = self.files(repo)?;
        let quants = quants(&files);
        let chosen = quants
            .iter()
            .find(|q| q.name.eq_ignore_ascii_case(quant))
            .ok_or_else(|| {
                let names: Vec<_> = quants.iter().map(|q| q.name.as_str()).collect();
                Error::Invalid(if names.is_empty() {
                    format!("{repo} has no GGUF weights")
                } else {
                    format!("{repo} has no {quant}; it has {}", names.join(", "))
                })
            })?;
        let projector = match mmproj {
            Some(name) => Some(
                projectors(&files)
                    .into_iter()
                    .find(|f| f.name() == name || f.path == name)
                    .ok_or_else(|| Error::Invalid(format!("{repo} has no projector {name}")))?,
            ),
            None => projectors(&files).into_iter().next(),
        };

        let id = match id {
            Some(id) => id.to_string(),
            None => default_id(repo, &chosen.name),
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

        let partial = paths.downloads.join(&id);
        fs::create_dir_all(&partial)?;
        let wanted: Vec<&RepoFile> = chosen.files.iter().chain(projector.as_ref()).collect();
        let total = wanted.iter().map(|f| f.size).sum();
        let mut done = 0;
        for file in wanted {
            self.download((repo, MAIN), file, &partial, done, total, progress)?;
            done += file.size;
        }
        fs::write(
            partial.join("source.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "repo": repo,
                "quant": chosen.name,
                "files": chosen.files.iter().chain(projector.as_ref()).map(|f| &f.path).collect::<Vec<_>>(),
            }))?,
        )?;
        fs::create_dir_all(&paths.models)?;
        fs::rename(&partial, &folder)?;
        local::list(&paths.models)?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(|| Error::Invalid(format!("{id} holds no weights")))
    }

    /// Fetches one file of a repo's branch or commit into `folder`: to `name.part`, resuming one that is there, then checked
    /// against its sum and renamed. A file already there whole is kept.
    pub(crate) fn download(
        &self,
        (repo, revision): (&str, &str),
        file: &RepoFile,
        folder: &Path,
        before: u64,
        total: u64,
        progress: &mut dyn FnMut(Progress<'_>) -> bool,
    ) -> Result<()> {
        let name = file.name();
        if name.starts_with('.') || name.contains('\\') {
            return Err(Error::Invalid(format!("{name:?} isn't a name to save")));
        }
        let target = folder.join(name);
        if fs::metadata(&target).is_ok_and(|m| m.len() == file.size) {
            if !progress(Progress {
                file: name,
                done: before + file.size,
                total,
            }) {
                return Err(Error::Cancelled);
            }
            return Ok(());
        }
        let part = folder.join(format!("{name}.part"));
        let mut have = fs::metadata(&part).map_or(0, |m| m.len());
        if have > file.size {
            fs::remove_file(&part)?;
            have = 0;
        }

        let mut hash = Sha256::new();
        if have > 0 {
            // Of a large model this takes minutes, which is progress too.
            let mut existing = File::open(&part)?.take(have);
            let mut buffer = vec![0; 1 << 20];
            let (mut read, mut last) = (0, 0);
            loop {
                let n = existing.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
                read += n as u64;
                if read - last >= 1 << 22 {
                    last = read;
                    if !progress(Progress {
                        file: name,
                        done: before + read,
                        total,
                    }) {
                        return Err(Error::Cancelled);
                    }
                }
            }
        }

        if have < file.size {
            let url = format!(
                "{}/{repo}/resolve/{revision}/{}",
                self.endpoint,
                encode_path(&file.path)
            );
            let mut request = self.get(&self.files, &url);
            if have > 0 {
                request = request.header("Range", format!("bytes={have}-"));
            }
            let mut response = request.call()?;
            let status = response.status().as_u16();
            if status == 200 && have > 0 {
                // The server sent the whole file: start again.
                have = 0;
                hash = Sha256::new();
            } else if status != 206 && status != 200 {
                check(&mut response)?;
            }
            let mut out = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(have == 0)
                .append(have > 0)
                .open(&part)?;
            let mut body = response.body_mut().as_reader();
            let mut buffer = vec![0; 1 << 20];
            let mut last = 0;
            loop {
                let n = body.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buffer[..n])?;
                hash.update(&buffer[..n]);
                have += n as u64;
                // Every 4 MB: often enough to stop soon when asked.
                if have - last >= 1 << 22 || have == file.size {
                    last = have;
                    if !progress(Progress {
                        file: name,
                        done: before + have,
                        total,
                    }) {
                        out.sync_all()?;
                        return Err(Error::Cancelled);
                    }
                }
            }
            out.sync_all()?;
        }

        if have != file.size {
            return Err(Error::Invalid(format!(
                "{name}: got {have} bytes of {}; run it again to resume",
                file.size
            )));
        }
        if let Some(expected) = &file.sha256 {
            let got = hex(&hash.finalize());
            if !got.eq_ignore_ascii_case(expected) {
                fs::remove_file(&part)?;
                return Err(Error::Invalid(format!(
                    "{name}: the download doesn't match its SHA-256 and was deleted"
                )));
            }
        }
        if name.to_lowercase().ends_with(".gguf") {
            let mut magic = [0; 4];
            File::open(&part)?.read_exact(&mut magic)?;
            if &magic != b"GGUF" {
                fs::remove_file(&part)?;
                return Err(Error::Invalid(format!("{name} isn't a GGUF file")));
            }
        }
        fs::rename(&part, &target)?;
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct TreeEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    #[serde(default)]
    size: u64,
    lfs: Option<Lfs>,
}

#[derive(Debug, Deserialize)]
struct Lfs {
    oid: String,
    size: u64,
}

/// An error status as an error, with the start of what the server said.
fn check(response: &mut ureq::http::Response<ureq::Body>) -> Result<()> {
    let status = response.status().as_u16();
    if status < 400 {
        return Ok(());
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(4096)
        .read_to_string()
        .unwrap_or_default();
    let message = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"].as_str().map(String::from))
        .unwrap_or(body);
    Err(match status {
        401 | 403 => Error::Status(
            status,
            format!(
                "{message} (a gated or private repo needs a token: `skyarch models key huggingface`)"
            ),
        ),
        _ => Error::Status(status, message.chars().take(300).collect()),
    })
}

/// `owner/name`, each part letters, digits, `-`, `_` and `.`.
fn check_repo(repo: &str) -> Result<()> {
    let valid = repo
        .split_once('/')
        .is_some_and(|(owner, name)| valid_id(owner) && valid_id(name));
    if valid {
        Ok(())
    } else {
        Err(Error::Invalid(format!("{repo:?} isn't a repo: owner/name")))
    }
}

/// A repo path for a URL: each segment percent-encoded, the slashes kept.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The weights in a repo by quantisation, smallest first. Projectors aren't weights.
pub fn quants(files: &[RepoFile]) -> Vec<Quant> {
    let mut quants: Vec<Quant> = Vec::new();
    for file in files {
        let name = file.name();
        if !name.to_lowercase().ends_with(".gguf") || is_mmproj(name) {
            continue;
        }
        let stem = &name[..name.len() - ".gguf".len()];
        let base = split_part(stem).map_or(stem, |(base, _, _)| base);
        let folder = file.path.rsplit_once('/').map(|(folder, _)| folder);
        let quant = quant_of(base)
            .or_else(|| folder.and_then(|f| quant_of(f.rsplit('/').next().unwrap_or(f))))
            .unwrap_or_else(|| base.to_string());
        match quants.iter_mut().find(|q| q.name == quant) {
            Some(q) => q.files.push(file.clone()),
            None => quants.push(Quant {
                name: quant,
                files: vec![file.clone()],
            }),
        }
    }
    for quant in &mut quants {
        quant.files.sort_by(|a, b| a.path.cmp(&b.path));
    }
    quants.sort_by_key(|q| q.size());
    quants
}

/// The projectors in a repo, the most precise first: F16, BF16, F32, then the quantised ones.
pub fn projectors(files: &[RepoFile]) -> Vec<RepoFile> {
    let mut found: Vec<RepoFile> = files
        .iter()
        .filter(|f| f.name().to_lowercase().ends_with(".gguf") && is_mmproj(f.name()))
        .cloned()
        .collect();
    let rank = |f: &RepoFile| {
        let name = f.name().to_lowercase();
        let stem = name.trim_end_matches(".gguf");
        match quant_of(stem).map(|q| q.to_lowercase()).as_deref() {
            Some("f16") => 0,
            Some("bf16") => 1,
            Some("f32") => 2,
            Some("q8_0") => 3,
            _ => 4,
        }
    };
    found.sort_by_key(|f| (rank(f), f.path.clone()));
    found
}

/// The quantisation a file's stem names: its last part that looks like one (`Q4_K_M`, `IQ3_XXS`,
/// `BF16`), with an `UD-` before it kept (Unsloth's dynamic quants).
pub fn quant_of(stem: &str) -> Option<String> {
    let parts: Vec<&str> = stem.split(['-', '.']).collect();
    let at = parts.iter().rposition(|p| looks_like_quant(p))?;
    let quant = parts[at];
    Some(match at.checked_sub(1).map(|i| parts[i]) {
        Some(ud) if ud.eq_ignore_ascii_case("ud") => format!("{ud}-{quant}"),
        _ => quant.to_string(),
    })
}

fn looks_like_quant(part: &str) -> bool {
    let lower = part.to_lowercase();
    let starts_digit = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_digit());
    matches!(lower.as_str(), "f16" | "bf16" | "f32" | "fp16" | "fp32")
        || lower.strip_prefix("iq").is_some_and(starts_digit)
        || lower.strip_prefix("tq").is_some_and(starts_digit)
        || lower.strip_prefix('q').is_some_and(starts_digit)
        || lower == "mxfp4"
}

/// The repo's name without its `-GGUF`, and the quantisation if the name doesn't hold it.
fn default_id(repo: &str, quant: &str) -> String {
    let name = repo.rsplit('/').next().unwrap_or(repo);
    let lower = name.to_lowercase();
    let name = ["-gguf", "_gguf", ".gguf"]
        .iter()
        .find_map(|suffix| {
            lower
                .ends_with(suffix)
                .then(|| &name[..name.len() - suffix.len()])
        })
        .unwrap_or(name);
    if name.to_lowercase().contains(&quant.to_lowercase()) {
        name.to_string()
    } else {
        format!("{name}-{quant}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64) -> RepoFile {
        RepoFile {
            path: path.into(),
            size,
            sha256: None,
        }
    }

    #[test]
    fn what_is_there_already_is_checked_with_progress() {
        let dir = tempfile::tempdir().unwrap();
        let mut weights = vec![7; 9 << 20];
        weights[..4].copy_from_slice(b"GGUF");
        let part = dir.path().join("M-Q8_0.gguf.part");
        fs::write(&part, &weights).unwrap();
        let file = RepoFile {
            path: "M-Q8_0.gguf".into(),
            size: weights.len() as u64,
            sha256: Some(hex(&Sha256::digest(&weights))),
        };
        // Whole, so nothing is asked of a server.
        let hub = Hub::new(None);
        let mut told = Vec::new();
        let mut download = |goes_on: bool| {
            let mut progress = |p: Progress<'_>| {
                told.push(p.done);
                goes_on
            };
            hub.download(
                ("a/b", "main"),
                &file,
                dir.path(),
                100,
                file.size,
                &mut progress,
            )
        };
        assert!(matches!(download(false), Err(Error::Cancelled)));
        assert!(part.exists());
        download(true).unwrap();
        assert!(!part.exists());
        let (first, second) = (100 + (4 << 20), 100 + (8 << 20));
        assert_eq!(told, [first, first, second]);
    }

    #[test]
    fn quantisations_are_read_from_names() {
        assert_eq!(
            quant_of("Qwen3VL-8B-Instruct-Q8_0").as_deref(),
            Some("Q8_0")
        );
        assert_eq!(quant_of("Qwen4-35B-A3B-Q4_K_M").as_deref(), Some("Q4_K_M"));
        assert_eq!(
            quant_of("gemma-4-27b-it-UD-Q4_K_XL").as_deref(),
            Some("UD-Q4_K_XL")
        );
        assert_eq!(quant_of("model.IQ3_XXS").as_deref(), Some("IQ3_XXS"));
        assert_eq!(
            quant_of("SmolVLM-256M-Instruct-f16").as_deref(),
            Some("f16")
        );
        assert_eq!(quant_of("Qwen3-VL-8B-Instruct"), None);
    }

    #[test]
    fn files_group_into_quantisations_and_projectors() {
        let files = [
            file(".gitattributes", 1),
            file("README.md", 1),
            file("M-Q8_0.gguf", 800),
            file("Q4_K_M/M-Q4_K_M-00002-of-00002.gguf", 200),
            file("Q4_K_M/M-Q4_K_M-00001-of-00002.gguf", 250),
            file("mmproj-M-Q8_0.gguf", 50),
            file("mmproj-M-F16.gguf", 90),
            file("BF16/M-00001-of-00001.gguf", 1600),
        ];
        let quants = quants(&files);
        let names: Vec<_> = quants.iter().map(|q| (q.name.as_str(), q.size())).collect();
        assert_eq!(names, [("Q4_K_M", 450), ("Q8_0", 800), ("BF16", 1600)]);
        assert_eq!(
            quants[0].files[0].path,
            "Q4_K_M/M-Q4_K_M-00001-of-00002.gguf"
        );
        let projectors: Vec<_> = projectors(&files).into_iter().map(|f| f.path).collect();
        assert_eq!(projectors, ["mmproj-M-F16.gguf", "mmproj-M-Q8_0.gguf"]);
    }

    #[test]
    fn names_and_paths_are_made_safe() {
        assert_eq!(
            default_id("Qwen/Qwen3-VL-8B-Instruct-GGUF", "Q4_K_M"),
            "Qwen3-VL-8B-Instruct-Q4_K_M"
        );
        assert_eq!(
            default_id("ggml-org/SmolVLM-256M-Instruct-Q8_0-GGUF", "Q8_0"),
            "SmolVLM-256M-Instruct-Q8_0"
        );
        assert!(check_repo("Qwen/Qwen3-VL-8B-Instruct-GGUF").is_ok());
        assert!(check_repo("../etc").is_err());
        assert!(check_repo("a/b/c").is_err());
        assert_eq!(encode_path("Q4 K/a+b.gguf"), "Q4%20K/a%2Bb.gguf");
    }

    #[test]
    fn tree_entries_carry_the_lfs_sum() {
        let json = r#"[{"type":"file","oid":"x","size":135,"lfs":{"oid":"b780","size":1834427296,"pointerSize":135},"path":"M-Q8_0.gguf"},
                       {"type":"directory","oid":"y","size":0,"path":"BF16"}]"#;
        let entries: Vec<TreeEntry> = serde_json::from_str(json).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].lfs.as_ref().unwrap().size, 1834427296);
    }

    /// Finds and downloads the smallest vision model on the Hub (about 280 MB). Needs the network:
    /// `cargo test -p skyarch-models -- --ignored`.
    #[test]
    #[ignore = "needs the network and 280 MB"]
    fn pulls_a_small_vision_model() {
        let hub = Hub::new(None);
        let found = hub.search("SmolVLM-256M-Instruct", 5).unwrap();
        assert!(
            found
                .iter()
                .any(|r| r.id == "ggml-org/SmolVLM-256M-Instruct-GGUF")
        );

        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        let mut updates = 0;
        let model = hub
            .pull(
                &paths,
                "ggml-org/SmolVLM-256M-Instruct-GGUF",
                "Q8_0",
                None,
                None,
                &mut |_| {
                    updates += 1;
                    true
                },
            )
            .unwrap();
        assert_eq!(model.id, "SmolVLM-256M-Instruct-Q8_0");
        assert!(model.mmproj.is_some());
        assert!(updates >= 2);
        assert!(!paths.downloads.join(&model.id).exists());
    }
}
