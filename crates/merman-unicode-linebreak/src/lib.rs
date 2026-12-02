//! Implementation of the Line Breaking Algorithm described in [Unicode Standard Annex #14][UAX14].
//!
//! Given an input text, locates "line break opportunities", or positions appropriate for wrapping
//! lines when displaying text.
//!
//! # Example
//!
//! ```
//! use unicode_linebreak::{linebreaks, BreakOpportunity::{Mandatory, Allowed}};
//!
//! let text = "a b \nc";
//! assert!(linebreaks(text).eq([
//!     (2, Allowed),   // May break after first space
//!     (5, Mandatory), // Must break after line feed
//!     (6, Mandatory)  // Must break at end of text, so that there always is at least one LB
//! ]));
//! ```
//!
//! [UAX14]: https://www.unicode.org/reports/tr14/

#![no_std]
#![deny(missing_docs, missing_debug_implementations)]

/// The [Unicode version](https://www.unicode.org/versions/) used by the line breaking data.
pub const UNICODE_VERSION: (u8, u8, u8) = (15, 0, 0);

include!("shared.rs");
include!("tables.rs");

/// Returns the line break property of the specified code point.
///
/// # Examples
///
/// ```
/// use unicode_linebreak::{BreakClass, break_property};
/// assert_eq!(break_property(0x2CF3), BreakClass::Alphabetic);
/// ```
#[inline(always)]
pub fn break_property(codepoint: u32) -> BreakClass {
    const BMP_INDEX_LENGTH: u32 = BMP_LIMIT >> BMP_SHIFT;
    const OMITTED_BMP_INDEX_1_LENGTH: u32 = BMP_LIMIT >> SHIFT_1;

    let data_pos = if codepoint < BMP_LIMIT {
        let i = codepoint >> BMP_SHIFT;
        BREAK_PROP_TRIE_INDEX[i as usize] + (codepoint & (BMP_DATA_BLOCK_LENGTH - 1)) as u16
    } else if codepoint < BREAK_PROP_TRIE_HIGH_START {
        let i1 = codepoint >> SHIFT_1;
        let i2 = BREAK_PROP_TRIE_INDEX
            [(i1 + BMP_INDEX_LENGTH - OMITTED_BMP_INDEX_1_LENGTH) as usize]
            + ((codepoint >> SHIFT_2) & (INDEX_2_BLOCK_LENGTH - 1)) as u16;
        let i3_block = BREAK_PROP_TRIE_INDEX[i2 as usize];
        let i3_pos = ((codepoint >> SHIFT_3) & (INDEX_3_BLOCK_LENGTH - 1)) as u16;

        debug_assert!(i3_block & 0x8000 == 0, "18-bit indices are unexpected");
        let data_block = BREAK_PROP_TRIE_INDEX[(i3_block + i3_pos) as usize];
        data_block + (codepoint & (SMALL_DATA_BLOCK_LENGTH - 1)) as u16
    } else {
        return XX;
    };
    BREAK_PROP_TRIE_DATA[data_pos as usize]
}

/// Break opportunity type.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum BreakOpportunity {
    /// A line must break at this spot.
    Mandatory,
    /// A line is allowed to end at this spot.
    Allowed,
}

/// Returns an iterator over line break opportunities in the specified string.
///
/// Break opportunities are given as tuples of the byte index of the character succeeding the break
/// and the type.
///
/// Uses the default Line Breaking Algorithm with the tailoring that Complex-Context Dependent
/// (SA) characters get resolved to Ordinary Alphabetic and Symbol Characters (AL) regardless of
/// General_Category.
///
/// # Examples
///
/// ```
/// use unicode_linebreak::{linebreaks, BreakOpportunity::{Mandatory, Allowed}};
/// assert!(linebreaks("Hello world!").eq(vec![(6, Allowed), (12, Mandatory)]));
/// ```
pub fn linebreaks(s: &str) -> impl Iterator<Item = (usize, BreakOpportunity)> + Clone + '_ {
    linebreaks_iter(s.char_indices(), s.len())
}

