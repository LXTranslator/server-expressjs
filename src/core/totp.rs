//! Time based one time passwords, RFC 6238: SHA-1, six digits, thirty seconds.
//! These are the settings every authenticator app supports.

use aws_lc_rs::{constant_time, hmac, rand};
use url::form_urlencoded;

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const PERIOD: i64 = 30;
const SECRET_BYTES: usize = 20;
/// Steps accepted either side of now, for a phone whose clock drifts.
const WINDOW: i64 = 1;

pub fn base32_encode(bytes: &[u8]) -> String {
    let (mut bits, mut value, mut output) = (0u32, 0u32, String::new());
    for byte in bytes {
        value = (value << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            output.push(ALPHABET[((value >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        output.push(ALPHABET[((value << (5 - bits)) & 31) as usize] as char);
    }
    output
}

/// Reads a secret, ignoring case, spaces, hyphens and padding. `None` when it is not base32.
pub fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let (mut bits, mut value, mut output) = (0u32, 0u32, Vec::new());
    let cleaned: String = text.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    let cleaned = cleaned.trim_end_matches('=').to_uppercase();
    if cleaned.is_empty() {
        return None;
    }
    for byte in cleaned.bytes() {
        let index = ALPHABET.iter().position(|known| *known == byte)? as u32;
        value = (value << 5) | index;
        bits += 5;
        if bits >= 8 {
            output.push(((value >> (bits - 8)) & 255) as u8);
            bits -= 8;
        }
    }
    Some(output)
}

pub fn generate_secret() -> String {
    let mut secret = [0u8; SECRET_BYTES];
    rand::fill(&mut secret).expect("the system random source works");
    base32_encode(&secret)
}

pub fn counter_at(epoch_seconds: i64) -> i64 {
    epoch_seconds.div_euclid(PERIOD)
}

pub fn derive_code(secret: &[u8], counter: i64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &counter.to_be_bytes());
    let digest = tag.as_ref();
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let binary =
        u32::from_be_bytes([digest[offset] & 0x7f, digest[offset + 1], digest[offset + 2], digest[offset + 3]]);
    format!("{:06}", binary % 1_000_000)
}

/// The six digits, or `None` when the text is not a code from an app.
pub fn normalize_code(code: &str) -> Option<String> {
    let digits: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

/// The time step a code belongs to, which the caller must then spend so it works once.
pub fn verify_code(secret: &[u8], code: &str, epoch_seconds: i64) -> Option<i64> {
    let code = normalize_code(code)?;
    let current = counter_at(epoch_seconds);
    (current - WINDOW..=current + WINDOW).filter(|step| *step >= 0).find(|step| {
        constant_time::verify_slices_are_equal(derive_code(secret, *step).as_bytes(), code.as_bytes()).is_ok()
    })
}

pub fn otpauth_uri(issuer: &str, account_name: &str, base32_secret: &str) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("secret", base32_secret)
        .append_pair("issuer", issuer)
        .append_pair("algorithm", "SHA1")
        .append_pair("digits", "6")
        .append_pair("period", "30")
        .finish();
    format!("otpauth://totp/{}:{}?{query}", super::uri::component(issuer), super::uri::component(account_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC_SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn matches_the_rfc_6238_vectors() {
        for (at, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(derive_code(RFC_SECRET, counter_at(at)), code);
        }
    }

    #[test]
    fn accepts_one_step_of_drift_and_no_more() {
        let code = derive_code(RFC_SECRET, 100);
        for (step, valid) in [(98, false), (99, true), (100, true), (101, true), (102, false)] {
            assert_eq!(verify_code(RFC_SECRET, &code, step * 30).is_some(), valid, "{step}");
        }
        assert_eq!(verify_code(RFC_SECRET, &format!("{}-{}", &code[..3], &code[3..]), 3000), Some(100));
        assert_eq!(verify_code(RFC_SECRET, "12345", 3000), None);
    }

    #[test]
    fn base32_round_trips_and_rejects_other_text() {
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32_decode("mzxw 6ytb-oi==").unwrap(), b"foobar");
        assert!(base32_decode("MZXW1").is_none());
        assert!(base32_decode("").is_none());
        assert_eq!(base32_decode(&generate_secret()).unwrap().len(), 20);
    }

    #[test]
    fn the_uri_escapes_its_parts() {
        assert_eq!(
            otpauth_uri("My App", "a_b", "ABC"),
            "otpauth://totp/My%20App:a_b?secret=ABC&issuer=My+App&algorithm=SHA1&digits=6&period=30"
        );
    }
}
