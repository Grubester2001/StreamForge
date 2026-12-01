//! Random identifiers, without a random-number crate.
//!
//! std's `RandomState` (the hasher behind `HashMap`) is seeded with random
//! keys from the operating system once per process. Hashing a counter with
//! those keys gives values that cannot be predicted without the keys, which
//! is enough for the app's needs: a browser-like device id for Twitch, and
//! the single-instance token (src/instance.rs).

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

/// Characters an identifier is made of.
const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// A random string of lowercase letters and digits.
///
/// # Arguments
///
/// * `len` - How many characters (32 gives about 165 bits).
///
/// # Returns
///
/// The identifier.
///
/// # Examples
///
/// ```
/// let id = streamforge::random::alphanumeric(32);
/// assert_eq!(id.len(), 32);
/// ```
pub fn alphanumeric(len: usize) -> String {
    let mut hasher = RandomState::new().build_hasher();
    (0..len)
        .map(|i| {
            hasher.write_usize(i);
            // `as usize` cannot truncate here: the value is below 36.
            CHARS[(hasher.finish() % CHARS.len() as u64) as usize] as char
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_have_the_requested_length_and_alphabet() {
        let id = alphanumeric(32);

        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| CHARS.contains(&b)));
    }

    #[test]
    fn ids_differ_between_calls() {
        assert_ne!(alphanumeric(32), alphanumeric(32));
    }
}