/// An iterator over Unicode line break opportunities from a character-index iterator.
///
/// The Unicode state is retained across every input character, including characters that do not
/// create a break opportunity. This iterator is clonable whenever its input iterator is clonable.
#[derive(Clone, Debug)]
pub struct LineBreaks<I> {
    chars: I,
    len: usize,
    state: (u8, bool),
    finished: bool,
}

impl<I> LineBreaks<I> {
    /// Returns the underlying character-index iterator.
    ///
    /// This permits inspection of an input iterator's error or cancellation state. Advancing the
    /// input directly skips Unicode state transitions and should be avoided while using this
    /// line break iterator.
    pub fn get_mut(&mut self) -> &mut I {
        &mut self.chars
    }
}

impl<I: Iterator<Item = (usize, char)>> Iterator for LineBreaks<I> {
    type Item = (usize, BreakOpportunity);

    fn next(&mut self) -> Option<Self::Item> {
        use BreakOpportunity::{Allowed, Mandatory};

        while !self.finished {
            let (i, cls, codepoint) = match self.chars.next() {
                Some((i, c)) => (i, break_property(c as u32) as u8, c as u32),
                None => {
                    self.finished = true;
                    (self.len, eot, 0)
                }
            };
            // ZWJ is handled outside the table to reduce its size
            let (prev, after_zwj) = self.state;
            let val = PAIR_TABLE[prev as usize][cls as usize];
            let is_mandatory = val & MANDATORY_BREAK_BIT != 0;
            let is_break = (!after_zwj || is_mandatory)
                && (val & ALLOWED_BREAK_BIT != 0
                    || (cls == OP as u8 && allows_lb30_break_before_op(prev, codepoint)));
            self.state = (
                val & !(ALLOWED_BREAK_BIT | MANDATORY_BREAK_BIT),
                cls == BreakClass::ZeroWidthJoiner as u8,
            );

            if is_break {
                return Some((i, if is_mandatory { Mandatory } else { Allowed }));
            }
        }
        None
    }
}

fn allows_lb30_break_before_op(prev: u8, codepoint: u32) -> bool {
    // The generated table applies LB30 without considering East_Asian_Width. For AL, HL and NU,
    // LB30 is the sole rule preventing a break before OP. Its exception only changes the break
    // flag, so the opener still supplies the context for combining marks and later breaks.
    // When intersected with OP, these ranges select exactly F, W and H in Unicode 15.0.0's
    // EastAsianWidth.txt. Unicode 15.0.0 has two CP characters, ASCII ')' and ']', both narrow.
    (prev == AL as u8 || prev == HL as u8 || prev == NU as u8)
        && matches!(
            codepoint,
            0x2329 | 0x3008..=0x301d | 0xfe17 | 0xfe35..=0xfe5d | 0xff08..=0xff62
        )
}

impl<I: Iterator<Item = (usize, char)>> core::iter::FusedIterator for LineBreaks<I> {}

/// Returns line break opportunities for characters supplied by `chars`.
///
/// Each item must contain the UTF-8 byte index and character in input order; `len` is the total
/// input byte length used for the final mandatory end-of-text opportunity. The input iterator
/// need not implement [`Clone`], so it may perform cancellation checks before supplying a
/// character. If input ends early, callers must inspect its error state and discard the synthetic
/// end-of-text opportunity before using any resulting segments.
///
/// # Examples
///
/// ```
/// use unicode_linebreak::{linebreaks_iter, BreakOpportunity::{Mandatory, Allowed}};
/// let text = "Hello world!";
/// assert!(linebreaks_iter(text.char_indices(), text.len()).eq([(6, Allowed), (12, Mandatory)]));
/// ```
pub fn linebreaks_iter<I: Iterator<Item = (usize, char)>>(chars: I, len: usize) -> LineBreaks<I> {
    LineBreaks {
        chars,
        len,
        state: (sot, false),
        finished: false,
    }
}

