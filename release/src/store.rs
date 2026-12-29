//! The place on the web: Cloudflare R2, which speaks S3, by curl. curl signs the requests itself (`--aws-sigv4`), and
//! is told everything on its stdin, so that no secret is on a command line. It is there wherever pacman is.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Write as _};
use std::path::Path;
use std::process::Stdio;

use crate::{Result, Temporary, at, output_with, setting, sha256, tool, write};

/// pacman looks each time whether the list has changed, and takes the list and its signature one after the other: an
/// old one of either, kept on the way, wouldn't go with the new one of the other.
pub const LIST: &str = "no-cache";
/// What has this name never changes.
pub const PACKAGE: &str = "public, max-age=31536000, immutable";

/// A large file goes there in parts of this size: R2 takes up to 5 GiB at once, and ten thousand parts. A part that
/// breaks off is sent again, and not all of it.
const PART: u64 = 64 << 20;
/// What is larger goes there in parts, where the caller leaves it to the store.
const LARGE: u64 = 512 << 20;

/// A file's sum, kept beside it: a list of the store's says only names.
const SUM: &str = "x-amz-meta-sha256";
/// How many files are asked about at once, and by how many connections.
const HEADS: usize = 200;
const CONNECTIONS: usize = 8;

/// What to ask of curl: lines of its settings.
type Ask = Vec<(&'static str, String)>;

#[derive(Debug)]
pub struct Store {
    /// Where files are written, with the bucket.
    address: String,
    /// `ID:SECRET`.
    who: String,
    /// Where everybody reads them.
    public: String,
}

/// A file in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub key: String,
    /// When it was put there, as `2026-12-25T10:00:00.000Z`.
    pub time: String,
}

impl Store {
    pub fn open() -> Result<Self> {
        let endpoint = setting("R2_ENDPOINT").or_else(|_| {
            setting("R2_ACCOUNT_ID").map(|id| format!("https://{id}.r2.cloudflarestorage.com"))
        })?;
        let public = setting("R2_BUCKET_URL")?.trim_end_matches('/').to_owned();
        for address in [&endpoint, &public] {
            if !address.starts_with("https://") && !address.starts_with("http://127.0.0.1:") {
                return Err(format!("{address} isn't an https address"));
            }
        }
        Ok(Self {
            address: format!("{endpoint}/{}", setting("R2_BUCKET")?),
            who: format!(
                "{}:{}",
                setting("R2_ACCESS_KEY_ID")?,
                setting("R2_SECRET_ACCESS_KEY")?
            ),
            public,
        })
    }

    /// The public address, as a person sees it.
    pub fn public(&self) -> &str {
        &self.public
    }

    /// Fetches a file into `to`; false if there is none.
    pub fn get(&self, key: &str, to: &Path) -> Result<bool> {
        let mut ask = self.ask(key)?;
        ask.push(("output", text(to)?));
        found(ask, key)
    }

    /// The sums that these files were put there with, by `put_package`: None for one that isn't there, and an empty one
    /// for one that says none.
    pub fn sums(&self, keys: &[String]) -> Result<Vec<Option<String>>> {
        self.heads(keys, |key| self.ask(key))
    }

    /// Which of these files everybody can get, by the address as pacman asks for it.
    pub fn arrive(&self, keys: &[String]) -> Result<Vec<bool>> {
        let ask = |key: &str| Ok(vec![("url", format!("{}/{key}", self.public))]);
        Ok(self.heads(keys, ask)?.iter().map(Option::is_some).collect())
    }

    fn heads(
        &self,
        keys: &[String],
        ask: impl Fn(&str) -> Result<Ask>,
    ) -> Result<Vec<Option<String>>> {
        let mut found = Vec::new();
        for keys in keys.chunks(HEADS) {
            let mut settings = format!("parallel\nparallel-max = {CONNECTIONS}\n");
            for (n, key) in keys.iter().enumerate() {
                if n > 0 {
                    settings += "next\n";
                }
                settings += "silent\nshow-error\nhead\nconnect-timeout = 30\nmax-time = 120\nretry = 4\n\
                             retry-all-errors\noutput = \"/dev/null\"\n";
                // They come in any order.
                writeln!(
                    settings,
                    "write-out = \"{n} %{{http_code}} %header{{{SUM}}}\\n\""
                )
                .expect("a String");
                for (name, value) in ask(key)? {
                    settings += &line(name, &value)?;
                }
            }
            let said = run(&settings)?;
            let mut these = vec![None; keys.len()];
            let mut answers = 0;
            for line in said.lines() {
                let mut words = line.split(' ');
                let n: Option<usize> = words.next().and_then(|n| n.parse().ok());
                let (Some(n), Some(code)) = (n.filter(|n| *n < keys.len()), words.next()) else {
                    continue;
                };
                answers += 1;
                these[n] = match code {
                    "200" => Some(words.next().unwrap_or_default().to_owned()),
                    "404" => None,
                    _ => return Err(format!("{} can't be asked for: {code}", keys[n])),
                };
            }
            if answers != keys.len() {
                return Err("the store left some questions without an answer".into());
            }
            found.extend(these);
        }
        Ok(found)
    }

