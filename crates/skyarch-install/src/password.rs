//! Passwords: read from the window's pipe, hashed as `passwd` does (yescrypt, libxcrypt).

// libxcrypt is a C library: the calls below, and nothing else.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
use std::io::Read;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::value::RawValue;
use zeroize::Zeroizing;

/// What the window sends through the pipe: `{"password": "…", "passphrase": "…"}`.
pub struct Secrets {
    pub password: Zeroizing<String>,
    /// For the encrypted disk.
    pub passphrase: Zeroizing<String>,
}

/// Far more than two passwords need.
const LONGEST: usize = 8 * 1024;

/// Reads the pipe to its end, for at most `patience`: a window that forgets to close its end
/// must not hold up the service.
pub fn read(pipe: OwnedFd, patience: Duration) -> Result<Secrets, String> {
    use rustix::event::{PollFd, PollFlags, poll};
    let until = Instant::now() + patience;
    let mut file = std::fs::File::from(pipe);
    let mut bytes = Zeroizing::new(Vec::with_capacity(LONGEST));
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let timeout = left.try_into().map_err(|_| "a bad timeout")?;
        let mut fds = [PollFd::new(&file, PollFlags::IN)];
        let ready = poll(&mut fds, Some(&timeout)).map_err(|e| format!("reading them: {e}"))?;
        if ready == 0 {
            return Err("the passwords didn't arrive".into());
        }
        let mut part = Zeroizing::new([0; 1024]);
        let n = file
            .read(&mut part[..])
            .map_err(|e| format!("reading them: {e}"))?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > LONGEST {
            return Err("the passwords are too long".into());
        }
        bytes.extend_from_slice(&part[..n]);
    }
    parse(&bytes).ok_or_else(|| "the passwords aren't as expected".into())
}

/// Reads the JSON without leaving a copy: serde_json puts a string together in a buffer of its own when
/// there is an escape in it (a quotation mark), and doesn't wipe that. So it only finds the strings here.
fn parse(json: &[u8]) -> Option<Secrets> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Raw<'a> {
        #[serde(borrow)]
        password: &'a RawValue,
        #[serde(borrow)]
        passphrase: Option<&'a RawValue>,
    }
    let raw: Raw = serde_json::from_slice(json).ok()?;
    Some(Secrets {
        password: unescape(raw.password.get())?,
        passphrase: match raw.passphrase {
            Some(passphrase) => unescape(passphrase.get())?,
            None => Zeroizing::default(),
        },
    })
}

/// The four hex digits after \u.
fn unit(rest: &mut &str) -> Option<u16> {
    let (digits, after) = rest.split_at_checked(4)?;
    *rest = after;
    u16::from_str_radix(digits, 16).ok()
}

/// The text of a JSON string, in a buffer that never has to grow.
fn unescape(json: &str) -> Option<Zeroizing<String>> {
    let quoted = json.strip_prefix('"')?.strip_suffix('"')?;
    // It never gets longer: the shortest escape, \n, is two bytes for one, and \uXXXX six for three.
    let mut text = Zeroizing::new(String::with_capacity(quoted.len()));
    let mut rest = quoted;
    while let Some(at) = rest.find('\\') {
        text.push_str(&rest[..at]);
        let escape = *rest.as_bytes().get(at + 1)?;
        rest = rest.get(at + 2..)?;
        let c = match escape {
            b'"' | b'\\' | b'/' => char::from(escape),
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => match unit(&mut rest)? {
                // A character beyond the first 65536 is two of them.
                high @ 0xd800..=0xdbff => {
                    rest = rest.strip_prefix("\\u")?;
                    char::decode_utf16([high, unit(&mut rest)?]).next()?.ok()?
                }
                unit => char::from_u32(unit.into())?,
            },
            _ => return None,
        };
        text.push(c);
    }
    text.push_str(rest);
    Some(text)
}

#[link(name = "crypt")]
unsafe extern "C" {
    fn crypt_gensalt_ra(
        prefix: *const c_char,
        count: c_ulong,
        random: *const c_char,
        random_len: c_int,
    ) -> *mut c_char;
    fn crypt_ra(
        phrase: *const c_char,
        setting: *const c_char,
        data: *mut *mut c_void,
        size: *mut c_int,
    ) -> *mut c_char;
}

