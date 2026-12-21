//! ULIDs for the sync engine: a 48-bit millisecond timestamp followed by 80
//! bits of randomness, Crockford base32, 26 characters.
//!
//! Two properties the engine relies on. Lexicographic order equals creation
//! order, so "the newest version of a path across devices" is a string
//! comparison with no server around to assign sequence numbers. And the
//! timestamp is recoverable from the id alone, so version listings and
//! retention need no sidecar index.

use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UlidError {
    #[error("system clock is set before the Unix epoch")]
    Clock,
    #[error("OS randomness unavailable: {0}")]
    Random(String),
}

pub const LEN: usize = 26;
const TIME_LEN: usize = 10;
const RAND_LEN: usize = 10;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// How far ahead of this device's clock an id from the remote may be and
/// still count. Wide, because the clock that is wrong may be this one; but
/// an id from the far future must not drag every device's ids along, since
/// retention and the history dates are read from them.
const MAX_AHEAD_MS: u64 = 365 * 24 * 60 * 60 * 1000;

/// Last id this process handed out or saw on a remote, so ids generated in
/// the same millisecond (or after a backwards clock step) still sort in issue
/// order, and a new version sorts after the one it replaces.
static LAST: LazyLock<Mutex<(u64, [u8; RAND_LEN])>> =
    LazyLock::new(|| Mutex::new((0, [0; RAND_LEN])));

/// A new ULID for the current instant. Monotonic within the process.
pub fn now() -> Result<String, UlidError> {
    let clock_ms = now_ms().ok_or(UlidError::Clock)?;
    let mut rand = [0u8; RAND_LEN];
    getrandom::fill(&mut rand).map_err(|e| UlidError::Random(e.to_string()))?;
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let mut ms = clock_ms;
    if ms <= last.0 {
        // Same millisecond, or the clock stepped back: keep the timestamp and
        // advance the random part, which preserves ordering either way.
        ms = last.0;
        rand = last.1;
        if !increment(&mut rand) {
            // Every id of this millisecond is used up.
            ms += 1;
        }
    }
    *last = (ms, rand);
    Ok(encode(ms, &rand))
}

/// Make the ids that follow greater than `id`, which another device wrote.
/// Without this a device whose clock is slow keeps writing versions older
/// than the ones it has seen, and every edit made on it loses.
pub fn observe(id: &str) {
    let (Some((ms, rand)), Some(clock_ms)) = (decode(id), now_ms()) else {
        return;
    };
    if ms > clock_ms.saturating_add(MAX_AHEAD_MS) {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if (ms, rand) > *last {
        *last = (ms, rand);
    }
}

/// Encode `ms` and 10 random bytes in canonical form.
pub fn encode(ms: u64, rand: &[u8; RAND_LEN]) -> String {
    let mut out = String::with_capacity(LEN);
    // 48 bits in 10 chars of 5 bits: the first char carries 2 zero bits.
    let time = ms & ((1u64 << 48) - 1);
    for i in 0..TIME_LEN {
        let shift = 5 * (TIME_LEN - 1 - i);
        out.push(ALPHABET[((time >> shift) & 0x1f) as usize] as char);
    }
    // 80 bits in 16 chars, most significant group first.
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for byte in rand.iter() {
        acc = (acc << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 0x1f) as usize] as char);
        }
        // Keep only the bits not yet emitted, so `acc` never grows past 16.
        acc &= (1 << bits) - 1;
    }
    out
}

/// Canonical form only: uppercase Crockford alphabet, exactly 26 characters.
/// Ids arrive from the remote, so anything else is rejected rather than
/// normalized (decoding `l` as `1` would make two strings compare as one id).
pub fn is_valid(s: &str) -> bool {
    s.len() == LEN && s.bytes().all(|b| ALPHABET.contains(&b))
}

/// The embedded millisecond timestamp.
pub fn timestamp_ms(s: &str) -> Option<u64> {
    if !is_valid(s) {
        return None;
    }
    let mut ms: u64 = 0;
    for b in s.as_bytes()[..TIME_LEN].iter() {
        let v = ALPHABET.iter().position(|a| a == b)? as u64;
        ms = (ms << 5) | v;
    }
    Some(ms)
}

/// The two parts of an id: the reverse of [`encode`].
fn decode(s: &str) -> Option<(u64, [u8; RAND_LEN])> {
    let ms = timestamp_ms(s)?;
    let mut rand = [0u8; RAND_LEN];
    let (mut acc, mut bits, mut at) = (0u32, 0u32, 0);
    for b in &s.as_bytes()[TIME_LEN..] {
        acc = (acc << 5) | ALPHABET.iter().position(|a| a == b)? as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            rand[at] = (acc >> bits) as u8;
            at += 1;
            acc &= (1 << bits) - 1;
        }
    }
    Some((ms, rand))
}

fn increment(rand: &mut [u8; RAND_LEN]) -> bool {
    for byte in rand.iter_mut().rev() {
        let (v, carried) = byte.overflowing_add(1);
        *byte = v;
        if !carried {
            return true;
        }
    }
    false
}

pub fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
}

#[cfg(test)]
#[path = "ulid_tests.rs"]
mod tests;