    /// The same as everybody gets it.
    pub fn get_public(&self, key: &str, to: &Path) -> Result<bool> {
        let address = format!("{}/{key}", self.public);
        found(vec![("url", address), ("output", text(to)?)], key)
    }

    /// Fetches a file from somewhere else.
    pub fn fetch(address: &str, to: &Path) -> Result<bool> {
        let ask = vec![
            ("url", address.to_owned()),
            ("output", text(to)?),
            // Of files of several GB: as long as something arrives.
            ("max-time", "7200".into()),
            ("speed-limit", "10000".into()),
            ("speed-time", "60".into()),
            // Where what GitHub has under Releases is.
            ("location", String::new()),
            ("proto-redir", "=https".into()),
        ];
        found(ask, address)
    }

    /// The sum of a file as everybody gets it. It is kept nowhere, as it may be larger than the memory.
    pub fn public_sum(&self, key: &str) -> Result<String> {
        let settings = format!(
            "silent\nshow-error\nfail\nconnect-timeout = 30\nmax-time = 3600\n{}",
            line("url", &format!("{}/{key}", self.public))?
        );
        let failed = |e: std::io::Error| format!("curl: {e}");
        let mut curl = tool("curl")
            .args(["-q", "--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        if let Some(mut stdin) = curl.stdin.take() {
            stdin.write_all(settings.as_bytes()).map_err(failed)?;
        }
        let content = curl.stdout.take().ok_or("curl has no stdout")?;
        let sum = tool("sha256sum")
            .stdin(content)
            .output()
            .map_err(|e| format!("sha256sum: {e}"))?;
        let status = curl.wait().map_err(failed)?;
        if !status.success() || !sum.status.success() {
            return Err(format!("curl: {status}"));
        }
        let sum = String::from_utf8_lossy(&sum.stdout);
        Ok(sum.split_whitespace().next().unwrap_or_default().to_owned())
    }

    /// Puts a file there. With `only_new` it stays as it is if there is one of that name, and this says false.
    pub fn put(&self, key: &str, from: &Path, cache: &str, only_new: bool) -> Result<bool> {
        self.put_known(key, from, cache, only_new, &sha256(from)?, false)
    }

    /// Puts a package there whose sum is known, and has the store keep that beside it. False if there is one of that name.
    pub fn put_package(&self, key: &str, from: &Path, sum: &str) -> Result<bool> {
        let size = from.metadata().map_err(|e| at(from, e))?.len();
        if size <= LARGE {
            return self.put_known(key, from, PACKAGE, true, sum, true);
        }
        // R2 can't be told then to take only a new one.
        if self.sums(&[key.to_owned()])?[0].is_some() {
            return Ok(false);
        }
        self.put_in_parts(key, from, PACKAGE, Some(sum))
            .map(|()| true)
    }

    fn put_known(
        &self,
        key: &str,
        from: &Path,
        cache: &str,
        only_new: bool,
        sum: &str,
        keep_sum: bool,
    ) -> Result<bool> {
        let mut ask = self.ask_to_put(key, from, cache, sum)?;
        if keep_sum {
            ask.push(("header", format!("{SUM}: {sum}")));
        }
        if only_new {
            ask.push(("header", "If-None-Match: *".into()));
        }
        match curl(&[ask])?.0.as_str() {
            "200" => Ok(true),
            "412" if only_new => Ok(false),
            code => Err(format!("{key} wasn't taken: the store says {code}")),
        }
    }

    /// Puts a file of any size there, in parts. It is there when all have arrived, and not before.
    pub fn put_large(&self, key: &str, from: &Path, cache: &str) -> Result {
        self.put_in_parts(key, from, cache, None)
    }

    fn put_in_parts(&self, key: &str, from: &Path, cache: &str, sum: Option<&str>) -> Result {
        let mut ask = self.ask(&format!("{key}?uploads="))?;
        ask.push(("request", "POST".into()));
        ask.push(("header", format!("Cache-Control: {cache}")));
        ask.push(("header", "Content-Type: application/octet-stream".into()));
        if let Some(sum) = sum {
            ask.push(("header", format!("{SUM}: {sum}")));
        }
        let (code, said) = curl(&[ask])?;
        let upload = between(&said, "<UploadId>", "</UploadId>")
            .filter(|_| code == "200")
            .ok_or(format!("{key} wasn't taken: the store says {code}"))?;
        self.put_parts(key, from, &escaped(upload))
            .inspect_err(|_| {
                // Else R2 does it after a week.
                let gone = self.ask(&format!("{key}?uploadId={}", escaped(upload)));
                let _ = gone.and_then(|mut ask| {
                    ask.push(("request", "DELETE".into()));
                    curl(&[ask])
                });
            })
    }

    fn put_parts(&self, key: &str, from: &Path, upload: &str) -> Result {
        let work = Temporary::new()?;
        let part = work.0.join("part");
        let mut file = File::open(from).map_err(|e| at(from, e))?;
        let mut all = String::from("<CompleteMultipartUpload>");
        for n in 1.. {
            let mut content = Vec::new();
            let read = (&mut file).take(PART).read_to_end(&mut content);
            if read.map_err(|e| at(from, e))? == 0 {
                break;
            }
            write(&part, &content)?;
            let mut ask = self.ask(&format!("{key}?partNumber={n}&uploadId={upload}"))?;
            ask.push(("upload-file", text(&part)?));
            ask.push((
                "header",
                format!("x-amz-content-sha256: {}", sha256(&part)?),
            ));
            ask.push(("dump-header", "-".into()));
            let (code, said) = curl(&[ask])?;
            // The store's name for the part. Of several answers, the last.
            let tag = said.lines().rev().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("etag").then(|| value.trim())
            });
            let Some(tag) = tag.filter(|_| code == "200") else {
                return Err(format!(
                    "part {n} of {key} wasn't taken: the store says {code}"
                ));
            };
            write!(
                all,
                "<Part><PartNumber>{n}</PartNumber><ETag>{tag}</ETag></Part>"
            )
            .expect("a String");
        }
        all += "</CompleteMultipartUpload>";
        write(&part, all.as_bytes())?;
        let mut ask = self.ask(&format!("{key}?uploadId={upload}"))?;
        ask.push(("request", "POST".into()));
        ask.push(("header", "Content-Type: application/xml".into()));
        ask.push(("data-binary", format!("@{}", text(&part)?)));
        let (code, said) = curl(&[ask])?;
        // It may say 200 first, and then what went wrong.
        if code == "200" && said.contains("<CompleteMultipartUploadResult") {
            return Ok(());
        }
        Err(format!("{key} wasn't put together: the store says {code}"))
    }

    /// Puts files that go together there at the same moment, as nearly as it can be had.
    pub fn put_together(&self, files: &[(String, &Path)], cache: &str) -> Result {
        let asks: Result<Vec<_>> = files
            .iter()
            .map(|(key, from)| self.ask_to_put(key, from, cache, &sha256(from)?))
            .collect();
        let (last, others) = curl(&asks?)?;
        let taken = |code: &str| code.is_empty() || code == "200";
        if taken(&last) && others.lines().all(taken) {
            return Ok(());
        }
        Err(format!(
            "the store didn't take {} and what goes with it: it says {} {last}",
            files[0].0,
            others.replace('\n', " ").trim()
        ))
    }

    fn ask_to_put(&self, key: &str, from: &Path, cache: &str, sum: &str) -> Result<Ask> {
        let mut ask = self.ask(key)?;
        ask.push(("upload-file", text(from)?));
        ask.push(("header", format!("Cache-Control: {cache}")));
        ask.push(("header", "Content-Type: application/octet-stream".into()));
        // It is part of what is signed, and the store compares it with what arrives.
        ask.push(("header", format!("x-amz-content-sha256: {sum}")));
        Ok(ask)
    }

    pub fn delete(&self, key: &str) -> Result {
        let mut ask = self.ask(key)?;
        ask.push(("request", "DELETE".into()));
        match curl(&[ask])?.0.as_str() {
            "200" | "204" => Ok(()),
            code => Err(format!("{key} wasn't deleted: the store says {code}")),
        }
    }

    /// Everything whose name starts so.
    pub fn all(&self, prefix: &str) -> Result<Vec<Object>> {
        let mut objects: Vec<Object> = Vec::new();
        loop {
            let after = objects.last().map_or("", |last| &last.key);
            let query = format!(
                "?list-type=2&prefix={}&start-after={}",
                escaped(prefix),
                escaped(after)
            );
            let (code, said) = curl(&[self.ask(&query)?])?;
            if code != "200" {
                return Err(format!("no list of {prefix}: the store says {code}"));
            }
            let before = objects.len();
            objects.extend(listed(&said));
            // A thousand at a time.
            if !goes_on(&said, objects.len() - before)? {
                return Ok(objects);
            }
        }
    }

    fn ask(&self, key: &str) -> Result<Ask> {
        let (path, query) = key.split_at(key.find('?').unwrap_or(key.len()));
        // Arch has versions such as 1:2.0+r3. What is signed is the escaped name, on both sides.
        let path: Vec<String> = path.split('/').map(escaped).collect();
        let address = match path.join("/") {
            path if path.is_empty() => format!("{}{query}", self.address),
            path => format!("{}/{path}{query}", self.address),
        };
        Ok(vec![
            ("url", address),
            ("user", self.who.clone()),
            ("aws-sigv4", "aws:amz:auto:s3".into()),
        ])
    }
}

