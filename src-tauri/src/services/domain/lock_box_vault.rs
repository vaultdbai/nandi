//! The Lock box's own lock, pure: the box key, how a password and the
//! recovery phrase wrap it, and how each value is sealed with it. No I/O:
//! randomness comes in from the caller (the OS RNG in the app).
//!
//! ```text
//! box key (32 random bytes, never stored in plain form)
//!   ├─ wrapped by Argon2id(password, salt)       ─┐ XChaCha20-Poly1305,
//!   └─ wrapped by Argon2id(phrase entropy, salt)  ─┘ both in `lock_box_vault`
//!
//! each value ─▶ XChaCha20-Poly1305(box key, random 192-bit nonce,
//!               associated data `nandi.lockbox|<name>|<kind>`)
//!            ─▶ `v1.<nonce>.<ciphertext>` (base64url, no padding)
//! ```
//!
//! Only symmetric crypto with 256-bit keys, which stays safe against a
//! quantum computer: Grover's search halves it to 128 bits of work, and
//! Shor's attack breaks only public-key crypto, which the box doesn't use.
//! The associated data ties a sealed value to its name and kind, so a
//! value moved to another entry (or a username swapped for a password)
//! doesn't open.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand_core::CryptoRngCore;
use zeroize::Zeroizing;

/// The box key and every key derived to wrap it: 256 bits
pub const KEY_BYTES: usize = 32;
/// An Argon2id salt
const SALT_BYTES: usize = 16;
/// XChaCha20-Poly1305's nonce: 192 bits, so a random one never repeats
const NONCE_BYTES: usize = 24;
/// The recovery phrase: 24 English words, 256 bits
pub const PHRASE_WORDS: usize = 24;
/// A password is 12 characters or more ...
pub const MIN_PASSWORD_CHARS: usize = 12;
/// ... or 5 words or more
pub const MIN_PASSWORD_WORDS: usize = 5;
/// How long an unlock lasts unless the person picks another time
pub const DEFAULT_UNLOCK_MINUTES: u32 = 15;
/// The longest unlock
pub const MAX_UNLOCK_MINUTES: u32 = 240;
/// The sealed format's version, the first part of a sealed value
const SEALED_V1: &str = "v1";
/// What every piece of associated data starts with
const DOMAIN: &str = "nandi.lockbox";

/// The box key. Wiped from memory when dropped; never printed.
#[derive(Clone)]
pub struct BoxKey(Zeroizing<[u8; KEY_BYTES]>);

impl std::fmt::Debug for BoxKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoxKey([hidden])")
    }
}

impl BoxKey {
    fn random(rng: &mut impl CryptoRngCore) -> Self {
        let mut key = Zeroizing::new([0u8; KEY_BYTES]);
        rng.fill_bytes(key.as_mut());
        Self(key)
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        cipher(&self.0)
    }
}

fn cipher(key: &[u8; KEY_BYTES]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&(*key).into())
}

/// Argon2id's cost, kept in the header so a box opens with the cost it
/// was made with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub passes: u32,
    pub lanes: u32,
}

impl KdfParams {
    /// 256 MiB, 3 passes, 1 lane. Tests use the smallest cost so they stay
    /// fast; the algorithm is the same.
    pub fn current() -> Self {
        #[cfg(not(test))]
        {
            Self {
                memory_kib: 256 * 1024,
                passes: 3,
                lanes: 1,
            }
        }
        #[cfg(test)]
        {
            Self {
                memory_kib: Params::MIN_M_COST,
                passes: 1,
                lanes: 1,
            }
        }
    }

