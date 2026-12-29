//! Signing with the key for it, and checking signatures by the key that the package skyarch-keyring brings to every
//! computer. gpg runs in folders of its own: the keys of whoever starts this are never touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Result, Temporary, at, output_with, printed, read, said, setting, time, tool, write};

/// From here on a release says that the key has to be renewed: computers need the new one before the old one ends.
const RENEW_DAYS: i64 = 120;

/// The public key, to check with.
#[derive(Debug)]
pub struct Keyring {
    home: Home,
    /// The main key's fingerprint.
    main: String,
}

/// The signing key.
#[derive(Debug)]
pub struct Signer {
    home: Home,
    /// The part of it that signs, by its fingerprint.
    part: String,
}

/// A folder of gpg's.
#[derive(Debug)]
struct Home(Temporary);

impl Home {
    fn new() -> Result<Self> {
        Temporary::new().map(Self)
    }

    fn gpg(&self) -> Command {
        let mut gpg = tool("gpg");
        gpg.args(["--batch", "--no-tty", "--homedir"])
            .arg(&self.0.0);
        gpg
    }

    fn import(&self, key: &[u8], what: &str) -> Result {
        if output_with(self.gpg().arg("--import"), key)?
            .status
            .success()
        {
            return Ok(());
        }
        // What gpg says isn't repeated, as it is about a secret.
        Err(format!("gpg doesn't take {what} as a key"))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // Its agent, which would stay.
        let _ = tool("gpgconf")
            .arg("--homedir")
            .arg(&self.0.0)
            .args(["--kill", "all"])
            .output();
    }
}

impl Keyring {
    pub fn open() -> Result<Self> {
        let folder = setting("SKYARCH_KEYRING")
            .map_or_else(|_| "packaging/arch/skyarch-keyring".into(), PathBuf::from);
        let key = folder.join("skyarch.gpg");
        if !key.is_file() {
            return Err(format!(
                "{} isn't there: dev/release/make-key.sh makes the key, once",
                key.display()
            ));
        }
        let trusted = folder.join("skyarch-trusted");
        let trusted = fs::read_to_string(&trusted).map_err(|e| at(&trusted, e))?;
        let main = trusted.split(':').next().unwrap_or_default().to_owned();
        if main.len() < 40 {
            return Err("skyarch-trusted names no key".into());
        }
        let home = Home::new()?;
        home.import(&read(&key)?, "skyarch.gpg")?;
        Ok(Self { home, main })
    }

    /// Whether `signature` is ours, for `file`. As for pacman, one from before the key ended stays good, and one of a
    /// key that was revoked doesn't.
    pub fn check(&self, file: &Path, signature: &Path) -> Result {
        let mut gpg = self.home.gpg();
        gpg.args(["--status-fd", "1", "--verify"])
            .arg(signature)
            .arg(file);
        let said = output_with(&mut gpg, b"")?;
        if good(&String::from_utf8_lossy(&said.stdout), &self.main) {
            Ok(())
        } else {
            Err(format!("{}: the signature isn't ours", file.display()))
        }
    }

    /// Says so when the key that signs ends soon.
    pub fn warn_of_end(&self, signer: &Signer) -> Result {
        let keys = said(
            self.home
                .gpg()
                .args(["--with-colons", "--list-keys", &self.main]),
        )?;
        let Some(end) = end_of(&keys, &signer.part) else {
            return Err("the signing key isn't a part of the one in skyarch-keyring".into());
        };
        let now: i64 = time("now", "%s")?.parse().unwrap_or_default();
        let days = (end - now) / 86400;
        if end > 0 && days < RENEW_DAYS {
            // GitHub shows a line like this on the run's page.
            println!("::warning::The signing key ends in {days} days: renew it (docs/release.md)");
        }
        Ok(())
    }
}

/// Whom Arch trusts, as pacman's own folder of keys has it (dev/release/upstream-keys.sh makes one).
#[derive(Debug)]
pub struct Upstream(PathBuf);