fn text(path: &Path) -> Result<String> {
    let text = path.to_str().ok_or("a path isn't UTF-8")?;
    Ok(text.to_owned())
}

fn found(ask: Ask, key: &str) -> Result<bool> {
    match curl(&[ask])?.0.as_str() {
        "200" => Ok(true),
        "404" => Ok(false),
        code => Err(format!("{key} can't be had: the answer is {code}")),
    }
}

/// Asks curl, for all at once; what comes back is the last answer's number and, before it, the texts of answers that go
/// to no file, and the other numbers.
fn curl(asks: &[Ask]) -> Result<(String, String)> {
    let mut settings = String::from("parallel\nparallel-immediate\n");
    for (n, ask) in asks.iter().enumerate() {
        if n > 0 {
            settings += "next\n";
        }
        settings += "silent\nshow-error\nconnect-timeout = 30\nmax-time = 1800\nretry = 3\nretry-all-errors\n\
                     write-out = \"\\n%{http_code}\"\n";
        for (name, value) in ask {
            settings += &line(name, value)?;
        }
    }
    let said = run(&settings)?;
    let (text, code) = said.rsplit_once('\n').unwrap_or(("", &said));
    Ok((code.to_owned(), text.to_owned()))
}

/// Starts curl with these settings; what it prints.
fn run(settings: &str) -> Result<String> {
    // -q: whoever starts this may have settings of their own.
    let output = output_with(
        tool("curl").args(["-q", "--config", "-"]),
        settings.as_bytes(),
    )?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr);
        return Err(format!("curl: {}", why.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A line of curl's settings.
fn line(name: &str, value: &str) -> Result<String> {
    if value.contains(['\n', '\r', '\0']) {
        // Not which value: it may be the secret.
        return Err(format!(
            "the value for curl's {name} has a line break in it"
        ));
    }
    if value.is_empty() {
        // One that is only switched on.
        return Ok(format!("{name}\n"));
    }
    let value = value.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("{name} = \"{value}\"\n"))
}

/// For an address's query.
fn escaped(text: &str) -> String {
    let mut escaped = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            escaped.push(byte.into());
        } else {
            escaped += &format!("%{byte:02X}");
        }
    }
    escaped
}