    /// The 256-bit key Argon2id makes of `secret` and `salt`
    fn derive(&self, secret: &[u8], salt: &[u8]) -> Result<Zeroizing<[u8; KEY_BYTES]>, String> {
        let params = Params::new(self.memory_kib, self.passes, self.lanes, Some(KEY_BYTES))
            .map_err(|e| format!("The Lock box's settings don't read: {e}"))?;
        let mut key = Zeroizing::new([0u8; KEY_BYTES]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(secret, salt, key.as_mut())
            .map_err(|e| format!("Couldn't open the Lock box: {e}"))?;
        Ok(key)
    }
}

/// The box key, wrapped by a key Argon2id made from a password or phrase
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrappedKey {
    pub salt: Vec<u8>,
    pub nonce: Vec<u8>,
    /// The box key sealed, with its tag
    pub sealed: Vec<u8>,
}

/// What wraps the box key: the associated data of each wrapping
#[derive(Debug, Clone, Copy)]
enum Wrapper {
    Password,
    Phrase,
}

impl Wrapper {
    fn aad(self) -> String {
        let by = match self {
            Self::Password => "password",
            Self::Phrase => "phrase",
        };
        format!("{DOMAIN}|box-key|{by}")
    }
}

impl WrappedKey {
    fn wrap(
        key: &BoxKey,
        secret: &[u8],
        wrapper: Wrapper,
        params: KdfParams,
        rng: &mut impl CryptoRngCore,
    ) -> Result<Self, String> {
        let mut salt = vec![0u8; SALT_BYTES];
        rng.fill_bytes(&mut salt);
        let mut nonce = [0u8; NONCE_BYTES];
        rng.fill_bytes(&mut nonce);
        let kek = params.derive(secret, &salt)?;
        let aad = wrapper.aad();
        let sealed = cipher(&kek)
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: key.0.as_ref(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "Couldn't seal the Lock box's key".to_string())?;
        Ok(Self {
            salt,
            nonce: nonce.to_vec(),
            sealed,
        })
    }

    /// The box key, if `secret` is the one it was wrapped with
    fn unwrap(&self, secret: &[u8], wrapper: Wrapper, params: KdfParams) -> Option<BoxKey> {
        let nonce: [u8; NONCE_BYTES] = self.nonce.as_slice().try_into().ok()?;
        let kek = params.derive(secret, &self.salt).ok()?;
        let aad = wrapper.aad();
        let opened = Zeroizing::new(
            cipher(&kek)
                .decrypt(
                    &XNonce::from(nonce),
                    Payload {
                        msg: &self.sealed,
                        aad: aad.as_bytes(),
                    },
                )
                .ok()?,
        );
        let bytes: [u8; KEY_BYTES] = opened.as_slice().try_into().ok()?;
        Some(BoxKey(Zeroizing::new(bytes)))
    }
}

/// What `state.db` keeps about the box (`lock_box_vault`): the cost and the
/// two wrappings of its key. Never a key in plain form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultHeader {
    pub kdf: KdfParams,
    pub password: WrappedKey,
    pub phrase: WrappedKey,
}

/// The 24 words, shown once at setup. Wiped from memory when dropped.
pub struct RecoveryPhrase(Zeroizing<String>);

impl std::fmt::Debug for RecoveryPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryPhrase([hidden])")
    }
}

impl RecoveryPhrase {
    pub fn words(&self) -> Vec<&str> {
        self.0.split(' ').collect()
    }

    /// The phrase's 256 bits, which Argon2id turns into its key. A phrase
    /// that isn't 24 English words with a right checksum is refused.
    fn entropy(text: &str) -> Result<Zeroizing<Vec<u8>>, String> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        if words.len() != PHRASE_WORDS {
            return Err(format!(
                "The recovery phrase is {PHRASE_WORDS} words; that was {}",
                words.len()
            ));
        }
        let mnemonic =
            bip39::Mnemonic::parse_in_normalized(bip39::Language::English, &words.join(" "))
                .map_err(|_| {
                    "That isn't the recovery phrase: check each word and its place".to_string()
                })?;
        Ok(Zeroizing::new(mnemonic.to_entropy()))
    }
}

/// A box just made: its header to keep, its key, and the phrase to show
#[derive(Debug)]
pub struct NewBox {
    pub header: VaultHeader,
    pub key: BoxKey,
    pub phrase: RecoveryPhrase,
}

