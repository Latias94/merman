//! Mermaid-compatible navigation URL normalization.
//!
//! URL normalization preserves the pinned sanitize-url behavior; SVG DOM URI admission remains
//! a separate representation-aware contract in the HTML sanitizer.

use merman_model::config::MermaidConfig;
use std::convert::Infallible;

pub const BLANK_URL: &str = "about:blank";

fn strip_ascii_matches_like(input: &str, match_len: fn(&[u8], usize) -> Option<usize>) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    let mut probe = 0usize;

    while probe < bytes.len() {
        if let Some(len) = match_len(bytes, probe) {
            out.push_str(&input[cursor..probe]);
            probe += len;
            cursor = probe;
            continue;
        }

        let Some(ch) = input[probe..].chars().next() else {
            break;
        };
        probe += ch.len_utf8();
    }

    out.push_str(&input[cursor..]);
    out
}

fn contains_ascii_match_like(input: &str, match_len: fn(&[u8], usize) -> Option<usize>) -> bool {
    let bytes = input.as_bytes();
    let mut probe = 0usize;

    while probe < bytes.len() {
        if match_len(bytes, probe).is_some() {
            return true;
        }

        let Some(ch) = input[probe..].chars().next() else {
            break;
        };
        probe += ch.len_utf8();
    }

    false
}

fn ascii_case_insensitive_starts_with(haystack: &[u8], start: usize, needle: &[u8]) -> bool {
    haystack
        .get(start..start + needle.len())
        .is_some_and(|candidate| {
            candidate
                .iter()
                .zip(needle)
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
        })
}

fn html_ctrl_entity_match_len(bytes: &[u8], start: usize) -> Option<usize> {
    if ascii_case_insensitive_starts_with(bytes, start, b"&newline;") {
        return Some(b"&newline;".len());
    }

    if ascii_case_insensitive_starts_with(bytes, start, b"&tab;") {
        return Some(b"&tab;".len());
    }

    None
}

fn strip_html_ctrl_entities_like(input: &str) -> String {
    strip_ascii_matches_like(input, html_ctrl_entity_match_len)
}

fn contains_html_ctrl_entity_like(input: &str) -> bool {
    contains_ascii_match_like(input, html_ctrl_entity_match_len)
}

fn whitespace_escape_chars_match_len(bytes: &[u8], start: usize) -> Option<usize> {
    let first_len = if bytes.get(start) == Some(&b'\\') {
        1
    } else if bytes.get(start..start + 3).is_some_and(|candidate| {
        candidate[0] == b'%' && candidate[1] == b'5' && matches!(candidate[2], b'c' | b'C')
    }) {
        3
    } else {
        return None;
    };

    let second = start + first_len;
    if matches!(bytes.get(second), Some(b'n' | b'r' | b't')) {
        return Some(first_len + 1);
    }

    let encoded_whitespace = bytes.get(second..second + 3).is_some_and(|candidate| {
        candidate[0] == b'%'
            && ((candidate[1] == b'6' && matches!(candidate[2], b'e' | b'E'))
                || (candidate[1] == b'7' && matches!(candidate[2], b'2' | b'4')))
    });
    if encoded_whitespace {
        return Some(first_len + 3);
    }

    None
}

fn strip_whitespace_escape_chars_like(input: &str) -> String {
    strip_ascii_matches_like(input, whitespace_escape_chars_match_len)
}

fn contains_whitespace_escape_chars_like(input: &str) -> bool {
    contains_ascii_match_like(input, whitespace_escape_chars_match_len)
}

fn is_ctrl_character_like(ch: char) -> bool {
    matches!(ch,
        '\u{0000}'..='\u{001F}'
        | '\u{007F}'..='\u{009F}'
        | '\u{2000}'..='\u{200D}'
        | '\u{FEFF}'
    )
}

fn strip_ctrl_characters_like(input: &str) -> String {
    input
        .chars()
        .filter(|&ch| !is_ctrl_character_like(ch))
        .collect()
}

fn contains_ctrl_characters_like(input: &str) -> bool {
    input.chars().any(is_ctrl_character_like)
}