impl Upstream {
    pub fn open() -> Result<Self> {
        let folder = PathBuf::from(setting("SKYARCH_UPSTREAM_KEYS")?);
        if folder.join("trustdb.gpg").is_file() {
            Ok(Self(folder))
        } else {
            Err(format!(
                "{} has no keys: dev/release/upstream-keys.sh makes them",
                folder.display()
            ))
        }
    }

    /// Whether pacman would take this signature for `file`.
    pub fn check(&self, file: &Path, signature: &Path) -> Result<bool> {
        let mut gpg = tool("gpg");
        gpg.args(["--batch", "--no-tty", "--no-auto-check-trustdb"])
            .args(["--no-auto-key-retrieve", "--homedir"])
            .arg(&self.0)
            .args(["--status-fd", "1", "--verify"])
            .arg(signature)
            .arg(file);
        let said = output_with(&mut gpg, b"")?;
        Ok(trusted(&String::from_utf8_lossy(&said.stdout)))
    }
}

impl Signer {
    /// The key from the environment.
    pub fn open() -> Result<Self> {
        let key = setting("SKYARCH_SIGNING_KEY")?;
        let home = Home::new()?;
        home.import(key.as_bytes(), "SKYARCH_SIGNING_KEY")?;
        let keys = said(home.gpg().args(["--with-colons", "--list-secret-keys"]))?;
        let part = signing_part(&keys)
            .ok_or("SKYARCH_SIGNING_KEY has no part that can sign now: did it end?")?;
        Ok(Self { home, part })
    }

    /// Signs `file`, and writes that to `signature`: the packages' folder is only to be read.
    pub fn sign(&self, file: &Path, signature: &Path) -> Result {
        let signed = printed(
            self.home
                .gpg()
                .args(["--output", "-", "--detach-sign", "--local-user"])
                // The very part, and not whichever gpg finds best.
                .arg(format!("{}!", self.part))
                .arg(file),
        )?;
        write(signature, &signed)
    }
}

pub fn signature_of(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".sig");
    name.into()
}

/// Whether gpg found a signature of the main key `main`, or of a part of it, good.
fn good(status: &str, main: &str) -> bool {
    let said = |what: &str| {
        let mut lines = status
            .lines()
            .filter_map(|line| line.strip_prefix("[GNUPG:] "));
        lines.find_map(|line| {
            line.strip_prefix(what)?
                .strip_prefix(' ')
                .map(str::to_owned)
        })
    };
    let ours = said("VALIDSIG").is_some_and(|line| line.split(' ').next_back() == Some(main));
    let one = status.matches("[GNUPG:] NEWSIG").count() == 1;
    let fine = said("GOODSIG").is_some() || said("EXPKEYSIG").is_some();
    ours && one && fine && said("BADSIG").is_none() && said("REVKEYSIG").is_none()
}

/// Whether gpg found one signature, and that good and of somebody who is trusted. As for pacman, a key that has ended since
/// then does no harm, and one that was revoked does.
fn trusted(status: &str) -> bool {
    let said = |what: &str| {
        let mut lines = status
            .lines()
            .filter_map(|line| line.strip_prefix("[GNUPG:] "));
        lines.any(|line| line.split(' ').next() == Some(what))
    };
    status.matches("[GNUPG:] NEWSIG").count() == 1
        && (said("GOODSIG") || said("EXPKEYSIG"))
        && said("VALIDSIG")
        && (said("TRUST_FULLY") || said("TRUST_ULTIMATE"))
        && !said("BADSIG")
        && !said("ERRSIG")
        && !said("REVKEYSIG")
}

/// The records of keys in gpg's list, each with its fingerprint.
fn records(keys: &str) -> Vec<(Vec<&str>, &str)> {
    let mut found = Vec::new();
    let mut last = None;
    for line in keys.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        match fields[0] {
            "pub" | "sec" | "sub" | "ssb" => last = Some(fields),
            "fpr" => {
                if let Some(record) = last.take() {
                    found.push((record, fields.get(9).copied().unwrap_or_default()));
                }
            }
            _ => {}
        }
    }
    found
}

