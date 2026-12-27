//! The keys behind locked notes, in the same format as the Android app's Vault.kt.
//!
//! Each locked note is sealed with its own random AES key, and that key with the vault's RSA public key, so a note
//! can be locked from any list without the PIN. Opening needs the private key, which is stored encrypted under an
//! unlock key. The unlock key is kept twice: under the PIN, and under a secret only Windows Hello can produce. While
//! a PIN exists Windows Hello only ever lets a new one be set; with no PIN it is what opens the vault.
//!
//! Only titles and text are sealed. Folder, color, pin, labels and dates stay readable, which lists need.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::Aes256Gcm;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::Rng;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use rsa::{Oaep, PrivateKey, PublicKey};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha1::Sha1;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::store::{Error, Result, Store};

const PIN_LENGTH: usize = 4;
const PIN_TRIES: i64 = 5;
const SEALED_PREFIX: &str = "sealed1:";
const IV_BYTES: usize = 12;
const RSA_BITS: usize = 2048;

const PUBLIC: &str = "public_key";
const PRIVATE: &str = "private_key";
const PIN_SALT: &str = "pin_salt";
const PIN_WRAP: &str = "pin_wrap";
const PIN_FAILED: &str = "pin_failed";
/// Mixed into the PIN and only readable on this PC, so a copied database can't be tried against all 10,000 PINs.
const PIN_MAC_KEY: &str = "pin_mac_key";
const DEVICE_WRAP: &str = "device_wrap";
const DEVICE_CHALLENGE: &str = "device_challenge";

type Key = Zeroizing<[u8; 32]>;

/// Encryption that only this Windows account can undo.
pub trait Protect: Send {
    fn protect(&self, plain: &[u8]) -> Option<Vec<u8>>;
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>>;
}

pub(crate) struct Keys {
    unlock: Key,
    private: PrivateKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PinCheck {
    Right,
    Wrong { tries_left: i64 },
    /// Only Forgot PIN gets past this.
    OutOfTries,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    /// Whether anything can be locked yet; the first lock sets up a PIN, which makes the keys.
    pub exists: bool,
    pub has_pin: bool,
    pub tries_left: i64,
    /// Whether Windows Hello can stand in for a forgotten PIN.
    pub has_device_copy: bool,
}

pub(crate) fn is_sealed(body: &str) -> bool {
    body.starts_with(SEALED_PREFIX)
}

/// MGF1 stays on SHA-1 because the Android Keystore's RSA keys only take that with OAEP.
fn padding() -> Oaep<Sha256, Sha1> {
    Oaep::<Sha256, Sha1>::new_with_mgf_hash()
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

fn encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn decode(text: &str) -> Result<Vec<u8>> {
    STANDARD.decode(text).map_err(|_| Error::Crypto("stored value is damaged"))
}

fn aes_seal(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let iv = random::<IV_BYTES>();
    let cipher = Aes256Gcm::new(key.into());
    let sealed = cipher.encrypt(&iv.into(), plain).map_err(|_| Error::Crypto("couldn't encrypt"))?;
    Ok([&iv[..], &sealed].concat())
}

fn aes_open(key: &[u8; 32], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let failed = Error::Crypto("couldn't decrypt");
    let Some((iv, text)) = sealed.split_first_chunk::<IV_BYTES>() else { return Err(failed) };
    Aes256Gcm::new(key.into()).decrypt(&(*iv).into(), text).map(Zeroizing::new).map_err(|_| failed)
}

fn key_from(bytes: &[u8]) -> Result<Key> {
    bytes.try_into().map(Zeroizing::new).map_err(|_| Error::Crypto("key has the wrong length"))
}

fn text_from(bytes: &[u8]) -> Result<String> {
    String::from_utf8(bytes.to_vec()).map_err(|_| Error::Crypto("text is damaged"))
}

fn seal_for(public: &PublicKey, body: &str, doc: Option<&str>) -> Result<(String, Option<String>)> {
    let note_key: Key = Zeroizing::new(random());
    let wrapped = public.encrypt(&mut rand::rng(), padding(), &note_key[..]).map_err(|_| Error::Crypto("couldn't wrap a note's key"))?;
    let body = format!("{SEALED_PREFIX}{}.{}", encode(&wrapped), encode(&aes_seal(&note_key, body.as_bytes())?));
    let doc = doc.map(|d| aes_seal(&note_key, d.as_bytes())).transpose()?.map(|d| encode(&d));
    Ok((body, doc))
}

fn open_with(private: &PrivateKey, body: &str, doc: Option<&str>) -> Result<(String, Option<String>)> {
    let (wrapped, text) = body.strip_prefix(SEALED_PREFIX).and_then(|b| b.split_once('.')).ok_or(Error::Crypto("not a sealed note"))?;
    let note_key = private.decrypt(padding(), &decode(wrapped)?).map(Zeroizing::new).map_err(|_| Error::Crypto("sealed for another key"))?;
    let note_key = key_from(&note_key)?;
    let body = text_from(&aes_open(&note_key, &decode(text)?)?)?;
    let doc = doc.map(|d| text_from(&aes_open(&note_key, &decode(d)?)?)).transpose()?;
    Ok((body, doc))
}

fn get(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db.query_row("SELECT value FROM vault WHERE key = ?1", [key], |r| r.get(0)).optional()?)
}

fn put(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute("INSERT INTO vault (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2", params![key, value])?;
    Ok(())
}

fn bytes(db: &Connection, key: &str) -> Result<Option<Vec<u8>>> {
    get(db, key)?.map(|v| decode(&v)).transpose()
}

impl Store {
    pub fn vault_exists(&self) -> Result<bool> {
        Ok(get(&self.db, PUBLIC)?.is_some())
    }