fn is_ascii_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn decode_html_characters_like(input: &str) -> String {
    let without_ctrl = strip_ctrl_characters_like(input);

    let bytes = without_ctrl.as_bytes();
    let mut out = String::with_capacity(without_ctrl.len());

    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' && i + 1 < bytes.len() && bytes[i + 1] == b'#' {
            let mut j = i + 2;
            while j < bytes.len() && is_ascii_word_byte(bytes[j]) {
                j += 1;
            }
            if j > i + 2 {
                let dec = &without_ctrl[i + 2..j];
                let value = dec.parse::<u32>().unwrap_or(0);
                let value = value & 0xFFFF;
                out.push(char::from_u32(value).unwrap_or('\u{0000}'));

                i = j;
                if i < bytes.len() && bytes[i] == b';' {
                    i += 1;
                }
                continue;
            }
        }

        let Some(ch) = without_ctrl.get(i..).and_then(|rest| rest.chars().next()) else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn decode_uri_component_like(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());

    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return input.to_string();
            }
            let hi = bytes[i + 1];
            let lo = bytes[i + 2];
            let Some(hi) = from_hex_byte(hi) else {
                return input.to_string();
            };
            let Some(lo) = from_hex_byte(lo) else {
                return input.to_string();
            };
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn from_hex_byte(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn contains_html_entity_like(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'&' && bytes[i + 1] == b'#' && is_ascii_word_byte(bytes[i + 2]) {
            return true;
        }
        i += 1;
    }
    false
}

fn url_scheme_like(input: &str) -> Option<&str> {
    let lower = input.to_ascii_lowercase();

    let last_colon = input.rfind(':');
    let last_entity = lower.rfind("&colon;");

    let mut best_end = None::<usize>;

    if let Some(idx) = last_colon {
        best_end = Some(idx + 1);
    }

    if let Some(idx) = last_entity {
        let end = idx + "&colon;".len();
        if best_end.is_none_or(|cur| end > cur) {
            best_end = Some(end);
        }
    }

    best_end.map(|end| &input[..end])
}