/// The password as `/etc/shadow` keeps it.
pub fn hash(password: &str) -> Result<Zeroizing<String>, String> {
    if password.contains('\0') {
        return Err("it has a NUL in it".into());
    }
    let phrase = Zeroizing::new([password.as_bytes(), &[0]].concat());
    // SAFETY: the prefix is a C string; without random bytes libxcrypt takes the kernel's. The
    // answer is NULL or a C string from malloc, ours to free.
    let setting = unsafe { crypt_gensalt_ra(c"$y$".as_ptr(), 0, std::ptr::null(), 0) };
    if setting.is_null() {
        return Err("libxcrypt has no yescrypt".into());
    }
    let mut data: *mut c_void = std::ptr::null_mut();
    let mut size: c_int = 0;
    // SAFETY: both strings end in their only NUL and outlive the call. `data` and `size` start as crypt(3)
    // asks (NULL and 0), and it allocates what it needs. The answer is NULL or points into `data`,
    // so it is copied before `data` is wiped and freed.
    let hash = unsafe {
        let hash = crypt_ra(phrase.as_ptr().cast(), setting, &mut data, &mut size);
        let hash = (!hash.is_null()).then(|| CStr::from_ptr(hash).to_string_lossy().into_owned());
        if !data.is_null() {
            libc::explicit_bzero(data, usize::try_from(size).unwrap_or(0));
            libc::free(data);
        }
        libc::free(setting.cast());
        hash
    };
    // A failure can also be a string that starts with "*".
    hash.map(Zeroizing::new)
        .filter(|hash| hash.starts_with("$y$"))
        .ok_or_else(|| "libxcrypt couldn't hash it".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::io::Write;

    #[test]
    fn a_hash_checks_against_its_password_only() {
        let hashed = hash("correct horse").unwrap();
        let again = |password: &str| {
            let phrase = CString::new(password).unwrap();
            let setting = CString::new(hashed.as_str()).unwrap();
            let (mut data, mut size) = (std::ptr::null_mut(), 0);
            // SAFETY: as in hash().
            unsafe {
                let out = crypt_ra(phrase.as_ptr(), setting.as_ptr(), &mut data, &mut size);
                let out = CStr::from_ptr(out).to_string_lossy().into_owned();
                libc::free(data);
                out
            }
        };
        assert_eq!(again("correct horse"), *hashed);
        assert_ne!(again("correct hors"), *hashed);
        assert_ne!(hash("correct horse").unwrap(), hashed, "salted");
    }

    fn send(content: &[u8]) -> Result<Secrets, String> {
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(content).unwrap();
        drop(writer);
        read(reader.into(), Duration::from_secs(5))
    }

    #[test]
    fn the_pipe_gives_both_or_a_message_without_them() {
        let secrets = send(br#"{"password": "a \" b", "passphrase": "c"}"#).unwrap();
        assert_eq!(*secrets.password, "a \" b");
        assert_eq!(*secrets.passphrase, "c");
        assert_eq!(*send(br#"{"password": "a"}"#).unwrap().passphrase, "");
        let error = send(br#"{"password": hunter2}"#).err().unwrap();
        assert!(!error.contains("hunter2"));
        assert!(send(&vec![b' '; LONGEST + 1]).is_err());
    }

    /// Against serde_json's own reading, for every kind of escape.
    #[test]
    fn strings_are_read_as_json_means_them() {
        for text in [
            "",
            "plain",
            "a \" b \\ c / d",
            "\u{1}\u{8}\u{c}\n\r\t\u{7f}",
            "\u{e4}\u{df}\u{20ac}\u{1f511}",
            "\\u0041",
        ] {
            let json = serde_json::to_string(text).unwrap();
            let read = unescape(&json).unwrap();
            assert_eq!(*read, text);
            assert!(read.capacity() <= json.len(), "it never grew");
        }
        for (json, text) in [
            (r#""\u0041\u00e4\/""#, "A\u{e4}/"),
            (r#""\ud83d\udd11!""#, "\u{1f511}!"),
        ] {
            assert_eq!(*unescape(json).unwrap(), text);
            assert_eq!(serde_json::from_str::<String>(json).unwrap(), text);
        }
        for bad in [
            "1",
            "\"",
            "null",
            r#""\ud83d""#,
            r#""\ud83dx""#,
            r#""\ud83d\u0041""#,
            r#""\u00""#,
            r#""\x""#,
            r#""\""#,
        ] {
            assert!(unescape(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_pipe_left_open_isnt_waited_for_forever() {
        let (reader, _writer) = std::io::pipe().unwrap();
        assert!(read(reader.into(), Duration::from_millis(20)).is_err());
    }
}
