//! Encrypts secrets before they are stored: `v1:<iv>:<tag>:<ciphertext>`, AES-256-GCM.
//!
//! The key is derived from `ENCRYPTION_PASSPHRASE`. Changing the salt, the scrypt costs or
//! the envelope makes every stored secret unreadable.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::{constant_time, digest, rand};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;

const VERSION: &str = "v1";
const TAG_BYTES: usize = 16;
const KEY_SALT: &[u8] = b"lxtranslator.secretbox.v1";

pub struct SecretBox(LessSafeKey);

impl SecretBox {
    pub fn new(passphrase: &str) -> Self {
        let mut key = [0u8; 32];
        let costs = scrypt::Params::new(14, 8, 1).expect("the scrypt costs are valid");
        scrypt::scrypt(passphrase.as_bytes(), KEY_SALT, &costs, &mut key).expect("the key length is valid");
        Self(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).expect("the key is 32 bytes")))
    }

    pub fn encrypt(&self, plaintext: &str) -> String {
        let iv: [u8; 12] = random_bytes();
        let mut data = plaintext.as_bytes().to_vec();
        let tag = self
            .0
            .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut data)
            .expect("a short secret can be sealed");
        format!("{VERSION}:{}:{}:{}", BASE64.encode(iv), BASE64.encode(tag), BASE64.encode(data))
    }

    /// Fails when the envelope is malformed, was altered, or belongs to another passphrase.
    pub fn decrypt(&self, envelope: &str) -> Result<String, &'static str> {
        const FORMAT: &str = "The stored secret is not in a recognised format.";
        const PARAMETERS: &str = "The stored secret has invalid cryptographic parameters.";
        let parts: Vec<&str> = envelope.split(':').collect();
        let [VERSION, iv, tag, data] = parts[..] else { return Err(FORMAT) };
        let read = |part: &str| BASE64.decode(part).map_err(|_| FORMAT);
        let nonce = Nonce::try_assume_unique_for_key(&read(iv)?).map_err(|_| PARAMETERS)?;
        let tag = read(tag)?;
        if tag.len() != TAG_BYTES {
            return Err(PARAMETERS);
        }
        let mut data = read(data)?;
        data.extend(tag);
        let plaintext =
            self.0.open_in_place(nonce, Aad::empty(), &mut data).map_err(|_| "The stored secret could not be read.")?;
        String::from_utf8(plaintext.to_vec()).map_err(|_| FORMAT)
    }
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    rand::fill(&mut bytes).expect("the system random source works");
    bytes
}

/// `N` random bytes as text that is safe in a URL.
pub fn random_token<const N: usize>() -> String {
    BASE64.encode(random_bytes::<N>())
}

/// How a token is stored, so a copy of the database signs nobody in.
pub fn sha256_hex(text: &str) -> String {
    digest::digest(&digest::SHA256, text.as_bytes()).as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn sha256_base64url(text: &str) -> String {
    BASE64.encode(digest::digest(&digest::SHA256, text.as_bytes()))
}

pub fn safe_equals(left: &str, right: &str) -> bool {
    constant_time::verify_slices_are_equal(left.as_bytes(), right.as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_envelope_written_by_the_node_server() {
        let secrets = SecretBox::new("node-compatibility-passphrase");
        assert_eq!(
            secrets
                .decrypt("v1:cd0cZTBd7TaVayxv:LfL6gG4Whq81LfuNNEHW8w:DqsgGMbqROjj0ln2Z_MxvA-Ky2gnO2IaxbmT5r4")
                .unwrap(),
            "sk-example-สวัสดี"
        );
    }

    #[test]
    fn round_trips_and_refuses_changes() {
        let secrets = SecretBox::new("one");
        let sealed = secrets.encrypt("sk-secret");
        assert!(!sealed.contains("sk-secret"));
        assert_ne!(sealed, secrets.encrypt("sk-secret"));
        assert_eq!(secrets.decrypt(&sealed).unwrap(), "sk-secret");
        assert!(SecretBox::new("two").decrypt(&sealed).is_err());
        for bad in ["", "v1:a:b", "v2:a:b:c", "v1:AAAA:AAAA:AAAA", "v1:*:*:*"] {
            assert!(secrets.decrypt(bad).is_err(), "{bad}");
        }
    }
}
