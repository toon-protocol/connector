//! Reading a secret key from the file a config names (ADR 0009, ADR 0012).
//!
//! The config holds a key only as a location -- a `key_file` path -- and this
//! crate is the one that reads, holds and uses key material
//! (`docs/architecture/coding-standards.md`). So the file is read here, for
//! every key the node has: `[signer]`, each `[settlement.<chain>.key]` and
//! `[claim_store] key_file` (issue #1757). A key file holds 32 bytes, either
//! raw or as 64 hex characters (surrounding whitespace ignored): both are
//! legitimate ways to hand-author or generate one.

use std::path::Path;

use thiserror::Error;

use crate::IcCallerKey;

/// Why a key file gave no key. The path is the caller's to name: it knows
/// which setting pointed here.
#[derive(Debug, Error)]
pub enum KeyFileError {
    /// The file could not be read.
    #[error("it could not be read: {0}")]
    Unreadable(#[from] std::io::Error),
    /// The file holds neither 32 raw bytes nor 64 hex characters.
    #[error("it holds neither 32 raw bytes nor 64 hex characters")]
    NotASecret,
    /// The 32 bytes are not a key of the kind asked for (zero, or not below
    /// the curve's order).
    #[error("its 32 bytes are not a valid secp256k1 secret key")]
    NotAKey,
}

/// The 32-byte secret the key file at `path` holds.
///
/// # Errors
///
/// [`KeyFileError::Unreadable`] when the file cannot be read, and
/// [`KeyFileError::NotASecret`] when it holds neither shape.
pub fn read_secret_key_file(path: &Path) -> Result<[u8; 32], KeyFileError> {
    let bytes = std::fs::read(path)?;
    decode_secret_key(&bytes).ok_or(KeyFileError::NotASecret)
}

impl IcCallerKey {
    /// The caller key whose secret the key file at `path` holds (issue
    /// #1757): read here, so the secret never leaves this crate.
    ///
    /// # Errors
    ///
    /// As [`read_secret_key_file`], and [`KeyFileError::NotAKey`] for 32
    /// bytes that are no secp256k1 secret.
    pub fn from_key_file(path: &Path) -> Result<IcCallerKey, KeyFileError> {
        let secret = read_secret_key_file(path)?;
        IcCallerKey::from_secret_bytes(secret).map_err(|_| KeyFileError::NotAKey)
    }
}

fn decode_secret_key(bytes: &[u8]) -> Option<[u8; 32]> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        let trimmed = text.trim();
        if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            let mut out = [0u8; 32];
            for (i, byte) in out.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16).ok()?;
            }
            return Some(out);
        }
    }
    <[u8; 32]>::try_from(bytes).ok()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn file(bytes: &[u8]) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().expect("a temp file");
        file.write_all(bytes).expect("write");
        file
    }

    #[test]
    fn a_key_file_holds_32_raw_bytes_or_64_hex_characters() {
        let raw = file(&[0x07; 32]);
        assert_eq!(read_secret_key_file(raw.path()).unwrap(), [0x07; 32]);
        let hex = file(format!("  {}\n", "0a".repeat(32)).as_bytes());
        assert_eq!(read_secret_key_file(hex.path()).unwrap(), [0x0a; 32]);
    }

    #[test]
    fn a_key_file_of_any_other_shape_is_not_a_secret() {
        for bytes in [
            &b""[..],
            &[0x07; 31],
            &[0x07; 33],
            "zz".repeat(32).as_bytes(),
        ] {
            assert!(matches!(
                read_secret_key_file(file(bytes).path()),
                Err(KeyFileError::NotASecret)
            ));
        }
    }

    #[test]
    fn a_missing_key_file_is_unreadable() {
        assert!(matches!(
            read_secret_key_file(Path::new("/nonexistent/key")),
            Err(KeyFileError::Unreadable(_))
        ));
    }

    #[test]
    fn a_caller_key_is_read_from_its_file_and_zero_is_no_key() {
        assert!(IcCallerKey::from_key_file(file(&[0x09; 32]).path()).is_ok());
        assert!(matches!(
            IcCallerKey::from_key_file(file(&[0x00; 32]).path()),
            Err(KeyFileError::NotAKey)
        ));
    }
}
