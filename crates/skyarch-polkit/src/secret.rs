//! What the person typed to authenticate.

use std::fmt;

use zeroize::Zeroizing;

/// The longest answer PAM takes (`PAM_MAX_RESP_SIZE`, 512, holds its line's end and a zero too).
/// The helper would read the rest of a longer one as its next answer.
const LONGEST: usize = 510;

/// A password, or another answer for PAM. It is never printed, and cleared from memory when it is
/// dropped.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    /// `None` when PAM can't be given it: it is too long, or has a character that ends a line.
    pub fn new(text: String) -> Option<Secret> {
        let text = Zeroizing::new(text);
        if text.len() > LONGEST || text.contains(['\n', '\r', '\0']) {
            return None;
        }
        // With its line's end in one piece from the start: a buffer that grows leaves a copy behind.
        let mut line = Zeroizing::new(Vec::with_capacity(LONGEST + 1));
        line.extend_from_slice(text.as_bytes());
        line.push(b'\n');
        Some(Secret(line))
    }

    pub fn is_empty(&self) -> bool {
        self.0.len() == 1
    }

    /// The line that answers the helper.
    pub(crate) fn line(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_doesnt_print_what_it_holds() {
        let secret = Secret::new("hunter2".into()).unwrap();
        assert_eq!(format!("{secret:?}"), "Secret");
        assert_eq!(secret.line(), b"hunter2\n");
        assert!(!secret.is_empty());
        assert!(Secret::new(String::new()).unwrap().is_empty());
    }

    #[test]
    fn one_that_would_be_read_as_two_answers_isnt_taken() {
        assert!(Secret::new("a\nb".into()).is_none());
        assert!(Secret::new("a\0b".into()).is_none());
        assert!(Secret::new("x".repeat(LONGEST)).is_some());
        assert!(Secret::new("x".repeat(LONGEST + 1)).is_none());
    }
}
