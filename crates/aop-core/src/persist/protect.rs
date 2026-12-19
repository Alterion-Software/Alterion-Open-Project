//! A password on a `.aprj`: Project's Save Options "Protection password",
//! without which the file does not open.
//!
//! Project's own protection is a flag the file asks Project to honour. This
//! is encryption, so the plan cannot be read without the password by
//! anything, this program included. There is no recovery: a forgotten
//! password loses the plan.
//!
//! ```text
//!   header (12, as any .aprj, version 3, FLAG_ENCRYPTED set)
//!   iterations (4)   salt (16)   counter start (16)
//!   payload, AES-256-CTR         (the packed, maybe deflated, plan)
//!   tag (32)                     HMAC-SHA256 over everything before it
//! ```
//!
//! The two keys come from PBKDF2-HMAC-SHA256 over the password and the
//! salt. The tag covers the header too, so a file that has been altered in
//! any byte, or opened with the wrong password, is refused before anything
//! is decoded.

use aes::cipher::{BlockCipherEncrypt, KeyInit};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use super::FileError;

/// PBKDF2 rounds for a new file. Stored in the file, so it can rise later
/// without older files failing to open.
pub const ITERATIONS: u32 = 310_000;
/// Fewer than this in a file is not something this program wrote.
const LEAST_ITERATIONS: u32 = 10_000;
const SALT: usize = 16;
const COUNTER: usize = 16;
const TAG: usize = 32;
/// What sits between the header and the payload.
pub const PREAMBLE: usize = 4 + SALT + COUNTER;

type HmacSha256 = Hmac<Sha256>;

/// Fresh bytes for a salt and a counter start. They need to be different
/// for every save, not secret, so a digest of the clock, the plan and a
/// counter does: two saves never share a salt, so never share keys.
fn fresh(seed: &[u8]) -> [u8; SALT + COUNTER] {
    use std::sync::atomic::{AtomicU64, Ordering};
    static CALLS: AtomicU64 = AtomicU64::new(0);
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut out = [0u8; SALT + COUNTER];
    let place = &out as *const _ as usize;
    for (half, chunk) in out.chunks_mut(16).enumerate() {
        let mut hash = Sha256::new();
        hash.update(now.to_le_bytes());
        hash.update(CALLS.fetch_add(1, Ordering::Relaxed).to_le_bytes());
        hash.update((half as u8).to_le_bytes());
        hash.update(place.to_le_bytes());
        hash.update(seed);
        chunk.copy_from_slice(&hash.finalize()[..16]);
    }
    out
}

fn keys(password: &str, salt: &[u8], iterations: u32) -> ([u8; 32], [u8; 32]) {
    let mut both = [0u8; 64];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut both);
    let mut cipher = [0u8; 32];
    let mut mac = [0u8; 32];
    cipher.copy_from_slice(&both[..32]);
    mac.copy_from_slice(&both[32..]);
    (cipher, mac)
}

/// AES-256 in counter mode: the same call encrypts and decrypts.
fn counter_mode(key: &[u8; 32], start: &[u8], data: &mut [u8]) {
    let cipher = aes::Aes256::new_from_slice(key).expect("a 32 byte key");
    let mut counter = u128::from_be_bytes(start.try_into().expect("a 16 byte counter"));
    for chunk in data.chunks_mut(16) {
        let mut block = aes::Block::from(counter.to_be_bytes());
        cipher.encrypt_block(&mut block);
        for (byte, pad) in chunk.iter_mut().zip(block.iter()) {
            *byte ^= pad;
        }
        counter = counter.wrapping_add(1);
    }
}

fn tag(key: &[u8; 32], data: &[u8]) -> HmacSha256 {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).expect("any key length");
    mac.update(data);
    mac
}

/// The protected file: `header` as given, then the rest as drawn above.
pub fn seal(header: &[u8], payload: &[u8], password: &str) -> Vec<u8> {
    seal_with(header, payload, password, ITERATIONS)
}

pub(super) fn seal_with(header: &[u8], payload: &[u8], password: &str, iterations: u32) -> Vec<u8> {
    let fresh = fresh(payload);
    let (salt, start) = fresh.split_at(SALT);
    let (cipher_key, mac_key) = keys(password, salt, iterations);
    let mut out = Vec::with_capacity(header.len() + PREAMBLE + payload.len() + TAG);
    out.extend_from_slice(header);
    out.extend_from_slice(&iterations.to_le_bytes());
    out.extend_from_slice(salt);
    out.extend_from_slice(start);
    let body = out.len();
    out.extend_from_slice(payload);
    counter_mode(&cipher_key, start, &mut out[body..]);
    let sum = tag(&mac_key, &out).finalize().into_bytes();
    out.extend_from_slice(&sum);
    out
}

/// The payload of a protected file, once the tag proves the password and
/// that nothing was changed. `header` is how long the header before the
/// preamble is.
pub fn open(bytes: &[u8], header: usize, password: &str) -> Result<Vec<u8>, FileError> {
    if bytes.len() < header + PREAMBLE + TAG {
        return Err(FileError::Corrupt("the protected file is cut short".into()));
    }
    let at = header;
    let iterations = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
    if iterations < LEAST_ITERATIONS {
        return Err(FileError::Corrupt("the protected file's key setting is not one this writes".into()));
    }
    let salt = &bytes[at + 4..at + 4 + SALT];
    let start = &bytes[at + 4 + SALT..at + PREAMBLE];
    let (cipher_key, mac_key) = keys(password, salt, iterations);
    let (signed, sum) = bytes.split_at(bytes.len() - TAG);
    tag(&mac_key, signed).verify_slice(sum).map_err(|_| FileError::WrongPassword)?;
    let mut payload = signed[at + PREAMBLE..].to_vec();
    counter_mode(&cipher_key, start, &mut payload);
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_payload_opens_only_with_its_password_and_unaltered() {
        let header = b"HEADER123456";
        let payload = b"the plan, packed, of more than one block of sixteen bytes".to_vec();
        let sealed = seal_with(header, &payload, "correct horse", LEAST_ITERATIONS);
        assert!(!sealed.windows(8).any(|w| w == b"the plan"), "the plan is not in the clear");
        assert_eq!(open(&sealed, header.len(), "correct horse").unwrap(), payload);
        assert!(matches!(open(&sealed, header.len(), "wrong"), Err(FileError::WrongPassword)));
        let mut altered = sealed.clone();
        altered[2] ^= 1;
        assert!(matches!(open(&altered, header.len(), "correct horse"), Err(FileError::WrongPassword)));
        let again = seal_with(header, &payload, "correct horse", LEAST_ITERATIONS);
        assert_ne!(again, sealed, "every save has its own salt");
    }
}
