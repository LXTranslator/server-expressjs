//! Fingerprint of a master text, shaped like a UUID.
//!
//! Stored hashes and exported files carry it, so the derivation must never change.

use aws_lc_rs::digest;

pub fn compute(text: &str) -> String {
    let digest = digest::digest(&digest::SHA256, text.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest.as_ref()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}