/// Divides the string at the last index where further breaks do not depend on prior context.
///
/// The trivial index at `eot` is excluded.
///
/// A common optimization is to determine only the nearest line break opportunity before the first
/// character that would cause the line to become overfull, requiring backward traversal, of which
/// there are two approaches:
///
/// * Cache breaks from forward traversals
/// * Step backward and with `split_at_safe` find a pos to safely search forward from, repeatedly
///
/// # Examples
///
/// ```
/// use unicode_linebreak::{linebreaks, split_at_safe};
/// let s = "Not allowed to break within em dashes: — —";
/// let (prev, safe) = split_at_safe(s);
/// let n = prev.len();
/// assert!(linebreaks(safe).eq(linebreaks(s).filter_map(|(i, x)| i.checked_sub(n).map(|i| (i, x)))));
/// ```
pub fn split_at_safe(s: &str) -> (&str, &str) {
    let mut chars = s.char_indices().rev();
    let Some((mut cur_idx, mut cur_char)) = chars.next() else {
        return ("", "");
    };
    let mut cur_cls = break_property(cur_char as u32);
    for (prev_idx, prev_char) in chars {
        let prev_cls = break_property(prev_char as u32);
        if is_safe_split_boundary(prev_cls, cur_cls, cur_char) {
            return s.split_at(cur_idx);
        }
        cur_idx = prev_idx;
        cur_char = prev_char;
        cur_cls = prev_cls;
    }
    s.split_at(0)
}