/// Why `password` can't lock the box, or `None` when it can: 12
/// characters or more, or 5 words or more
pub fn password_problem(password: &str) -> Option<String> {
    let long_enough = password.chars().count() >= MIN_PASSWORD_CHARS;
    let words_enough = password.split_whitespace().count() >= MIN_PASSWORD_WORDS;
    if password.trim().is_empty() || !(long_enough || words_enough) {
        return Some(format!(
            "The Lock box's password needs {MIN_PASSWORD_CHARS} characters or more, or {MIN_PASSWORD_WORDS} words or more"
        ));
    }
    None
}

/// Whether `minutes` is an unlock time the box takes
pub fn unlock_minutes_problem(minutes: u32) -> Option<String> {
    (!(1..=MAX_UNLOCK_MINUTES).contains(&minutes))
        .then(|| format!("The Lock box stays unlocked for 1 to {MAX_UNLOCK_MINUTES} minutes"))
}

const WRONG_PASSWORD: &str = "That isn't the Lock box's password";
const WRONG_PHRASE: &str = "That recovery phrase doesn't open this Lock box";

impl VaultHeader {
    /// A new box: a random key, wrapped by `password` and by a new random
    /// recovery phrase
    pub fn create(
        password: &str,
        params: KdfParams,
        rng: &mut impl CryptoRngCore,
    ) -> Result<NewBox, String> {
        if let Some(problem) = password_problem(password) {
            return Err(problem);
        }
        let key = BoxKey::random(rng);
        let mut entropy = Zeroizing::new([0u8; KEY_BYTES]);
        rng.fill_bytes(entropy.as_mut());
        let mnemonic = bip39::Mnemonic::from_entropy(entropy.as_ref())
            .map_err(|e| format!("Couldn't make a recovery phrase: {e}"))?;
        let phrase = RecoveryPhrase(Zeroizing::new(
            mnemonic.words().collect::<Vec<_>>().join(" "),
        ));
        let header = Self {
            kdf: params,
            password: WrappedKey::wrap(&key, password.as_bytes(), Wrapper::Password, params, rng)?,
            phrase: WrappedKey::wrap(&key, entropy.as_ref(), Wrapper::Phrase, params, rng)?,
        };
        Ok(NewBox {
            header,
            key,
            phrase,
        })
    }

    /// The box key, if `password` is the box's
    pub fn open_with_password(&self, password: &str) -> Result<BoxKey, String> {
        self.password
            .unwrap(password.as_bytes(), Wrapper::Password, self.kdf)
            .ok_or_else(|| WRONG_PASSWORD.to_string())
    }

    /// The box key, if `phrase` is the box's recovery phrase
    pub fn open_with_phrase(&self, phrase: &str) -> Result<BoxKey, String> {
        let entropy = RecoveryPhrase::entropy(phrase)?;
        self.phrase
            .unwrap(&entropy, Wrapper::Phrase, self.kdf)
            .ok_or_else(|| WRONG_PHRASE.to_string())
    }

    /// The same box with a new password (after the phrase opened it). The
    /// phrase's wrapping stays as it is.
    pub fn with_password(
        &self,
        key: &BoxKey,
        password: &str,
        rng: &mut impl CryptoRngCore,
    ) -> Result<Self, String> {
        if let Some(problem) = password_problem(password) {
            return Err(problem);
        }
        // The header keeps one cost: the password is wrapped at the cost
        // the phrase was
        Ok(Self {
            kdf: self.kdf,
            password: WrappedKey::wrap(key, password.as_bytes(), Wrapper::Password, self.kdf, rng)?,
            phrase: self.phrase.clone(),
        })
    }
}

/// What a sealed value is, in its associated data
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealedKind {
    /// A key's value (`lock_box_entries`, `sealed_as = key`)
    Key,
    /// A Login's username (`lock_box_entries.username`)
    Username,
    /// A Login's password (`sealed_as = password`)
    Password,
    /// An entry's notes (`lock_box_entries.notes`)
    #[allow(dead_code)]
    Notes,
}