    fn tries_left(&self) -> Result<i64> {
        let failed: i64 = get(&self.db, PIN_FAILED)?.and_then(|v| v.parse().ok()).unwrap_or(0);
        Ok((PIN_TRIES - failed).max(0))
    }

    pub fn vault_status(&self) -> Result<VaultStatus> {
        Ok(VaultStatus {
            exists: self.vault_exists()?,
            has_pin: get(&self.db, PIN_WRAP)?.is_some(),
            tries_left: self.tries_left()?,
            has_device_copy: get(&self.db, DEVICE_WRAP)?.is_some(),
        })
    }

    fn pin_key(&self, salt: &[u8], pin: &str) -> Result<Key> {
        let mac_key = match bytes(&self.db, PIN_MAC_KEY)? {
            Some(sealed) => Zeroizing::new(self.protect.unprotect(&sealed).ok_or(Error::Crypto("this Windows account can't read the PIN's key"))?),
            None => {
                let fresh = Zeroizing::new(random::<32>().to_vec());
                let sealed = self.protect.protect(&fresh).ok_or(Error::Crypto("Windows couldn't protect the PIN's key"))?;
                put(&self.db, PIN_MAC_KEY, &encode(&sealed))?;
                fresh
            }
        };
        let mut mac = Hmac::<Sha256>::new_from_slice(&mac_key).map_err(|_| Error::Crypto("the PIN's key is damaged"))?;
        mac.update(salt);
        mac.update(pin.as_bytes());
        Ok(Zeroizing::new(mac.finalize().into_bytes().into()))
    }

    /// Checks the PIN and, when it is right, opens the vault.
    pub fn unlock_with_pin(&mut self, pin: &str) -> Result<PinCheck> {
        let left = self.tries_left()?;
        let (Some(salt), Some(wrap)) = (bytes(&self.db, PIN_SALT)?, bytes(&self.db, PIN_WRAP)?) else {
            return Ok(PinCheck::Wrong { tries_left: left });
        };
        if left == 0 {
            return Ok(PinCheck::OutOfTries);
        }
        let key = self.pin_key(&salt, pin)?;
        // Counted before it is checked, so stopping the app at the right moment never gives a free try.
        put(&self.db, PIN_FAILED, &(PIN_TRIES - left + 1).to_string())?;
        let Ok(unlock) = aes_open(&key, &wrap) else {
            return Ok(if left == 1 { PinCheck::OutOfTries } else { PinCheck::Wrong { tries_left: left - 1 } });
        };
        put(&self.db, PIN_FAILED, "0")?;
        self.open_vault(key_from(&unlock)?)?;
        Ok(PinCheck::Right)
    }

    fn open_vault(&mut self, unlock: Key) -> Result<()> {
        let sealed = bytes(&self.db, PRIVATE)?.ok_or(Error::Crypto("there is no key yet"))?;
        let private = PrivateKey::from_pkcs8_der(&aes_open(&unlock, &sealed)?).map_err(|_| Error::Crypto("the private key is damaged"))?;
        self.keys = Some(Keys { unlock, private });
        Ok(())
    }

    fn create_vault(&mut self) -> Result<()> {
        let failed = |_| Error::Crypto("couldn't make a key pair");
        let private = PrivateKey::new(&mut rand::rng(), RSA_BITS).map_err(failed)?;
        let public = private.to_public_key().to_public_key_der().map_err(|_| Error::Crypto("couldn't store the public key"))?;
        let der = private.to_pkcs8_der().map_err(|_| Error::Crypto("couldn't store the private key"))?;
        let unlock: Key = Zeroizing::new(random());
        let tx = self.db.transaction()?;
        put(&tx, PUBLIC, &encode(public.as_bytes()))?;
        put(&tx, PRIVATE, &encode(&aes_seal(&unlock, der.as_bytes())?))?;
        tx.commit()?;
        self.keys = Some(Keys { unlock, private });
        Ok(())
    }

