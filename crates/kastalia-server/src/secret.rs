/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Tokens and one-time codes, and the hashes the server keeps instead of them.

/* === Imports === */

// Third Party Imports
use sha2::{Digest, Sha256};

/* === Constants === */

/// Letters a person can read aloud and type without mixing up: no 0/O or 1/I.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/* === Public Functions === */

/// A new device token: 256 random bits, prefixed so it is recognizable in a leak scan.
pub fn token() -> String {
    format!("kst_{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// A new one-time code of `groups` groups of five letters, such as `K7QX2-MNP4R`.
pub fn code(groups: usize) -> String {
    let mut letters = Vec::with_capacity(groups * 5);
    while letters.len() < groups * 5 {
        for byte in uuid::Uuid::new_v4().as_bytes().iter().skip(1) {
            // 32 Divides 256, So Taking the Low Bits Keeps Every Letter Equally Likely.
            letters.push(ALPHABET[usize::from(byte % 32)]);
        }
    }
    letters.truncate(groups * 5);
    letters.chunks(5).map(|chunk| String::from_utf8_lossy(chunk).into_owned()).collect::<Vec<_>>().join("-")
}

/// A code as a person typed it, in the form it was minted in: upper case, no spaces or dashes.
pub fn normalize_code(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).map(|letter| letter.to_ascii_uppercase()).collect()
}

/// What the server stores for a token or a normalized code.
pub fn hash(secret: &str) -> String {
    Sha256::digest(secret.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hash of a typed code.
pub fn hash_code(code: &str) -> String {
    hash(&normalize_code(code))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_grouped_readable_and_typed_loosely() {
        let minted = code(2);
        assert_eq!(minted.len(), 11);
        assert!(minted.chars().all(|letter| letter == '-' || ALPHABET.contains(&(letter as u8))));
        let typed = format!(" {} ", minted.to_lowercase().replace('-', " "));
        assert_eq!(hash_code(&typed), hash_code(&minted));
        assert_ne!(code(2), minted);
    }

    #[test]
    fn tokens_are_long_and_distinct() {
        let (one, two) = (token(), token());
        assert!(one.starts_with("kst_") && one.len() == 68);
        assert_ne!(one, two);
        assert_eq!(hash(&one).len(), 64);
    }
}
