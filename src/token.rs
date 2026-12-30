//! The token that clients must show.

use std::path::{Path, PathBuf};

const MIN_BYTES: usize = 16;
const MAX_BYTES: usize = 1024;

/// Where the token is found. The settings name the source, never the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSource {
    Environment(String),
    File(PathBuf),
}

/// The token. It cannot be printed.
pub struct Token(Vec<u8>);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(hidden)")
    }
}

impl Token {
    /// Refuses a token that is too short to be a secret, or that could not be
    /// typed into a JSON message as it is.
    pub fn new(text: &str) -> Result<Self, String> {
        if !(MIN_BYTES..=MAX_BYTES).contains(&text.len()) {
            return Err(format!(
                "the token must be {MIN_BYTES} to {MAX_BYTES} bytes long"
            ));
        }
        if text.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("the token must not contain spaces or control characters".to_string());
        }
        Ok(Self(text.as_bytes().to_vec()))
    }

    /// Read the token. No message contains any part of it.
    pub fn load(source: &TokenSource) -> Result<Self, String> {
        match source {
            TokenSource::Environment(name) => match std::env::var(name) {
                Ok(text) => {
                    Self::new(&text).map_err(|e| format!("environment variable {name}: {e}"))
                }
                Err(std::env::VarError::NotPresent) => Err(format!(
                    "there is no token: environment variable {name} is not set"
                )),
                Err(_) => Err(format!("environment variable {name} is not UTF-8")),
            },
            TokenSource::File(path) => Self::from_file(path),
        }
    }

    fn from_file(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("there is no token: cannot read {shown}: {e}"))?;
        let text = text.trim_start_matches('\u{feff}').trim_end();
        Self::new(text).map_err(|e| format!("token file {shown}: {e}"))
    }

    /// Compare in a time that depends on the lengths only, not on where the
    /// first difference is.
    pub fn matches(&self, given: &str) -> bool {
        let given = given.as_bytes();
        let mut different = u8::from(given.len() != self.0.len());
        for (at, &wanted) in self.0.iter().enumerate() {
            // Without an own byte to compare, compare something.
            let byte = given.get(at).copied().unwrap_or(0);
            different |= std::hint::black_box(wanted ^ byte);
        }
        std::hint::black_box(different) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "0123456789abcdef";

    #[test]
    fn c3_the_whole_token_must_match() {
        let token = Token::new(TEXT).unwrap();
        assert!(token.matches(TEXT));
        for wrong in [
            "",
            "0123456789abcde",
            "0123456789abcdef0",
            "x123456789abcdef",
            "0123456789abcdex",
        ] {
            assert!(!token.matches(wrong), "{wrong}");
        }
        // A missing byte is not the same as a zero byte.
        let zero = Token(vec![b'a', 0]);
        assert!(!zero.matches("a"));
    }

    #[test]
    fn c3_the_token_is_never_shown() {
        let token = Token::new(TEXT).unwrap();
        assert_eq!(format!("{token:?}"), "Token(hidden)");
        let error = Token::new("short-secret").unwrap_err();
        assert!(!error.contains("short-secret"));
    }

    #[test]
    fn c3_weak_tokens_are_refused() {
        assert!(Token::new("").is_err());
        assert!(Token::new("0123456789abcde").is_err());
        assert!(Token::new("0123456789 abcdef").is_err());
        assert!(Token::new(&"x".repeat(1025)).is_err());
    }
}