fn is_safe_split_boundary(prev: BreakClass, cur: BreakClass, cur_char: char) -> bool {
    // Never start a split at stateful continuation classes (combining marks, joiners, regional
    // indicators) or between CR and LF.
    if matches!(cur, CM | ZWJ | RI) || (prev == CR && cur == LF) {
        return false;
    }
    // `is_safe_pair(prev, cur)` guarantees that the transition `(prev, cur)` is independent of all
    // context preceding `prev` and matches starting from `sot` at `prev`.
    if !is_safe_pair(prev, cur) {
        return false;
    }
    let state_mask = !(ALLOWED_BREAK_BIT | MANDATORY_BREAK_BIT);
    let prev_state = PAIR_TABLE[sot as usize][prev as usize] & state_mask;
    let val = PAIR_TABLE[prev_state as usize][cur as usize];
    let is_mandatory = val & MANDATORY_BREAK_BIT != 0;
    let is_break = (prev != ZWJ || is_mandatory)
        && (val & ALLOWED_BREAK_BIT != 0
            || (cur == OP && allows_lb30_break_before_op(prev_state, cur_char as u32)));
    // Starting `linebreaks(safe)` at `cur` suppresses any break before index 0 (LB2: `sot ×`), so
    // the split is only valid when there is no break between `prev` and `cur`.
    if is_break {
        return false;
    }
    let next_state = val & state_mask;
    let sot_state = PAIR_TABLE[sot as usize][cur as usize] & state_mask;
    next_state == sot_state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_works() {
        assert_eq!(break_property(0xA), BreakClass::LineFeed);
        assert_eq!(break_property(0xDB80), BreakClass::Surrogate);
        assert_eq!(break_property(0xe01ef), BreakClass::CombiningMark);
        assert_eq!(break_property(0x10ffff), BreakClass::Unknown);
    }

    #[test]
    fn preserves_unicode_context_and_mandatory_breaks() {
        use BreakOpportunity::{Allowed, Mandatory};

        assert!(linebreaks("a\u{0301}b").eq([(4, Mandatory)]));
        assert!(linebreaks("🇦🇧🇨🇩🇪").eq([(8, Allowed), (16, Allowed), (20, Mandatory)]));
        assert!(linebreaks("👩\u{200d}👩\u{200d}👧").eq([(18, Mandatory)]));
        assert!(linebreaks("123,456.789").eq([(11, Mandatory)]));
        assert!(linebreaks("a\r\nb").eq([(3, Mandatory), (4, Mandatory)]));
        assert!(linebreaks("각나").eq([(9, Allowed), (15, Mandatory)]));
        assert!(linebreaks("alpha\u{00ad}beta").eq([(7, Allowed), (11, Mandatory)]));
    }

    #[test]
    fn lb30_excludes_east_asian_open_punctuation() {
        use BreakOpportunity::{Allowed, Mandatory};

        for (text, offset) in [("ab（ク", 2), ("0〈", 1), ("א〈", 2), ("#\u{0308}｢a", 3)] {
            let expected = [(offset, Allowed), (text.len(), Mandatory)];
            assert!(linebreaks(text).eq(expected), "{text:?}");
            assert!(linebreaks_iter(text.char_indices(), text.len()).eq(expected));
        }

        for text in ["a(b", "0]b", "a\u{200d}（犬", "$（0", "\" （a"] {
            assert!(linebreaks(text).eq([(text.len(), Mandatory)]), "{text:?}");
        }
    }

    #[test]
    fn accepts_non_clone_input_and_keeps_clonable_string_api() {
        struct Characters<'a>(core::str::CharIndices<'a>);

        impl Iterator for Characters<'_> {
            type Item = (usize, char);

            fn next(&mut self) -> Option<Self::Item> {
                self.0.next()
            }
        }

        let text = "a b c";
        assert!(linebreaks_iter(Characters(text.char_indices()), text.len()).eq(linebreaks(text)));
        let mut breaks = linebreaks(text);
        assert_eq!(breaks.next(), Some((2, BreakOpportunity::Allowed)));
        assert!(breaks.clone().eq(breaks));
    }

    fn assert_split_at_safe_invariant(s: &str) {
        let (prev, safe) = split_at_safe(s);
        let n = prev.len();
        assert_eq!(
            prev.len() + safe.len(),
            s.len(),
            "split lost bytes for {s:?}"
        );
        assert_eq!(&s[..n], prev, "prev mismatch for {s:?}");
        assert_eq!(&s[n..], safe, "safe mismatch for {s:?}");
        if n > 0 {
            assert!(
                n < s.len(),
                "split must not return trivial eot index for {s:?}"
            );
            let first = safe.chars().next().expect("non-empty safe suffix");
            let first_cls = break_property(first as u32);
            assert!(
                !matches!(first_cls, CM | ZWJ | RI),
                "split_at_safe({s:?}) started safe suffix {safe:?} at stateful class {first_cls:?}"
            );
        }
        let expected = linebreaks(s).filter_map(|(i, x)| i.checked_sub(n).map(|i| (i, x)));
        assert!(
            linebreaks(safe).eq(expected),
            "suffix invariance violated for {s:?}: prev={prev:?}, safe={safe:?}"
        );
    }

    #[test]
    fn split_at_safe_preserves_suffix_invariance_on_counterexamples_and_edges() {
        for sample in [
            "",
            "a",
            "\u{0301}",
            "🇦",
            "\u{00a0}\u{0301}クa",
            "$\u{0301}（ク",
            "🇦🇧🇨a",
            "🇦🇧🇨🇩🇪a",
            "Not allowed to break within em dashes: — —",
            "a bcd",
            "a b c",
            "a\u{0301}b",
            "a\r\nb",
            "\r\n",
            "א-a",
            "א\u{0301}-a",
            "foo(bar)",
            "foo（bar）",
            "👩\u{200d}👩\u{200d}👧a",
            "\" (\u{0301}a) \"",
            "123,456.789",
        ] {
            assert_split_at_safe_invariant(sample);
            // Repeated backward traversal must remain sound and terminate.
            let mut cursor = sample;
            while !cursor.is_empty() {
                let (prev, _) = split_at_safe(cursor);
                assert_split_at_safe_invariant(cursor);
                if prev.is_empty() {
                    break;
                }
                assert!(prev.len() < cursor.len());
                cursor = prev;
            }
        }

        // Verify the 3 audit counterexamples do not produce spurious or missing breaks.
        assert_eq!(
            split_at_safe("\u{00a0}\u{0301}クa"),
            ("", "\u{00a0}\u{0301}クa")
        );
        assert_eq!(split_at_safe("$\u{0301}（ク"), ("$\u{0301}（", "ク"));
        assert_eq!(split_at_safe("$\u{0301}（"), ("", "$\u{0301}（"));
        assert_eq!(split_at_safe("🇦🇧🇨a"), ("", "🇦🇧🇨a"));
    }

    #[test]
    fn split_at_safe_preserves_suffix_invariance_across_combinatorial_and_random_inputs() {
        // Representative scalars covering GL, PR, OP (narrow + East Asian wide), CM, ZWJ, RI,
        // CL, CP, QU, HY, IS, NU, AL, ID, SP, HL, B2, BA, CR, LF.
        const ALPHABET: &[char] = &[
            '\u{00a0}', // GL
            '$',        // PR
            '(',        // OP (narrow)
            '（',       // OP (East Asian fullwidth)
            '\u{0301}', // CM
            '\u{200d}', // ZWJ
            '🇦',        // RI
            '}',        // CL
            ')',        // CP
            '"',        // QU
            '-',        // HY
            ',',        // IS
            '0',        // NU
            'a',        // AL
            'ク',       // ID
            ' ',        // SP
            'א',        // HL
            '—',        // B2
            '\t',       // BA
            '\r',       // CR
            '\n',       // LF
        ];

        // Exhaustive length 2..=3 combinations over the full 21-class representative alphabet
        // (21^2 + 21^3 = 9,702 strings).
        let mut buf = [0u8; 64];
        for &c0 in ALPHABET {
            let l0 = c0.encode_utf8(&mut buf[0..]).len();
            for &c1 in ALPHABET {
                let l1 = l0 + c1.encode_utf8(&mut buf[l0..]).len();
                let s2 = core::str::from_utf8(&buf[..l1]).unwrap();
                assert_split_at_safe_invariant(s2);
                for &c2 in ALPHABET {
                    let l2 = l1 + c2.encode_utf8(&mut buf[l1..]).len();
                    let s3 = core::str::from_utf8(&buf[..l2]).unwrap();
                    assert_split_at_safe_invariant(s3);
                }
            }
        }

        // Exhaustive length-4 combinations over the high-risk contextual subset (12^4 = 20,736).
        const CONTEXT_SUBSET: &[char] = &[
            '\u{00a0}', // GL
            '$',        // PR
            '（',       // OP (wide)
            '(',        // OP (narrow)
            '\u{0301}', // CM
            '\u{200d}', // ZWJ
            '🇦',        // RI
            'א',        // HL
            '-',        // HY
            'a',        // AL
            'ク',       // ID
            ' ',        // SP
        ];
        for &c0 in CONTEXT_SUBSET {
            let l0 = c0.encode_utf8(&mut buf[0..]).len();
            for &c1 in CONTEXT_SUBSET {
                let l1 = l0 + c1.encode_utf8(&mut buf[l0..]).len();
                for &c2 in CONTEXT_SUBSET {
                    let l2 = l1 + c2.encode_utf8(&mut buf[l1..]).len();
                    for &c3 in CONTEXT_SUBSET {
                        let l3 = l2 + c3.encode_utf8(&mut buf[l2..]).len();
                        let s4 = core::str::from_utf8(&buf[..l3]).unwrap();
                        assert_split_at_safe_invariant(s4);
                    }
                }
            }
        }

        // Deterministic xorshift64 fuzz over longer sequences (lengths 4..=15).
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next_u64 = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..4_000 {
            let len_chars = 4 + (next_u64() as usize % 12);
            let mut offset = 0;
            for _ in 0..len_chars {
                let ch = ALPHABET[next_u64() as usize % ALPHABET.len()];
                offset += ch.encode_utf8(&mut buf[offset..]).len();
            }
            let s = core::str::from_utf8(&buf[..offset]).unwrap();
            assert_split_at_safe_invariant(s);
        }
    }
}