    /// The first time this makes the keys. After that the vault must be open, from the current PIN or Windows Hello,
    /// because the unlock key is needed to store it under the new PIN.
    pub fn save_pin(&mut self, pin: &str) -> Result<()> {
        if pin.len() != PIN_LENGTH || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Crypto("a PIN is four digits"));
        }
        if !self.vault_exists()? {
            self.create_vault()?;
        }
        let salt = random::<16>();
        let key = self.pin_key(&salt, pin)?;
        let wrap = aes_seal(&key, &self.keys.as_ref().ok_or(Error::VaultClosed)?.unlock[..])?;
        let tx = self.db.transaction()?;
        put(&tx, PIN_SALT, &encode(&salt))?;
        put(&tx, PIN_WRAP, &encode(&wrap))?;
        put(&tx, PIN_FAILED, "0")?;
        Ok(tx.commit()?)
    }

    /// Drops only the PIN; locked notes stay sealed and Windows Hello opens them. Refused (false) without a Windows
    /// Hello copy to fall back on, since the notes could then never be opened again.
    pub fn remove_pin(&mut self) -> Result<bool> {
        if self.keys.is_none() || get(&self.db, DEVICE_WRAP)?.is_none() {
            return Ok(false);
        }
        self.db.execute("DELETE FROM vault WHERE key IN (?1, ?2, ?3)", [PIN_SALT, PIN_WRAP, PIN_FAILED])?;
        Ok(true)
    }

    /// What Windows Hello signs to give this vault its secret.
    pub fn device_challenge(&mut self) -> Result<Vec<u8>> {
        if let Some(challenge) = bytes(&self.db, DEVICE_CHALLENGE)? {
            return Ok(challenge);
        }
        let challenge = random::<32>();
        put(&self.db, DEVICE_CHALLENGE, &encode(&challenge))?;
        Ok(challenge.to_vec())
    }

    pub fn add_device_copy(&mut self, secret: &[u8; 32]) -> Result<()> {
        let wrap = aes_seal(secret, &self.keys.as_ref().ok_or(Error::VaultClosed)?.unlock[..])?;
        put(&self.db, DEVICE_WRAP, &encode(&wrap))
    }

    /// False when there is no Windows Hello copy, or its key has been replaced since.
    pub fn unlock_with_device(&mut self, secret: &[u8; 32]) -> Result<bool> {
        let Some(wrap) = bytes(&self.db, DEVICE_WRAP)? else { return Ok(false) };
        let Ok(unlock) = aes_open(secret, &wrap) else { return Ok(false) };
        self.open_vault(key_from(&unlock)?)?;
        Ok(true)
    }

    pub fn close_vault(&mut self) {
        self.keys = None;
    }

    /// Seals a note's text with the public key; works while the vault is closed.
    pub(crate) fn seal(&self, body: &str, doc: Option<&str>) -> Result<(String, Option<String>)> {
        let der = bytes(&self.db, PUBLIC)?.ok_or(Error::Crypto("there is no key yet"))?;
        let public = PublicKey::from_public_key_der(&der).map_err(|_| Error::Crypto("the public key is damaged"))?;
        seal_for(&public, body, doc)
    }

    pub(crate) fn unseal(&self, body: &str, doc: Option<&str>) -> Result<(String, Option<String>)> {
        open_with(&self.keys.as_ref().ok_or(Error::VaultClosed)?.private, body, doc)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Stands in for Windows' own encryption.
    pub(crate) struct FakeProtect;

    impl Protect for FakeProtect {
        fn protect(&self, plain: &[u8]) -> Option<Vec<u8>> {
            Some(plain.iter().rev().map(|b| b ^ 0x5a).collect())
        }
        fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
            self.protect(sealed)
        }
    }

    /// Stands in for the secret Windows Hello gives once the person has been checked.
    const HELLO: [u8; 32] = [7; 32];

    struct TempDb(std::path::PathBuf);

    impl TempDb {
        fn new() -> TempDb {
            TempDb(std::env::temp_dir().join(format!("vault-{}.db", encode(&random::<9>()).replace('/', "_"))))
        }
        /// As after restarting the app.
        fn open(&self) -> Store {
            Store::open(&self.0, Box::new(FakeProtect)).unwrap()
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
            }
        }
    }

    #[test]
    fn the_first_pin_makes_the_vault() {
        let db = TempDb::new();
        assert!(!db.open().vault_status().unwrap().exists);
        db.open().save_pin("1234").unwrap();

        let status = db.open().vault_status().unwrap();
        assert!(status.exists && status.has_pin && !status.has_device_copy);
        assert_eq!(db.open().unlock_with_pin("1234").unwrap(), PinCheck::Right);
        assert_eq!(db.open().unlock_with_pin("4321").unwrap(), PinCheck::Wrong { tries_left: 4 });
        assert_eq!(db.open().unlock_with_pin("1234").unwrap(), PinCheck::Right);
        assert_eq!(db.open().vault_status().unwrap().tries_left, 5);
    }

    #[test]
    fn a_pin_is_four_digits() {
        let db = TempDb::new();
        for pin in ["123", "12345", "12a4", "၁၂၃၄"] {
            assert!(db.open().save_pin(pin).is_err());
        }
        assert!(!db.open().vault_exists().unwrap());
    }

    #[test]
    fn seals_while_closed_and_opens_only_with_the_pin() {
        let db = TempDb::new();
        db.open().save_pin("1234").unwrap();
        let mut s = db.open();
        let (body, doc) = s.seal("Diary\nချစ်သော", Some("{\"v\":1}")).unwrap();
        assert!(s.unseal(&body, doc.as_deref()).is_err());

        s.unlock_with_pin("1234").unwrap();
        assert_eq!(s.unseal(&body, doc.as_deref()).unwrap(), ("Diary\nချစ်သော".into(), Some("{\"v\":1}".into())));
        s.close_vault();
        assert!(s.unseal(&body, doc.as_deref()).is_err());
    }

    #[test]
    fn runs_out_of_tries_and_remembers_it_across_restarts() {
        let db = TempDb::new();
        db.open().save_pin("1234").unwrap();
        for left in (1..5).rev() {
            assert_eq!(db.open().unlock_with_pin("0000").unwrap(), PinCheck::Wrong { tries_left: left });
        }
        assert_eq!(db.open().unlock_with_pin("0000").unwrap(), PinCheck::OutOfTries);
        assert_eq!(db.open().unlock_with_pin("1234").unwrap(), PinCheck::OutOfTries);
    }

    #[test]
    fn a_forgotten_pin_is_reset_with_windows_hello() {
        let db = TempDb::new();
        let mut first = db.open();
        first.save_pin("1234").unwrap();
        first.add_device_copy(&HELLO).unwrap();
        let sealed = first.seal("Secret", None).unwrap().0;
        for _ in 0..5 {
            db.open().unlock_with_pin("0000").unwrap();
        }

        let mut reset = db.open();
        assert!(reset.save_pin("5678").is_err());
        assert!(!reset.unlock_with_device(&[8; 32]).unwrap());
        assert!(reset.unlock_with_device(&HELLO).unwrap());
        reset.save_pin("5678").unwrap();

        let mut later = db.open();
        assert_eq!(later.unlock_with_pin("5678").unwrap(), PinCheck::Right);
        assert_eq!(later.unseal(&sealed, None).unwrap().0, "Secret");
    }

    #[test]
    fn the_pin_only_goes_when_windows_hello_can_take_over() {
        let db = TempDb::new();
        let mut s = db.open();
        s.save_pin("1234").unwrap();
        assert!(!s.remove_pin().unwrap());
        s.add_device_copy(&HELLO).unwrap();
        assert!(s.remove_pin().unwrap());

        let status = db.open().vault_status().unwrap();
        assert!(status.exists && !status.has_pin);
        assert!(db.open().unlock_with_device(&HELLO).unwrap());
    }

    #[test]
    fn the_challenge_never_changes() {
        let db = TempDb::new();
        let first = db.open().device_challenge().unwrap();
        assert_eq!(db.open().device_challenge().unwrap(), first);
    }

    /// CI runs this between the two halves of interop/AndroidSeal.java, which seals with the Android app's own code
    /// and then opens what is sealed here.
    #[test]
    #[ignore = "needs a note sealed by interop/AndroidSeal.java"]
    fn notes_cross_over_with_android() {
        let dir = std::path::PathBuf::from(std::env::var("INTEROP_DIR").unwrap());
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        let private = PrivateKey::from_pkcs8_der(&decode(&read("private")).unwrap()).unwrap();
        let public = PublicKey::from_public_key_der(&decode(&read("public")).unwrap()).unwrap();
        let text = "Diary\nချစ်သော 🌻";

        assert_eq!(open_with(&private, &read("android.body"), Some(&read("android.doc"))).unwrap(), (text.into(), Some("{\"v\":1}".into())));

        let (body, doc) = seal_for(&public, text, Some("{\"v\":1}")).unwrap();
        std::fs::write(dir.join("windows.body"), body).unwrap();
        std::fs::write(dir.join("windows.doc"), doc.unwrap()).unwrap();
    }
}
