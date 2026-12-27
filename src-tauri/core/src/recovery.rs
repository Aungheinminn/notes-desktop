//! The recovery key, and the key file it locks in Google Drive, in the Android app's format (RecoveryKey.kt).

use pbkdf2::pbkdf2_hmac;
use rand::Rng;
use serde_json::{json, Value};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::store::{Error, Result};
use crate::vault::{aes_open_with, aes_seal_with, decode, encode, key_id_of, random, Key};

pub(crate) const KEY_FILE_NAME: &str = "vault-key.json";
/// Format 1, from test builds of the Android app, didn't bind the public key and can't be trusted.
const FORMAT: i64 = 2;
const KDF: &str = "PBKDF2WithHmacSHA256";
const ITERATIONS: u32 = 100_000;
/// Letters that read like digits are left out, and typed ones are taken as those digits.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const LENGTH: usize = 24;

/// Random rather than chosen, because the file it locks sits in Google Drive where guesses can't be limited.
pub(crate) fn new_recovery_key() -> String {
    let mut bytes = [0u8; LENGTH];
    rand::rng().fill_bytes(&mut bytes);
    let code: Vec<char> = bytes.iter().map(|b| ALPHABET[usize::from(b % 32)] as char).collect();
    code.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

/// The code without dashes or spaces, in capitals, or None when it can't be a recovery key.
fn normalize(input: &str) -> Option<String> {
    let code: String = input
        .to_uppercase()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| match c {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    (code.len() == LENGTH && code.bytes().all(|b| ALPHABET.contains(&b))).then_some(code)
}

#[cfg(test)]
fn is_recovery_key(input: &str) -> bool {
    normalize(input).is_some()
}

fn stretch(code: &str, salt: &[u8], iterations: u32) -> Key {
    let mut key: Key = Zeroizing::new([0; 32]);
    pbkdf2_hmac::<Sha256>(code.as_bytes(), salt, iterations, &mut key[..]);
    key
}

/// `public_key` is bound into the encryption, so it can't be swapped without the private key failing to open.
pub(crate) fn create_key_file(public_key: &str, private_key: &[u8], code: &str) -> Result<String> {
    let code = normalize(code).ok_or(Error::KeyFile("not a recovery key"))?;
    let salt = random::<16>();
    let sealed = aes_seal_with(&stretch(&code, &salt, ITERATIONS), private_key, public_key.as_bytes())?;
    let file = json!({ "format": FORMAT, "publicKey": public_key, "kdf": KDF, "iterations": ITERATIONS, "salt": encode(&salt), "privateKey": encode(&sealed) });
    Ok(file.to_string())
}

pub(crate) struct KeyFile {
    pub public_key: String,
    salt: Vec<u8>,
    iterations: u32,
    sealed: Vec<u8>,
}

impl KeyFile {
    /// False for a file made by a test build before the public key was bound in, which reads as no file at all.
    pub fn is_current(text: &str) -> bool {
        serde_json::from_str::<Value>(text).ok().and_then(|o| o["format"].as_i64()).is_none_or(|format| format >= FORMAT)
    }

    pub fn parse(text: &str) -> Result<KeyFile> {
        let damaged = Error::KeyFile("it can't be read");
        let Ok(o) = serde_json::from_str::<Value>(text) else { return Err(damaged) };
        if o["format"].as_i64() != Some(FORMAT) || o["kdf"].as_str() != Some(KDF) {
            return Err(Error::KeyFile("it's from another version"));
        }
        let read = || {
            Some(KeyFile {
                public_key: o["publicKey"].as_str()?.into(),
                salt: decode(o["salt"].as_str()?).ok()?,
                iterations: o["iterations"].as_u64()?.try_into().ok().filter(|n| (1..=10_000_000).contains(n))?,
                sealed: decode(o["privateKey"].as_str()?).ok()?,
            })
        };
        read().ok_or(damaged)
    }

    pub fn key_id(&self) -> Result<String> {
        key_id_of(&self.public_key).map_err(|_| Error::KeyFile("its public key is damaged"))
    }

    /// The private key, or None when `code` is wrong.
    pub fn open(&self, code: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let Some(code) = normalize(code) else { return Ok(None) };
        Ok(aes_open_with(&stretch(&code, &self.salt, self.iterations), &self.sealed, self.public_key.as_bytes()).ok())
    }
}

/// Whether `code` is the recovery key of this key file. Asked before the PIN, so a typing mistake costs nothing.
pub fn opens_key_file(file: &str, code: &str) -> Result<bool> {
    Ok(KeyFile::parse(file)?.open(code)?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_six_groups_and_forgive_how_they_are_typed() {
        let code = new_recovery_key();
        assert_eq!((code.len(), code.split('-').count()), (29, 6));
        assert!(is_recovery_key(&code) && is_recovery_key(&code.to_lowercase().replace('-', " ")));
        assert_eq!(normalize("oil0-0000-0000-0000-0000-0000").as_deref(), Some("011000000000000000000000"));
        assert!(!is_recovery_key("7KQM-2XWP") && !is_recovery_key(&code.replace(|c: char| c != '-', "U")));
        assert_ne!(code, new_recovery_key());
    }

    #[test]
    fn a_key_file_opens_only_with_its_key_and_its_own_public_key() {
        let code = new_recovery_key();
        let text = create_key_file("cHVibGlj", b"private", &code).unwrap();
        assert_eq!(&**KeyFile::parse(&text).unwrap().open(&code).unwrap().unwrap(), b"private");
        assert!(KeyFile::parse(&text).unwrap().open(&new_recovery_key()).unwrap().is_none());
        assert!(KeyFile::parse(&text.replace("cHVibGlj", "b3RoZXIh")).unwrap().open(&code).unwrap().is_none());
    }

    #[test]
    fn other_files_are_refused() {
        assert!(KeyFile::parse("nonsense").is_err() && KeyFile::parse("{}").is_err());
        assert!(!KeyFile::is_current(r#"{"format":1}"#) && KeyFile::is_current(r#"{"format":3}"#) && KeyFile::is_current("damaged"));
        assert!(KeyFile::parse(r#"{"format":3,"kdf":"PBKDF2WithHmacSHA256"}"#).is_err());
    }
}