/// What stands between these two for the first time.
fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    Some(text.split_once(start)?.1.split_once(end)?.0)
}

/// Whether there is more after this answer of S3's, which has `files`. What is deleted goes by such lists, so half of one
/// never passes for all of it.
fn goes_on(answer: &str, files: usize) -> Result<bool> {
    match answer.contains("<IsTruncated>true<") {
        true if files == 0 => Err("the store breaks off its list of files".into()),
        more => Ok(more),
    }
}

/// The files in S3's answer. Their names are ours, so nothing in them is escaped.
fn listed(answer: &str) -> Vec<Object> {
    let of = |part: &str, tag: &str| {
        between(part, &format!("<{tag}>"), &format!("</{tag}>")).map(str::to_owned)
    };
    let parts = answer.split("<Contents>").skip(1);
    parts
        .filter_map(|part| {
            Some(Object {
                key: of(part, "Key")?,
                time: of(part, "LastModified")?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_stays_one_line_of_curls_settings() {
        assert_eq!(
            line("user", r#"a"b\c"#).unwrap(),
            "user = \"a\\\"b\\\\c\"\n"
        );
        let refused = line("user", "secret\nurl = x").unwrap_err();
        assert!(!refused.contains("secret"));
    }

    #[test]
    fn the_stores_list_is_read() {
        let answer = "<ListBucketResult><IsTruncated>false</IsTruncated>\
            <Contents><Key>x86_64/a.sig</Key><Size>1</Size><LastModified>2026-12-25T10:00:00.000Z</LastModified></Contents>\
            <Contents><LastModified>2026-12-26T10:00:00.000Z</LastModified><Key>x86_64/b</Key></Contents></ListBucketResult>";
        let objects = listed(answer);
        assert_eq!(objects.len(), 2);
        assert_eq!(objects[0].key, "x86_64/a.sig");
        assert_eq!(objects[1].time, "2026-12-26T10:00:00.000Z");
        assert_eq!(listed("<ListBucketResult/>"), []);
        assert_eq!(escaped("lists/a b"), "lists%2Fa%20b");
        assert_eq!(goes_on(answer, 2), Ok(false));
        let more = "<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>";
        assert_eq!(goes_on(more, 1000), Ok(true));
        assert!(goes_on(more, 0).is_err());
    }
}
