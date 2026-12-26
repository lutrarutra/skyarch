//! What must not stay in memory: a password on its way from the field to greetd.

use gtk::prelude::*;
use zeroize::{Zeroize as _, Zeroizing};

/// Overwritten with zeros when it is dropped.
pub struct Secret(Zeroizing<Vec<u8>>);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

impl Secret {
    pub fn new(text: &str) -> Secret {
        Secret(Zeroizing::new(text.as_bytes().to_vec()))
    }

    /// What is in the field, which keeps it for another try.
    pub fn copy(entry: &gtk::PasswordEntry) -> Secret {
        let mut text = entry.text();
        let secret = Secret::new(&text);
        wipe(&mut text);
        secret
    }

    pub fn as_str(&self) -> &str {
        // It was made of text.
        std::str::from_utf8(&self.0).unwrap_or_default()
    }

    /// Takes what is in the field, and empties it. The field's own buffer is GTK's for passwords, which
    /// keeps them out of the swap and overwrites them.
    pub fn take(entry: &gtk::PasswordEntry) -> Secret {
        let secret = Secret::copy(entry);
        entry.set_text("");
        secret
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `{"type":"post_auth_message_response","response":"…"}`, in memory that is overwritten as well.
    pub fn answer(&self) -> Zeroizing<Vec<u8>> {
        const BEFORE: &[u8] = br#"{"type":"post_auth_message_response","response":""#;
        const AFTER: &[u8] = br#""}"#;
        // At once as much as it can take: a vector that grows leaves its old memory as it was.
        let most = BEFORE.len() + self.0.len() * 6 + AFTER.len();
        let mut json = Zeroizing::new(Vec::with_capacity(most));
        json.extend_from_slice(BEFORE);
        for &byte in self.0.iter() {
            match byte {
                b'"' | b'\\' => json.extend_from_slice(&[b'\\', byte]),
                0..0x20 => {
                    let digit = |n: u8| b"0123456789abcdef"[usize::from(n)];
                    json.extend_from_slice(&[
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        digit(byte >> 4),
                        digit(byte & 15),
                    ]);
                }
                _ => json.push(byte),
            }
        }
        json.extend_from_slice(AFTER);
        json
    }
}

/// Overwrites GTK's copy of the text, which GLib would only free.
#[allow(unsafe_code)]
fn wipe(text: &mut gtk::glib::GString) {
    let (start, length) = (text.as_ptr().cast_mut(), text.len());
    // SAFETY: the string is ours alone (`&mut`) and `length` long, and zeros are text as well.
    unsafe { std::slice::from_raw_parts_mut(start.cast::<u8>(), length) }.zeroize();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_json_whatever_the_password() {
        for password in [
            "",
            "plain",
            "\"quoted\\\"",
            "tab\t new\n \u{1} \u{1f}",
            "Grüße 🌙",
            "\u{7f}",
        ] {
            let secret = Secret::new(password);
            let json = secret.answer();
            let read: serde_json::Value = serde_json::from_slice(&json).unwrap();
            assert_eq!(read["type"], "post_auth_message_response");
            assert_eq!(read["response"], password);
        }
    }

    #[test]
    fn the_answer_never_moves() {
        let secret = Secret::new(&"\u{1}".repeat(500));
        let json = secret.answer();
        assert!(json.capacity() >= json.len());
        assert_eq!(json.len(), 50 + 3000 + 2 - 1);
    }

    #[test]
    fn it_isnt_written_anywhere_by_accident() {
        assert_eq!(format!("{:?}", Secret::new("hidden")), "Secret");
    }

    #[test]
    fn gtks_copy_is_overwritten() {
        let mut text = gtk::glib::GString::from("a password that is long enough");
        wipe(&mut text);
        assert!(text.as_bytes().iter().all(|&byte| byte == 0));
    }
}
