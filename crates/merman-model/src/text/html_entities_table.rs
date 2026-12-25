//! Compact WHATWG HTML5 named character reference table.
//!
//! Packed from the WHATWG HTML Living Standard named character reference list
//! (2,231 entries, zero pointers/relocations).
//!
//! Layout of `html_entities.bin`:
//! - Partitioned into 52 sorted buckets by the first ASCII letter after `&`
//!   (`0..26` for `A..=Z`, `26..52` for `a..=z`), indexed by [`BUCKET_OFFSETS`].
//! - Each entry consists of:
//!   - 1-byte header: `((rest_len - 1) << 3) | (val_len - 1)` where `rest_len`
//!     is `1..=31` (key bytes after `&<first>`) and `val_len` is `1..=6` (UTF-8
//!     expansion bytes).
//!   - `rest_len` ASCII key bytes.
//!   - `val_len` UTF-8 value bytes.

pub(super) const ENTITY_MIN_LENGTH: usize = 3;
pub(super) const ENTITY_MAX_LENGTH: usize = 33;
pub(super) const BARE_ENTITY_MAX_LENGTH: usize = 7;

const DATA: &[u8] = include_bytes!("html_entities.bin");

const BUCKET_OFFSETS: [u16; 53] = [
    0, 217, 329, 768, 1588, 1873, 1974, 2208, 2333, 2596, 2653, 2716, 3578, 3662, 4930, 5217, 5430,
    5466, 6118, 6616, 6844, 7279, 7466, 7509, 7540, 7625, 7712, 8315, 9491, 10490, 11140, 11730,
    12096, 12618, 12902, 13385, 13450, 13531, 15090, 15456, 17177, 17682, 18320, 18419, 19459,
    20985, 21593, 22073, 22546, 22641, 22852, 22954, 23061,
];

#[inline]
fn bucket_index(first: u8) -> Option<usize> {
    match first {
        b'A'..=b'Z' => Some((first - b'A') as usize),
        b'a'..=b'z' => Some(26 + (first - b'a') as usize),
        _ => None,
    }
}

/// Looks up a named HTML5 character reference (including its leading `&`).
pub(super) fn lookup(entity: &[u8]) -> Option<&'static [u8]> {
    if entity.len() < ENTITY_MIN_LENGTH || entity.len() > ENTITY_MAX_LENGTH || entity[0] != b'&' {
        return None;
    }
    let idx = bucket_index(entity[1])?;
    let target = &entity[2..];
    let bucket = &DATA[BUCKET_OFFSETS[idx] as usize..BUCKET_OFFSETS[idx + 1] as usize];
    let mut pos = 0usize;
    while pos < bucket.len() {
        let header = bucket[pos];
        let key_len = ((header >> 3) as usize) + 1;
        let val_len = ((header & 0x07) as usize) + 1;
        let key_start = pos + 1;
        let val_start = key_start + key_len;
        let key = &bucket[key_start..val_start];
        match key.cmp(target) {
            std::cmp::Ordering::Equal => return Some(&bucket[val_start..val_start + val_len]),
            std::cmp::Ordering::Greater => return None,
            std::cmp::Ordering::Less => pos = val_start + val_len,
        }
    }
    None
}

#[cfg(test)]
pub(super) fn iter_entries() -> Vec<(Vec<u8>, &'static [u8])> {
    let mut entries = Vec::with_capacity(2_231);
    for idx in 0..52usize {
        let first = if idx < 26 {
            b'A' + idx as u8
        } else {
            b'a' + (idx - 26) as u8
        };
        let bucket = &DATA[BUCKET_OFFSETS[idx] as usize..BUCKET_OFFSETS[idx + 1] as usize];
        let mut pos = 0usize;
        while pos < bucket.len() {
            let header = bucket[pos];
            let key_len = ((header >> 3) as usize) + 1;
            let val_len = ((header & 0x07) as usize) + 1;
            let key_start = pos + 1;
            let val_start = key_start + key_len;
            let mut full = Vec::with_capacity(2 + key_len);
            full.push(b'&');
            full.push(first);
            full.extend_from_slice(&bucket[key_start..val_start]);
            entries.push((full, &bucket[val_start..val_start + val_len]));
            pos = val_start + val_len;
        }
    }
    entries
}