impl SealedKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Username => "username",
            Self::Password => "password",
            Self::Notes => "notes",
        }
    }

    /// The seal kind of an entry's stored value: `key` or `password`
    pub fn parse_stored(text: &str) -> Option<Self> {
        match text {
            "key" => Some(Self::Key),
            "password" => Some(Self::Password),
            _ => None,
        }
    }
}

fn value_aad(name: &str, kind: SealedKind) -> String {
    format!("{DOMAIN}|{name}|{}", kind.as_str())
}

/// `plain` sealed with the box key for entry `name`: `v1.<nonce>.<ciphertext>`
pub fn seal(
    key: &BoxKey,
    name: &str,
    kind: SealedKind,
    plain: &str,
    rng: &mut impl CryptoRngCore,
) -> Result<String, String> {
    let mut nonce = [0u8; NONCE_BYTES];
    rng.fill_bytes(&mut nonce);
    let aad = value_aad(name, kind);
    let sealed = key
        .cipher()
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plain.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| format!("Couldn't seal '{name}'"))?;
    Ok(format!(
        "{SEALED_V1}.{}.{}",
        URL_SAFE_NO_PAD.encode(nonce),
        URL_SAFE_NO_PAD.encode(sealed)
    ))
}

/// The plain value of `sealed`, if the box key opens it for entry `name`
/// and `kind`. Wrong key, changed bytes or another entry's value: `Err`,
/// which never holds any of the value.
pub fn open(
    key: &BoxKey,
    name: &str,
    kind: SealedKind,
    sealed: &str,
) -> Result<Zeroizing<String>, String> {
    let refuse = || format!("'{name}' doesn't open with this Lock box");
    let mut parts = sealed.split('.');
    let (Some(SEALED_V1), Some(nonce), Some(body), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(refuse());
    };
    let nonce: [u8; NONCE_BYTES] = URL_SAFE_NO_PAD
        .decode(nonce)
        .ok()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(refuse)?;
    let body = URL_SAFE_NO_PAD.decode(body).map_err(|_| refuse())?;
    let aad = value_aad(name, kind);
    let plain = Zeroizing::new(
        key.cipher()
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &body,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| refuse())?,
    );
    let text = std::str::from_utf8(&plain).map_err(|_| refuse())?;
    Ok(Zeroizing::new(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    const PASSWORD: &str = "correct horse battery staple";

    fn new_box() -> NewBox {
        VaultHeader::create(PASSWORD, KdfParams::current(), &mut OsRng).unwrap()
    }

    #[test]
    fn a_value_seals_and_opens_with_its_box_key() {
        let made = new_box();
        let sealed = seal(
            &made.key,
            "github",
            SealedKind::Key,
            "ghp_secret",
            &mut OsRng,
        )
        .unwrap();
        assert!(sealed.starts_with("v1."), "{sealed}");
        assert!(!sealed.contains("ghp_secret"));
        assert_eq!(sealed.split('.').count(), 3);
        let opened = open(&made.key, "github", SealedKind::Key, &sealed).unwrap();
        assert_eq!(opened.as_str(), "ghp_secret");
        // A fresh nonce each time: the same value never seals the same
        let again = seal(
            &made.key,
            "github",
            SealedKind::Key,
            "ghp_secret",
            &mut OsRng,
        )
        .unwrap();
        assert_ne!(sealed, again);
    }

    #[test]
    fn the_password_and_the_phrase_each_open_the_same_box_key() {
        let made = new_box();
        assert_eq!(made.phrase.words().len(), PHRASE_WORDS);
        let sealed = seal(&made.key, "k", SealedKind::Key, "v", &mut OsRng).unwrap();
        let by_password = made.header.open_with_password(PASSWORD).unwrap();
        assert_eq!(
            open(&by_password, "k", SealedKind::Key, &sealed)
                .unwrap()
                .as_str(),
            "v"
        );
        // Typed with other spacing and capitals, the phrase still opens it
        let typed = made.phrase.words().join("  ").to_uppercase();
        let by_phrase = made
            .header
            .open_with_phrase(&format!(" {typed}\n"))
            .unwrap();
        assert_eq!(
            open(&by_phrase, "k", SealedKind::Key, &sealed)
                .unwrap()
                .as_str(),
            "v"
        );
    }

    #[test]
    fn a_wrong_password_or_phrase_opens_nothing() {
        let made = new_box();
        assert_eq!(
            made.header
                .open_with_password("correct horse battery stapler")
                .unwrap_err(),
            WRONG_PASSWORD
        );
        assert_eq!(
            made.header.open_with_password("").unwrap_err(),
            WRONG_PASSWORD
        );
        let other = new_box();
        let phrase = other.phrase.words().join(" ");
        assert_eq!(
            made.header.open_with_phrase(&phrase).unwrap_err(),
            WRONG_PHRASE
        );
        // Two words swapped: the checksum (or the key) catches it
        let mut words = made.phrase.words();
        words.swap(0, 1);
        assert!(made.header.open_with_phrase(&words.join(" ")).is_err());
        assert!(made
            .header
            .open_with_phrase("abandon abandon")
            .unwrap_err()
            .contains("24 words"));
    }

    #[test]
    fn a_changed_value_or_another_entry_s_value_doesnt_open() {
        let made = new_box();
        let sealed = seal(
            &made.key,
            "github",
            SealedKind::Key,
            "ghp_secret",
            &mut OsRng,
        )
        .unwrap();
        // One byte of the ciphertext changed
        let (head, body) = sealed.rsplit_once('.').unwrap();
        let mut bytes = URL_SAFE_NO_PAD.decode(body).unwrap();
        bytes[0] ^= 1;
        let tampered = format!("{head}.{}", URL_SAFE_NO_PAD.encode(bytes));
        assert!(open(&made.key, "github", SealedKind::Key, &tampered).is_err());
        // Moved to another name, or read as another kind
        assert!(open(&made.key, "gitlab", SealedKind::Key, &sealed).is_err());
        assert!(open(&made.key, "github", SealedKind::Password, &sealed).is_err());
        // Another box's key
        assert!(open(&new_box().key, "github", SealedKind::Key, &sealed).is_err());
        // Not a sealed value at all, and the error never holds the value
        for bad in ["ghp_secret", "v2.a.b", "v1..", "v1.a.b.c", ""] {
            let error = open(&made.key, "github", SealedKind::Key, bad).unwrap_err();
            assert!(!error.contains("ghp_secret"), "{error}");
        }
    }

    #[test]
    fn a_new_password_keeps_the_box_key_and_the_phrase() {
        let made = new_box();
        let opened = made
            .header
            .open_with_phrase(&made.phrase.words().join(" "))
            .unwrap();
        let changed = made
            .header
            .with_password(&opened, "a brand new long password", &mut OsRng)
            .unwrap();
        assert!(changed.open_with_password(PASSWORD).is_err());
        let key = changed
            .open_with_password("a brand new long password")
            .unwrap();
        assert_eq!(*key.0, *made.key.0);
        assert_eq!(changed.phrase, made.header.phrase);
        assert!(made
            .header
            .with_password(&opened, "short", &mut OsRng)
            .is_err());
    }

    #[test]
    fn a_password_is_twelve_characters_or_five_words() {
        for good in [
            "twelve chars",
            "abcdefghijkl",
            "a b c d e",
            "ünïcödé-pässwörd",
        ] {
            assert_eq!(password_problem(good), None, "{good}");
        }
        for bad in ["", "            ", "short", "elevenchars", "a b c d"] {
            assert!(password_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn keys_and_phrases_never_print() {
        let made = new_box();
        let shown = format!("{made:?}");
        assert!(shown.contains("[hidden]"));
        for word in made.phrase.words() {
            assert!(!shown.contains(&format!(" {word} ")), "{shown}");
        }
    }

    #[test]
    fn the_unlock_time_is_one_to_two_hundred_forty_minutes() {
        assert_eq!(unlock_minutes_problem(1), None);
        assert_eq!(unlock_minutes_problem(240), None);
        assert!(unlock_minutes_problem(0).is_some());
        assert!(unlock_minutes_problem(241).is_some());
    }
}