/// The part that can sign, whose secret is there and which hasn't ended or been revoked; the newest.
fn signing_part(keys: &str) -> Option<String> {
    let field = |record: &[&str], n: usize| record.get(n).copied().unwrap_or_default().to_owned();
    records(keys)
        .into_iter()
        .filter(|(record, _)| {
            field(record, 0) == "ssb"
                && !["e", "r", "i", "d"].contains(&field(record, 1).as_str())
                && field(record, 11).contains('s')
                && field(record, 14) != "#"
        })
        .max_by_key(|(record, _)| field(record, 5).parse::<i64>().unwrap_or_default())
        .map(|(_, fingerprint)| fingerprint.to_owned())
}

/// When a part of a key ends, in seconds; 0 if never.
fn end_of(keys: &str, part: &str) -> Option<i64> {
    records(keys)
        .into_iter()
        .find(|(_, fingerprint)| *fingerprint == part)
        .map(|(record, _)| record.get(6).and_then(|end| end.parse().ok()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_is_ours_only_by_our_main_key() {
        let status = |line: &str, main: &str| {
            format!(
                "[GNUPG:] NEWSIG\n[GNUPG:] {line} 12 skyarch\n[GNUPG:] VALIDSIG 34 2026-12-25 1 0 4 0 22 8 00 {main}\n"
            )
        };
        assert!(good(&status("GOODSIG", "AB"), "AB"));
        assert!(good(&status("EXPKEYSIG", "AB"), "AB"));
        assert!(!good(&status("REVKEYSIG", "AB"), "AB"));
        assert!(!good(&status("GOODSIG", "CD"), "AB"));
        assert!(!good("[GNUPG:] NEWSIG\n[GNUPG:] BADSIG 12 skyarch\n", "AB"));
        assert!(!good("", ""));
        // A second one beside it isn't looked at, so it isn't taken.
        assert!(!good(&status("GOODSIG", "AB").repeat(2), "AB"));
    }

    #[test]
    fn arch_is_trusted_as_pacman_does_it() {
        let status = |first: &str, trust: &str| {
            format!(
                "[GNUPG:] NEWSIG\n[GNUPG:] {first} 12 Somebody\n[GNUPG:] VALIDSIG 34 2026-12-25\n[GNUPG:] {trust} 0 pgp\n"
            )
        };
        assert!(trusted(&status("GOODSIG", "TRUST_FULLY")));
        assert!(trusted(&status("EXPKEYSIG", "TRUST_FULLY")));
        // Of a key that nobody vouches for, or of too few.
        assert!(!trusted(&status("GOODSIG", "TRUST_UNDEFINED")));
        assert!(!trusted(&status("GOODSIG", "TRUST_MARGINAL")));
        assert!(!trusted(&status("REVKEYSIG", "TRUST_FULLY")));
        assert!(!trusted(&status("BADSIG", "TRUST_FULLY")));
        assert!(!trusted(&status("GOODSIG", "TRUST_FULLY").repeat(2)));
        assert!(!trusted(""));
    }

    #[test]
    fn the_newest_part_with_a_secret_signs() {
        let keys = "\
sec:u:255:22:AA:100:::u:::cSC:::#::ed25519:::0:
fpr:::::::::MAIN:
ssb:e:255:22:BB:100:200:::::s:::+::ed25519::
fpr:::::::::ENDED:
ssb:u:255:22:CC:300:900:::::s:::+::ed25519::
fpr:::::::::OLD:
ssb:u:255:22:DD:400:1000:::::s:::+::ed25519::
fpr:::::::::NEW:
ssb:u:255:22:EE:500:1000:::::s:::#::ed25519::
fpr:::::::::ELSEWHERE:
ssb:u:255:18:FF:600::::::e:::+::cv25519::
fpr:::::::::ENCRYPTS:
";
        assert_eq!(signing_part(keys).as_deref(), Some("NEW"));
        assert_eq!(end_of(keys, "OLD"), Some(900));
        assert_eq!(end_of(keys, "ENCRYPTS"), Some(0));
        assert_eq!(end_of(keys, "NOBODY"), None);
        assert_eq!(signing_part(""), None);
    }
}