fn is_invalid_protocol_like(url_scheme: &str) -> bool {
    let lower = url_scheme.to_ascii_lowercase();
    let trimmed = lower.trim();
    let trimmed = trimmed.trim_start_matches(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'));

    trimmed.starts_with("javascript")
        || trimmed.starts_with("data")
        || trimmed.starts_with("vbscript")
}

pub fn sanitize_url(url: &str) -> String {
    match sanitize_url_with_checkpoints(url, || Ok::<(), Infallible>(())) {
        Ok(url) => url,
        Err(error) => match error {},
    }
}

/// Normalizes a navigation URL and polls the caller between decoding rounds.
#[doc(hidden)]
pub fn sanitize_url_with_checkpoints<E>(
    url: &str,
    mut checkpoint: impl FnMut() -> Result<(), E>,
) -> Result<String, E> {
    // Ported to match `@braintree/sanitize-url@7.1.2` behavior (Mermaid 11.16 dependency).
    // The 7.1.2 runtime source is unchanged from 7.1.1; the upstream vectors remain applicable.
    checkpoint()?;
    if url.is_empty() {
        return Ok(BLANK_URL.to_owned());
    }

    let mut decoded_url = decode_uri_component_like(url.trim());

    const MAX_DECODE_ROUNDS: usize = 32;
    for round in 1..=MAX_DECODE_ROUNDS {
        checkpoint()?;
        decoded_url = decode_html_characters_like(&decoded_url);
        decoded_url = strip_html_ctrl_entities_like(&decoded_url);
        decoded_url = strip_ctrl_characters_like(&decoded_url);
        decoded_url = strip_whitespace_escape_chars_like(&decoded_url);
        decoded_url = decoded_url.trim().to_string();
        decoded_url = decode_uri_component_like(&decoded_url);

        let chars_to_decode = contains_ctrl_characters_like(&decoded_url)
            || contains_html_entity_like(&decoded_url)
            || contains_html_ctrl_entity_like(&decoded_url)
            || contains_whitespace_escape_chars_like(&decoded_url);

        if !chars_to_decode {
            break;
        }
        if round == MAX_DECODE_ROUNDS {
            return Ok(BLANK_URL.to_owned());
        }
    }

    checkpoint()?;
    let sanitized_url = decoded_url;
    if sanitized_url.is_empty() {
        return Ok(BLANK_URL.to_owned());
    }

    if matches!(sanitized_url.as_bytes().first(), Some(b'.' | b'/')) {
        return Ok(sanitized_url);
    }

    let trimmed_url = sanitized_url.trim_start();
    let Some(url_scheme) = url_scheme_like(trimmed_url) else {
        return Ok(sanitized_url);
    };

    let url_scheme = url_scheme.to_ascii_lowercase();
    let url_scheme = url_scheme.trim();

    if is_invalid_protocol_like(url_scheme) {
        return Ok(BLANK_URL.to_owned());
    }

    let back_sanitized = trimmed_url.replace('\\', "/");

    if url_scheme == "mailto:" || url_scheme.contains("://") {
        return Ok(back_sanitized);
    }

    if url_scheme == "http:" || url_scheme == "https:" {
        let Some(normalized) = normalize_http_url(&back_sanitized) else {
            return Ok(BLANK_URL.to_owned());
        };
        return Ok(normalized);
    }

    Ok(back_sanitized)
}

/// Deterministic WHATWG-compatible HTTP(S) URL normalizer without ICU4X/IDNA runtime tables.
///
/// Validates syntax, lowercases scheme and host, resolves dot segments, canonicalizes IPv4 and
/// non-ASCII IDN labels via Punycode, and applies WHATWG percent-encoding for path, query,
/// fragment, and userinfo components.
fn normalize_http_url(input: &str) -> Option<String> {
    let trimmed = input.trim_matches(|ch: char| ch <= '\u{0020}');
    let cleaned_storage;
    let cleaned = if trimmed.contains(['\t', '\n', '\r']) {
        cleaned_storage = trimmed
            .chars()
            .filter(|&ch| !matches!(ch, '\t' | '\n' | '\r'))
            .collect::<String>();
        cleaned_storage.as_str()
    } else {
        trimmed
    };

    let (scheme, default_port, after_scheme) = if cleaned
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http:"))
    {
        ("http", 80u16, &cleaned[5..])
    } else if cleaned
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https:"))
    {
        ("https", 443u16, &cleaned[6..])
    } else {
        return None;
    };

    let after_slashes = after_scheme.trim_start_matches('/');
    let authority_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    let authority = &after_slashes[..authority_end];
    let remainder = &after_slashes[authority_end..];

    let (userinfo, host_port) = match authority.rfind('@') {
        Some(at) => (Some(&authority[..at]), &authority[at + 1..]),
        None => (None, authority),
    };

    if host_port.is_empty() || host_port.starts_with('[') {
        return None;
    }

    let (host_raw, port) = match host_port.rfind(':') {
        Some(colon) => {
            let port_str = &host_port[colon + 1..];
            let port = if port_str.is_empty() {
                None
            } else {
                if !port_str.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let parsed = port_str.parse::<u16>().ok()?;
                (parsed != default_port).then_some(parsed)
            };
            (&host_port[..colon], port)
        }
        None => (host_port, None),
    };

    let normalized_host = normalize_host(host_raw)?;

    let (before_frag, fragment) = match remainder.find('#') {
        Some(hash) => (&remainder[..hash], Some(&remainder[hash + 1..])),
        None => (remainder, None),
    };
    let (path_raw, query) = match before_frag.find('?') {
        Some(q) => (&before_frag[..q], Some(&before_frag[q + 1..])),
        None => (before_frag, None),
    };

    let mut out = String::with_capacity(cleaned.len() + 8);
    out.push_str(scheme);
    out.push_str("://");

    if let Some(userinfo) = userinfo {
        match userinfo.find(':') {
            Some(colon) => {
                let user = &userinfo[..colon];
                let pass = &userinfo[colon + 1..];
                percent_encode_into(&mut out, user, is_userinfo_percent_encode);
                if !pass.is_empty() {
                    out.push(':');
                    percent_encode_into(&mut out, pass, is_userinfo_percent_encode);
                }
                if !user.is_empty() || !pass.is_empty() {
                    out.push('@');
                }
            }
            None => {
                if !userinfo.is_empty() {
                    percent_encode_into(&mut out, userinfo, is_userinfo_percent_encode);
                    out.push('@');
                }
            }
        }
    }

    out.push_str(&normalized_host);
    if let Some(port) = port {
        use std::fmt::Write as _;
        let _ = write!(out, ":{port}");
    }

    normalize_path_into(&mut out, path_raw);

    if let Some(query) = query {
        out.push('?');
        percent_encode_into(&mut out, query, is_special_query_percent_encode);
    }

    if let Some(fragment) = fragment {
        out.push('#');
        percent_encode_into(&mut out, fragment, is_fragment_percent_encode);
    }

    Some(out)
}

fn is_forbidden_domain_char(ch: char) -> bool {
    ch <= '\u{001F}'
        || matches!(
            ch,
            ' ' | '#'
                | '%'
                | '/'
                | ':'
                | '<'
                | '>'
                | '?'
                | '@'
                | '['
                | '\\'
                | ']'
                | '^'
                | '|'
                | '\u{007F}'
        )
}

fn percent_decode_host(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (from_hex_byte(bytes[i + 1]), from_hex_byte(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn normalize_host(host_raw: &str) -> Option<String> {
    if host_raw.is_empty() {
        return None;
    }
    let decoded = percent_decode_host(host_raw)?;
    if decoded.is_empty() || decoded.chars().any(is_forbidden_domain_char) {
        return None;
    }

    let domain = if decoded.is_ascii() {
        decoded.to_ascii_lowercase()
    } else {
        encode_idna_domain(&decoded)?
    };

    if domain.is_empty() || domain.chars().any(is_forbidden_domain_char) {
        return None;
    }

    if ends_in_a_number(&domain) {
        return parse_ipv4_host(&domain);
    }

    Some(domain)
}

fn encode_idna_domain(domain: &str) -> Option<String> {
    let mut labels = Vec::new();
    for raw_label in domain.split(['.', '\u{3002}', '\u{FF0E}', '\u{FF61}']) {
        if raw_label.is_ascii() {
            let lower = raw_label.to_ascii_lowercase();
            if lower.contains(|ch: char| is_forbidden_domain_char(ch)) {
                return None;
            }
            labels.push(lower);
        } else {
            let lowered: String = raw_label.chars().flat_map(char::to_lowercase).collect();
            if lowered.chars().any(is_forbidden_domain_char) {
                return None;
            }
            if lowered.is_ascii() {
                labels.push(lowered);
            } else {
                let encoded = punycode_encode(&lowered)?;
                labels.push(format!("xn--{encoded}"));
            }
        }
    }
    Some(labels.join("."))
}

fn punycode_encode(input: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;
    const INITIAL_BIAS: u32 = 72;
    const INITIAL_N: u32 = 128;

    fn adapt(mut delta: u32, num_points: u32, first_time: bool) -> u32 {
        delta = if first_time { delta / DAMP } else { delta / 2 };
        delta += delta / num_points;
        let mut k = 0;
        while delta > ((BASE - TMIN) * TMAX) / 2 {
            delta /= BASE - TMIN;
            k += BASE;
        }
        k + ((BASE - TMIN + 1) * delta) / (delta + SKEW)
    }

    fn encode_digit(d: u32) -> char {
        if d < 26 {
            (b'a' + d as u8) as char
        } else {
            (b'0' + (d - 26) as u8) as char
        }
    }

    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    for &ch in &chars {
        if ch.is_ascii() {
            out.push(ch);
        }
    }
    let basic_len = out.len() as u32;
    let mut handled = basic_len;
    if basic_len > 0 {
        out.push('-');
    }

    let mut n = INITIAL_N;
    let mut delta = 0u32;
    let mut bias = INITIAL_BIAS;
    let total = chars.len() as u32;

    while handled < total {
        let m = chars
            .iter()
            .copied()
            .map(u32::from)
            .filter(|&cp| cp >= n)
            .min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;

        for &ch in &chars {
            let cp = u32::from(ch);
            if cp < n {
                delta = delta.checked_add(1)?;
            } else if cp == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        TMIN
                    } else if k >= bias + TMAX {
                        TMAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    out.push(encode_digit(t + ((q - t) % (BASE - t))));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(encode_digit(q));
                bias = adapt(delta, handled + 1, handled == basic_len);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n = n.checked_add(1)?;
    }
    Some(out)
}

fn ends_in_a_number(domain: &str) -> bool {
    let mut parts: Vec<&str> = domain.split('.').collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    let Some(&last) = parts.last() else {
        return false;
    };
    if last.is_empty() {
        return false;
    }
    if last.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    parse_ipv4_number(last).is_some()
}

fn parse_ipv4_number(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (radix, digits) =
        if let Some(rest) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if rest.is_empty() {
                return Some(0);
            }
            (16, rest)
        } else if part.len() > 1 && part.starts_with('0') {
            (8, &part[1..])
        } else {
            (10, part)
        };
    if !digits.bytes().all(|b| match radix {
        16 => b.is_ascii_hexdigit(),
        8 => matches!(b, b'0'..=b'7'),
        _ => b.is_ascii_digit(),
    }) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

fn parse_ipv4_host(domain: &str) -> Option<String> {
    let mut parts: Vec<&str> = domain.split('.').collect();
    if parts.last() == Some(&"") {
        if parts.len() > 1 {
            parts.pop();
        } else {
            return None;
        }
    }
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut numbers = Vec::with_capacity(parts.len());
    for part in parts {
        numbers.push(parse_ipv4_number(part)?);
    }
    for &n in &numbers[..numbers.len() - 1] {
        if n > 255 {
            return None;
        }
    }
    let last = *numbers.last()?;
    let shift = 8u32 * (5 - numbers.len() as u32);
    if last >= (1u64 << shift) {
        return None;
    }
    let mut ipv4 = last;
    for (idx, &n) in numbers[..numbers.len() - 1].iter().enumerate() {
        ipv4 += n << (8 * (3 - idx));
    }
    let [a, b, c, d] = (ipv4 as u32).to_be_bytes();
    Some(format!("{a}.{b}.{c}.{d}"))
}

fn is_single_dot_segment(seg: &str) -> bool {
    seg == "." || seg.eq_ignore_ascii_case("%2e")
}

fn is_double_dot_segment(seg: &str) -> bool {
    seg == ".."
        || seg.eq_ignore_ascii_case(".%2e")
        || seg.eq_ignore_ascii_case("%2e.")
        || seg.eq_ignore_ascii_case("%2e%2e")
}

fn normalize_path_into(out: &mut String, path_raw: &str) {
    let trimmed = path_raw.strip_prefix('/').unwrap_or(path_raw);
    if trimmed.is_empty() {
        out.push('/');
        return;
    }

    let raw_segments: Vec<&str> = trimmed.split('/').collect();
    let last_idx = raw_segments.len() - 1;
    let mut segments: Vec<String> = Vec::with_capacity(raw_segments.len());

    for (idx, &seg) in raw_segments.iter().enumerate() {
        if is_double_dot_segment(seg) {
            segments.pop();
            if idx == last_idx {
                segments.push(String::new());
            }
        } else if is_single_dot_segment(seg) {
            if idx == last_idx {
                segments.push(String::new());
            }
        } else {
            let mut encoded = String::with_capacity(seg.len());
            percent_encode_into(&mut encoded, seg, is_path_percent_encode);
            segments.push(encoded);
        }
    }

    out.push('/');
    for (idx, seg) in segments.iter().enumerate() {
        if idx > 0 {
            out.push('/');
        }
        out.push_str(seg);
    }
}

fn is_c0_or_non_ascii(b: u8) -> bool {
    b <= 0x1F || b > 0x7E
}

fn is_fragment_percent_encode(b: u8) -> bool {
    is_c0_or_non_ascii(b) || matches!(b, b' ' | b'"' | b'<' | b'>' | b'`')
}

fn is_special_query_percent_encode(b: u8) -> bool {
    is_c0_or_non_ascii(b) || matches!(b, b' ' | b'"' | b'#' | b'<' | b'>' | b'\'')
}

fn is_path_percent_encode(b: u8) -> bool {
    is_fragment_percent_encode(b) || matches!(b, b'#' | b'?' | b'{' | b'}')
}

fn is_userinfo_percent_encode(b: u8) -> bool {
    is_path_percent_encode(b)
        || matches!(
            b,
            b'/' | b':' | b';' | b'=' | b'@' | b'[' | b'\\' | b']' | b'^' | b'|'
        )
}

fn percent_encode_into(out: &mut String, input: &str, should_encode: fn(u8) -> bool) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in input.as_bytes() {
        if should_encode(b) {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        } else {
            out.push(b as char);
        }
    }
}

pub fn format_url(link_str: &str, config: &MermaidConfig) -> Option<String> {
    match format_url_with_checkpoints(link_str, config, || Ok::<(), Infallible>(())) {
        Ok(url) => url,
        Err(error) => match error {},
    }
}

pub use crate::is_relative_navigation_url;

/// Applies the Mermaid link policy with the caller's cancellation observer.
#[doc(hidden)]
pub fn format_url_with_checkpoints<E>(
    link_str: &str,
    config: &MermaidConfig,
    mut checkpoint: impl FnMut() -> Result<(), E>,
) -> Result<Option<String>, E> {
    let url = link_str.trim();
    if url.is_empty() {
        return Ok(None);
    }
    let security_level = config.get_str("securityLevel");
    if security_level == Some("loose") {
        checkpoint()?;
        return Ok(Some(url.to_owned()));
    }
    let sanitized = sanitize_url_with_checkpoints(url, checkpoint)?;
    if security_level == Some("stricter") && !is_relative_navigation_url(&sanitized) {
        return Ok(None);
    }
    Ok(Some(sanitized))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn format_url_matches_mermaid_utils_spec() {
        let url = "https://mermaid-js.github.io/mermaid/#/";
        let cfg_loose = MermaidConfig::from_value(json!({ "securityLevel": "loose" }));
        let cfg_strict = MermaidConfig::from_value(json!({ "securityLevel": "strict" }));
        assert_eq!(format_url(url, &cfg_loose).as_deref(), Some(url));
        assert_eq!(format_url(url, &cfg_strict).as_deref(), Some(url));

        let anchor = "#interaction";
        assert_eq!(format_url(anchor, &cfg_loose).as_deref(), Some(anchor));
        assert_eq!(format_url(anchor, &cfg_strict).as_deref(), Some(anchor));

        let mailto = "mailto:user@user.user";
        assert_eq!(format_url(mailto, &cfg_loose).as_deref(), Some(mailto));
        assert_eq!(format_url(mailto, &cfg_strict).as_deref(), Some(mailto));

        let other = "notes://do-your-thing/id";
        assert_eq!(format_url(other, &cfg_loose).as_deref(), Some(other));
        assert_eq!(format_url(other, &cfg_strict).as_deref(), Some(other));

        let js = r#"javascript:alert("test")"#;
        assert_eq!(format_url(js, &cfg_loose).as_deref(), Some(js));
        assert_eq!(format_url(js, &cfg_strict).as_deref(), Some("about:blank"));
    }

    #[test]
    fn stricter_format_url_and_relative_navigation_check() {
        let cfg_stricter = MermaidConfig::from_value(json!({ "securityLevel": "stricter" }));
        for allowed in [
            "/docs/guide",
            "./sibling.html",
            "./dir:with-colon/page",
            "../parent?x=1&y=2#top",
            "#section",
            "?query=1",
            "page.html",
        ] {
            assert!(is_relative_navigation_url(allowed), "{allowed:?}");
            assert_eq!(
                format_url(allowed, &cfg_stricter).as_deref(),
                Some(allowed),
                "{allowed:?}"
            );
        }
        for rejected in [
            "",
            "   ",
            "https://example.test/page",
            "http://example.test",
            "mailto:user@example.test",
            "javascript:alert(1)",
            "data:text/html,<script>",
            "about:blank",
            "foo:bar",
            "//evil.example/path",
            r"/\evil.example",
            r"\evil.example",
            "/has space",
            "\u{feff}//evil.example",
            "\u{00a0}//evil.example",
        ] {
            assert!(!is_relative_navigation_url(rejected), "{rejected:?}");
            assert_eq!(format_url(rejected, &cfg_stricter), None, "{rejected:?}");
        }
        // Raw control characters are rejected by `is_relative_navigation_url` directly;
        // `format_url` runs `sanitize_url` first, stripping `\t` before checking relativity.
        assert!(!is_relative_navigation_url("/has\ttab"));
        assert_eq!(
            format_url("/has\ttab", &cfg_stricter).as_deref(),
            Some("/hastab")
        );
        assert_eq!(format_url("/\t/evil.example", &cfg_stricter), None);
        assert_eq!(format_url("java\tscript:alert(1)", &cfg_stricter), None);
        // Decimal HTML entities and percent-encoding decode during sanitization before the
        // relative check (`@braintree/sanitize-url` strips hex entities like `&#x3a;`, while
        // `merman-render-core::svg_security` decodes and rejects hex entities on SVG attributes).
        for encoded in [
            "https&#58;//evil.example",
            "&#47;&#47;evil.example",
            "javascript&#58;alert(1)",
            "https%3A//evil.example",
            "%2f%2fevil.example",
        ] {
            assert_eq!(format_url(encoded, &cfg_stricter), None, "{encoded:?}");
        }
        assert_eq!(
            format_url("https&#x3a;//evil.example", &cfg_stricter).as_deref(),
            Some("https//evil.example")
        );
    }

    #[test]
    fn sanitize_url_named_control_entity_scanner_matches_upstream_regex_shape() {
        assert_eq!(
            strip_html_ctrl_entities_like("a&NewLine;b&tab;c&TAB;d&newline;e"),
            "abcde"
        );
        assert_eq!(strip_html_ctrl_entities_like("&newlines;"), "&newlines;");
        assert!(contains_html_ctrl_entity_like("https://x.test&NewLine;/ok"));
        assert!(!contains_html_ctrl_entity_like(
            "https://x.test&newlines;/ok"
        ));
    }

    #[test]
    fn sanitize_url_whitespace_escape_scanner_matches_upstream_regex_shape() {
        assert_eq!(
            strip_whitespace_escape_chars_like(r"a\nb\rc\td\%6Ee\%72f\%74g"),
            "abcdefg"
        );
        assert_eq!(
            strip_whitespace_escape_chars_like(r"a%5cnb%5C%72c%5C%6Ed"),
            "abcd"
        );
        assert_eq!(
            strip_whitespace_escape_chars_like(r"a\Nb%5CTc%5C%6Fd"),
            r"a\Nb%5CTc%5C%6Fd"
        );
        assert!(contains_whitespace_escape_chars_like(r"javascrip%5Ctt"));
        assert!(!contains_whitespace_escape_chars_like(r"javascrip%5CTt"));
    }

    #[test]
    fn sanitize_url_matches_braintree_sanitize_url_7_1_2() {
        assert_eq!(
            sanitize_url("http://example.com/path/to:something"),
            "http://example.com/path/to:something"
        );
        assert_eq!(
            sanitize_url("http://example.com:4567/path/to:something"),
            "http://example.com:4567/path/to:something"
        );
        assert_eq!(sanitize_url("https://example.com"), "https://example.com/");
        assert_eq!(
            sanitize_url("https://example.com:4567/path/to:something"),
            "https://example.com:4567/path/to:something"
        );
        assert_eq!(sanitize_url("./path/to/my.json"), "./path/to/my.json");
        assert_eq!(sanitize_url("/path/to/my.json"), "/path/to/my.json");
        assert_eq!(
            sanitize_url("//google.com/robots.txt"),
            "//google.com/robots.txt"
        );
        assert_eq!(sanitize_url("www.example.com"), "www.example.com");
        assert_eq!(
            sanitize_url("com.braintreepayments.demo://example"),
            "com.braintreepayments.demo://example"
        );
        assert_eq!(
            sanitize_url("mailto:test@example.com?subject=hello+world"),
            "mailto:test@example.com?subject=hello+world"
        );
        assert_eq!(
            sanitize_url("www.example.com/with-芍cc那nt?"),
            "www.example.com/with-芍cc那nt?"
        );
        assert_eq!(
            sanitize_url("www.example.com/抖抉找.把扳扮我扮抗我邦每"),
            "www.example.com/抖抉找.把扳扮我扮抗我邦每"
        );
        assert_eq!(
            sanitize_url("www.example.com/\u{200D}\u{0000}\u{001F}\u{0000}\u{001F}\u{FEFF}foo"),
            "www.example.com/foo"
        );
        assert_eq!(sanitize_url(""), BLANK_URL);
        assert_eq!(
            sanitize_url("   http://example.com/path/to:something    "),
            "http://example.com/path/to:something"
        );
        assert_eq!(
            sanitize_url("https://example.com&NewLine;&NewLine;/something"),
            "https://example.com/something"
        );

        // all these decode to `javascript:alert('xss');`
        let attack_vectors = [
            "&#0000106&#0000097&#0000118&#0000097&#0000115&#0000099&#0000114&#0000105&#0000112&#0000116&#0000058&#0000097&#0000108&#0000101&#0000114&#0000116&#0000040&#0000039&#0000088&#0000083&#0000083&#0000039&#0000041",
            "&#106;&#97;&#118;&#97;&#115;&#99;&#114;&#105;&#112;&#116;&#58;&#97;&#108;&#101;&#114;&#116;&#40;&#39;&#88;&#83;&#83;&#39;&#41;",
            "&#x6A&#x61&#x76&#x61&#x73&#x63&#x72&#x69&#x70&#x74&#x3A&#x61&#x6C&#x65&#x72&#x74&#x28&#x27&#x58&#x53&#x53&#x27&#x29",
            "jav&#x09;ascript:alert('XSS');",
            " &#14; javascript:alert('XSS');",
            "javasc&Tab;ript: alert('XSS');",
            "javasc&#\u{0000}x09;ript:alert(1)",
            "java&#38;&#38;&#35;78&#59;ewLine&#38;newline&#59;&#59;script&#58;alert&#40;&#39;XSS&#39;&#41;",
            "java&&#78;ewLine&newline;;script:alert('XSS')",
        ];
        for v in attack_vectors {
            assert_eq!(sanitize_url(v), BLANK_URL);
        }

        assert_eq!(
            sanitize_url(
                "&#104;&#116;&#116;&#112;&#115;&#0000058//&#101;&#120;&#97;&#109;&#112;&#108;&#101;&#46;&#99;&#111;&#109;/&#0000106&#0000097&#0000118&#0000097&#0000115&#0000099&#0000114&#0000105&#0000112&#0000116&#0000058&#0000097&#0000108&#0000101&#0000114&#0000116&#0000040&#0000039&#0000088&#0000083&#0000083&#0000039&#0000041"
            ),
            "https://example.com/javascript:alert('XSS')"
        );

        let whitespace_escape_vectors = [
            "javascri\npt:alert('xss')",
            "javascri\rpt:alert('xss')",
            "javascri\tpt:alert('xss')",
            "javascrip\\%74t:alert('XSS')",
            "javascrip%5c%72t:alert()",
            "javascrip%5Ctt:alert()",
            "javascrip%255Ctt:alert()",
            "javascrip%25%35Ctt:alert()",
            "javascrip%25%35%43tt:alert()",
            "javascrip%25%32%35%25%33%35%25%34%33rt:alert()",
            "javascrip%255Crt:alert('%25xss')",
        ];
        for v in whitespace_escape_vectors {
            assert_eq!(sanitize_url(v), BLANK_URL);
        }

        let backslash_prefixed_vectors = [
            "\u{000C}javascript:alert()",
            "\u{000B}javascript:alert()",
            "\tjavascript:alert()",
            "\njavascript:alert()",
            "\rjavascript:alert()",
            "\u{0000}javascript:alert()",
            "\u{0001}javascript:alert()",
        ];
        for v in backslash_prefixed_vectors {
            assert_eq!(sanitize_url(v), BLANK_URL);
        }

        assert_eq!(
            sanitize_url("\\j\\av\\a\\s\\cript:alert()"),
            "/j/av/a/s/cript:alert()"
        );

        for protocol in ["javascript", "data", "vbscript"] {
            assert_eq!(
                sanitize_url(&format!("{protocol}:alert(document.domain)")),
                BLANK_URL
            );
            assert_eq!(
                sanitize_url(&format!("not_{protocol}:alert(document.domain)")),
                format!("not_{protocol}:alert(document.domain)")
            );
            assert_eq!(
                sanitize_url(&format!("&!*{protocol}:alert(document.domain)")),
                BLANK_URL
            );
            assert_eq!(
                sanitize_url(&format!("{protocol}&colon;alert(document.domain)")),
                BLANK_URL
            );
            assert_eq!(
                sanitize_url(&format!("{protocol}&COLON;alert(document.domain)")),
                BLANK_URL
            );

            let mixed = protocol
                .chars()
                .enumerate()
                .map(|(idx, ch)| {
                    if idx % 2 == 0 {
                        ch.to_ascii_uppercase()
                    } else {
                        ch
                    }
                })
                .collect::<String>();
            assert_eq!(
                sanitize_url(&format!("{mixed}:alert(document.domain)")),
                BLANK_URL
            );

            let mut with_ctrl = String::new();
            for (idx, ch) in protocol.chars().enumerate() {
                if idx == 1 {
                    with_ctrl.push(ch);
                    with_ctrl.push_str("%EF%BB%BF%EF%BB%BF");
                } else if idx == 2 {
                    with_ctrl.push(ch);
                    with_ctrl.push_str("%e2%80%8b");
                } else {
                    with_ctrl.push(ch);
                }
            }
            let decoded = decode_uri_component_like(&format!("{with_ctrl}:alert(document.domain)"));
            assert_eq!(sanitize_url(&decoded), BLANK_URL);

            let decoded = decode_uri_component_like(&format!(
                "%20%20%20%20{protocol}:alert(document.domain)"
            ));
            assert_eq!(sanitize_url(&decoded), BLANK_URL);

            assert_eq!(
                sanitize_url(&format!("    {protocol}:alert(document.domain)")),
                BLANK_URL
            );

            assert_eq!(
                sanitize_url(&format!("http://example.com#{protocol}:foo")),
                format!("http://example.com#{protocol}:foo")
            );
        }
    }

    #[test]
    fn normalize_http_url_matches_reference_url_crate_across_whatwg_vectors() {
        fn reference(input: &str) -> Option<String> {
            let mut parsed = ::url::Url::parse(input).ok()?;
            let scheme = parsed.scheme().to_ascii_lowercase();
            let _ = parsed.set_scheme(&scheme);
            if let Some(host) = parsed.host_str() {
                let lower_host = host.to_ascii_lowercase();
                let _ = parsed.set_host(Some(&lower_host));
            }
            Some(parsed.to_string())
        }

        let cases = [
            "http://example.com",
            "https://example.com",
            "HTTPS://EXAMPLE.COM/Path/To/Page?A=1&b=two#Sec",
            "http://example.com/",
            "http://example.com/a/b/c",
            "http://example.com/a/./b/../c",
            "http://example.com/a/b/..",
            "http://example.com/a/b/.",
            "http://example.com/%2e/%2e%2e/x",
            "http://example.com/../../x",
            "http://example.com?q=1",
            "http://example.com#frag",
            "http://example.com/hello world?q=a'b\"c<d>#e `f`",
            "https://example.com/中文/path?k=值#锚",
            "http://user@EXAMPLE.COM/page",
            "http://user%20name@EXAMPLE.COM/page",
            "http://example.com:80/page",
            "https://example.com:443/page",
            "http://example.com:8080/page",
            "http://127.0.0.1/status",
            "http://0x7f.0.0.1/status",
            "http://2130706433/status",
            "http://127.1/status",
            "https://bücher.example/path",
            "http:example.com/path",
            "http:/example.com/path",
            "http:///example.com/path",
            "https://",
            "http://",
            "http://bad host.example/path",
            "http://bad%20host.example/path",
            "http://127.0.0.999/bad",
            "http://example.com:99999/bad",
            "http://example.com:abc/bad",
        ];

        for case in cases {
            assert_eq!(
                normalize_http_url(case),
                reference(case),
                "mismatch for {case:?}"
            );
        }
    }
}
