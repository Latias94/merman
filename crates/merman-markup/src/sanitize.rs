use crate::generated::dompurify_defaults;
use merman_model::config::MermaidConfig;
use merman_model::text::is_xml_1_0_char;
use merman_model::{OperationCancelled, OperationControl, OperationControlResult};
mod fragment;
mod plain_label;
pub use plain_label::{PlainLabel, certify_plain_label};
use std::collections::HashSet;

/// Failure produced by the shared sanitizer pipeline.
///
/// This is an internal cross-crate SPI, not a stable extension surface.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SanitizeFailure<E> {
    /// Fragment construction exceeded its structural admission bound.
    RejectedInput,
    /// The caller-owned output sink rejected an allocation or output chunk.
    Output(E),
    /// The caller's output sink produced bytes that were not valid UTF-8.
    InvalidUtf8Output,
}

/// Caller-owned storage policy for the shared sanitizer pipeline.
///
/// The core text API uses an ordinary `String` sink. Renderers handling untrusted retained
/// markup can supply a bounded sink without adding their resource-limit machinery to semantic-only
/// artifacts.
///
/// This is an internal cross-crate SPI, not a stable extension surface.
#[doc(hidden)]
pub trait SanitizeOutputSink {
    /// Sink-specific output or allocation error.
    type Error;

    /// Checks cancellation while parsing, walking, and serializing a fragment.
    fn checkpoint(&self) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Accounts for parser tree-builder work that does not allocate retained output.
    ///
    /// The HTML5 tree builder performs ancestor and formatting-list scans through
    /// `TreeSink` callbacks. Renderers override this hook to charge those scans to
    /// their operation budget; the core-only sink retains the cancellation checkpoint
    /// semantics without imposing a renderer-specific quota.
    fn charge_parse_work(&self, _additional: usize) -> Result<(), Self::Error> {
        self.checkpoint()
    }

    /// Supplies an optional core-only parser fallback ceiling.
    ///
    /// Resource-aware sinks leave this unset and reject work through
    /// `charge_parse_work`, preserving their typed operation errors.
    fn parse_work_limit(&self, _input_bytes: usize) -> Option<usize> {
        None
    }

    /// Admits parser input and retained tree storage independently of output length.
    fn check_parse_storage(
        &self,
        _input_bytes: usize,
        _nodes: usize,
        _retained_bytes: usize,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Checks the length of a generated output fragment before it is allocated.
    fn checked_output_len(&self, current: usize, additional: usize) -> Result<usize, Self::Error>;

    /// Allocates a string whose final length has already passed `checked_output_len`.
    fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error>;

    /// Allocates the target serializer's byte buffer.
    fn output_buffer(&self, input_len: usize) -> Result<Vec<u8>, Self::Error>;

    /// Appends one serialized chunk to the output buffer.
    fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Self::Error>;
}

#[derive(Debug, Clone, Copy)]
struct StringOutputSink<'a> {
    control: Option<&'a OperationControl>,
}

const STRING_SINK: StringOutputSink<'static> = StringOutputSink { control: None };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StringOutputError {
    Capacity,
    Cancelled(OperationCancelled),
}

impl SanitizeOutputSink for StringOutputSink<'_> {
    type Error = StringOutputError;

    fn checkpoint(&self) -> Result<(), Self::Error> {
        self.control
            .map_or(Ok(()), OperationControl::checkpoint)
            .map_err(StringOutputError::Cancelled)
    }

    fn parse_work_limit(&self, input_bytes: usize) -> Option<usize> {
        // Semantic-only APIs have no operation meter. Bound parser amplification
        // linearly in source bytes and retain their existing fail-closed projection.
        Some(input_bytes.saturating_add(1).saturating_mul(256))
    }

    fn checked_output_len(&self, current: usize, additional: usize) -> Result<usize, Self::Error> {
        current
            .checked_add(additional)
            .ok_or(StringOutputError::Capacity)
    }

    fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
        let mut output = String::new();
        output
            .try_reserve_exact(capacity)
            .map_err(|_| StringOutputError::Capacity)?;
        Ok(output)
    }

    fn output_buffer(&self, input_len: usize) -> Result<Vec<u8>, Self::Error> {
        let mut output = Vec::new();
        output
            .try_reserve_exact(input_len)
            .map_err(|_| StringOutputError::Capacity)?;
        Ok(output)
    }

    fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Self::Error> {
        self.checked_output_len(output.len(), chunk.len())?;
        output
            .try_reserve(chunk.len())
            .map_err(|_| StringOutputError::Capacity)?;
        output.extend_from_slice(chunk);
        Ok(())
    }
}

const ESCAPE_CHECKPOINT_BYTES: usize = 1024;

#[cfg(test)]
fn mermaid_line_break_tag_end(input: &str, start: usize) -> Option<usize> {
    mermaid_line_break_tag_end_checked(input, start, &STRING_SINK).unwrap_or(None)
}

fn mermaid_line_break_tag_end_checked<S: SanitizeOutputSink>(
    input: &str,
    start: usize,
    sink: &S,
) -> Result<Option<usize>, SanitizeFailure<S::Error>> {
    let bytes = input.as_bytes();
    if bytes.get(start) != Some(&b'<') {
        return Ok(None);
    }
    let mut name_start = start + 1;
    if bytes.get(name_start) == Some(&b'/') {
        name_start += 1;
    }
    if !bytes
        .get(name_start)
        .is_some_and(|b| b.eq_ignore_ascii_case(&b'b'))
        || !bytes
            .get(name_start + 1)
            .is_some_and(|b| b.eq_ignore_ascii_case(&b'r'))
    {
        return Ok(None);
    }

    let mut cursor = name_start + 2;
    let mut next_checkpoint = cursor.saturating_add(ESCAPE_CHECKPOINT_BYTES);
    while cursor < input.len() {
        if cursor >= next_checkpoint {
            sink.checkpoint().map_err(SanitizeFailure::Output)?;
            next_checkpoint = cursor.saturating_add(ESCAPE_CHECKPOINT_BYTES);
        }
        let Some(ch) = input[cursor..].chars().next() else {
            return Ok(None);
        };
        if !is_js_regex_whitespace(ch) {
            break;
        }
        cursor += ch.len_utf8();
    }

    if bytes.get(cursor) == Some(&b'/') {
        cursor += 1;
    }

    Ok((bytes.get(cursor) == Some(&b'>')).then_some(cursor + 1))
}

fn is_js_regex_whitespace(ch: char) -> bool {
    if ('\u{2000}'..='\u{200A}').contains(&ch) {
        return true;
    }

    matches!(
        ch,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

#[derive(Clone, Copy)]
enum BreakPlaceholderState {
    None,
    Hash,
    HashB,
    HashBr,
}

impl BreakPlaceholderState {
    const fn pending_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Hash => "#",
            Self::HashB => "#b",
            Self::HashBr => "#br",
        }
    }

    /// Streams Mermaid's `breakToPlaceholder` -> `<`/`>`/`=` escaping -> `placeholderToBreak`
    /// pipeline in exact left-to-right order without intermediate allocations.
    fn feed_char<E>(
        &mut self,
        ch: char,
        mut emit: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        match (*self, ch) {
            (Self::HashBr, '#') => {
                *self = Self::None;
                emit("<br/>")
            }
            (state, '#') => {
                let pending = state.pending_str();
                *self = Self::Hash;
                if !pending.is_empty() {
                    emit(pending)?;
                }
                Ok(())
            }
            (Self::Hash, 'b') => {
                *self = Self::HashB;
                Ok(())
            }
            (Self::HashB, 'r') => {
                *self = Self::HashBr;
                Ok(())
            }
            (state, ch) => {
                let pending = state.pending_str();
                *self = Self::None;
                if !pending.is_empty() {
                    emit(pending)?;
                }
                let mut buf = [0u8; 4];
                emit(ch.encode_utf8(&mut buf))
            }
        }
    }

    fn feed_escaped<E>(
        &mut self,
        escaped: &str,
        mut emit: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        let pending = self.pending_str();
        *self = Self::None;
        if !pending.is_empty() {
            emit(pending)?;
        }
        emit(escaped)
    }

    fn feed_break_placeholder<E>(
        &mut self,
        mut emit: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        for ch in ['#', 'b', 'r', '#'] {
            self.feed_char(ch, &mut emit)?;
        }
        Ok(())
    }

    fn finish<E>(self, mut emit: impl FnMut(&str) -> Result<(), E>) -> Result<(), E> {
        let pending = self.pending_str();
        if !pending.is_empty() {
            emit(pending)?;
        }
        Ok(())
    }
}

fn stream_escape_html_preserving_breaks<S: SanitizeOutputSink>(
    text: &str,
    escape_equals: bool,
    sink: &S,
    mut emit: impl FnMut(&str) -> Result<(), SanitizeFailure<S::Error>>,
) -> Result<(), SanitizeFailure<S::Error>> {
    let mut state = BreakPlaceholderState::None;
    let mut cursor = 0usize;
    let mut next_checkpoint = 0usize;
    while cursor < text.len() {
        if cursor >= next_checkpoint {
            sink.checkpoint().map_err(SanitizeFailure::Output)?;
            next_checkpoint = cursor.saturating_add(ESCAPE_CHECKPOINT_BYTES);
        }
        if text.as_bytes()[cursor] == b'<'
            && let Some(end) = mermaid_line_break_tag_end_checked(text, cursor, sink)?
        {
            state.feed_break_placeholder(&mut emit)?;
            cursor = end;
            continue;
        }

        let ch = text[cursor..]
            .chars()
            .next()
            .expect("cursor always points at a UTF-8 boundary");
        match ch {
            '<' => state.feed_escaped("&lt;", &mut emit)?,
            '>' => state.feed_escaped("&gt;", &mut emit)?,
            '=' if escape_equals => state.feed_escaped("&equals;", &mut emit)?,
            _ => state.feed_char(ch, &mut emit)?,
        }
        cursor += ch.len_utf8();
    }
    state.finish(emit)
}

fn escape_html_preserving_breaks<S: SanitizeOutputSink>(
    text: &str,
    escape_equals: bool,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    let mut output_len = 0usize;
    stream_escape_html_preserving_breaks(text, escape_equals, sink, |chunk| {
        output_len = sink
            .checked_output_len(output_len, chunk.len())
            .map_err(SanitizeFailure::Output)?;
        Ok(())
    })?;

    let mut out = sink
        .string_with_capacity(output_len)
        .map_err(SanitizeFailure::Output)?;
    stream_escape_html_preserving_breaks(text, escape_equals, sink, |chunk| {
        out.push_str(chunk);
        Ok(())
    })?;
    Ok(out)
}

fn owned_output<S: SanitizeOutputSink>(
    text: &str,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    let output_len = sink
        .checked_output_len(0, text.len())
        .map_err(SanitizeFailure::Output)?;
    let mut out = sink
        .string_with_capacity(output_len)
        .map_err(SanitizeFailure::Output)?;
    out.push_str(text);
    Ok(out)
}

fn is_dompurify_data_attr_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("data-") else {
        return false;
    };

    !rest.is_empty() && rest.chars().all(is_dompurify_data_attr_suffix_char)
}

fn is_renderer_reserved_math_data_attr_name(name: &str) -> bool {
    name.starts_with("data-merman-math-") || name.starts_with("data-merman-prepared-math-")
}

fn is_dompurify_data_attr_suffix_char(ch: char) -> bool {
    // Source: DOMPurify 3.4.12 `DATA_ATTR = /^data-[\-\w.\u00B7-\uFFFF]+$/`.
    matches!(
        ch,
        '-' | '.' | '_' | '0'..='9' | 'A'..='Z' | 'a'..='z'
    ) || ('\u{00B7}'..='\u{FFFF}').contains(&ch)
}

fn is_dompurify_aria_attr_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("aria-") else {
        return false;
    };

    !rest.is_empty() && rest.chars().all(is_dompurify_aria_attr_suffix_char)
}

fn is_dompurify_aria_attr_suffix_char(ch: char) -> bool {
    // Source: DOMPurify 3.4.12 `ARIA_ATTR = /^aria-[\-\w]+$/`.
    matches!(ch, '-' | '_' | '0'..='9' | 'A'..='Z' | 'a'..='z')
}

fn remove_dompurify_attr_whitespace(input: &str) -> std::borrow::Cow<'_, str> {
    let Some(first) = input
        .char_indices()
        .find_map(|(idx, ch)| is_dompurify_attr_whitespace(ch).then_some(idx))
    else {
        return std::borrow::Cow::Borrowed(input);
    };

    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..first]);
    out.extend(
        input[first..]
            .chars()
            .filter(|ch| !is_dompurify_attr_whitespace(*ch)),
    );
    std::borrow::Cow::Owned(out)
}

fn is_dompurify_attr_whitespace(ch: char) -> bool {
    // Source: DOMPurify 3.4.12 `ATTR_WHITESPACE`.
    matches!(
        ch,
        '\u{0000}'..='\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{180E}'
            | '\u{2000}'..='\u{2029}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

fn is_dompurify_script_or_data_uri(value: &str) -> bool {
    // Source: DOMPurify 3.4.12 `IS_SCRIPT_OR_DATA = /^(?:\w+script|data):/i`.
    let Some(colon) = value.find(':') else {
        return false;
    };

    let scheme = &value[..colon];
    if scheme.eq_ignore_ascii_case("data") {
        return true;
    }

    let bytes = scheme.as_bytes();
    let script = b"script";
    if bytes.len() <= script.len()
        || !bytes[bytes.len() - script.len()..].eq_ignore_ascii_case(script)
    {
        return false;
    }

    bytes[..bytes.len() - script.len()]
        .iter()
        .all(|byte| is_js_regex_word_byte(*byte))
}

fn is_dompurify_allowed_uri(value: &str) -> bool {
    // Source: DOMPurify 3.4.12 `IS_ALLOWED_URI`.
    if value.is_empty() {
        return false;
    }

    if has_dompurify_allowed_uri_scheme(value) {
        return true;
    }

    let bytes = value.as_bytes();
    if !bytes[0].is_ascii_alphabetic() {
        return true;
    }

    let mut cursor = 0usize;
    while bytes
        .get(cursor)
        .is_some_and(|byte| is_dompurify_uri_scheme_byte(*byte))
    {
        cursor += 1;
    }

    cursor == bytes.len()
        || bytes
            .get(cursor)
            .is_some_and(|byte| !is_dompurify_uri_scheme_byte(*byte) && *byte != b':')
}

/// Normalizes a URI-bearing attribute value that already exists in the DOM.
///
/// DOMPurify trims every attribute except `value`, validates URI attributes after removing its
/// `ATTR_WHITESPACE` set, and writes the trimmed value back to the DOM. This entry point must not
/// decode character references again: a literal `&colon;` assigned through `setAttribute()` is a
/// literal DOM value, not an encoded colon.
#[doc(hidden)]
pub fn dompurify_normalize_dom_uri_attribute(value: &str) -> Option<String> {
    if !value.chars().all(is_xml_1_0_char) {
        return None;
    }
    let value = dompurify_normalize_dom_attribute_value("href", value);
    let value_no_ws = remove_dompurify_attr_whitespace(value);
    (is_dompurify_allowed_uri(value_no_ws.as_ref()) || value.is_empty()).then(|| value.to_string())
}

/// Applies DOMPurify's pre-validation attribute-value normalization to an existing DOM value.
#[doc(hidden)]
pub fn dompurify_normalize_dom_attribute_value<'a>(name: &str, value: &'a str) -> &'a str {
    if name.eq_ignore_ascii_case("value") {
        value
    } else {
        trim_ecmascript_whitespace(value)
    }
}

/// Normalizes a URI-bearing attribute read from serialized SVG source.
///
/// Serialized source is decoded exactly once before applying the DOM-value contract.
#[doc(hidden)]
pub fn dompurify_normalize_serialized_uri_attribute(value: &str) -> Option<String> {
    let decoded_value = decode_attr_html_entities(value);
    dompurify_normalize_dom_uri_attribute(&decoded_value)
}

fn trim_ecmascript_whitespace(value: &str) -> &str {
    value.trim_matches(is_ecmascript_trim_whitespace)
}

fn is_ecmascript_trim_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn has_dompurify_allowed_uri_scheme(value: &str) -> bool {
    let bytes = value.as_bytes();
    const ALLOWED_URI_SCHEMES: &[&[u8]] = &[
        b"http:", b"https:", b"ftp:", b"ftps:", b"mailto:", b"tel:", b"callto:", b"sms:", b"cid:",
        b"xmpp:", b"matrix:",
    ];

    ALLOWED_URI_SCHEMES
        .iter()
        .any(|scheme| ascii_case_insensitive_starts_with(bytes, 0, scheme))
}

fn is_dompurify_uri_scheme_byte(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'+' | b'.' | b'-')
}

fn is_js_regex_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Generated default vocabularies are sorted and immutable; only explicit configuration owns names.
#[derive(Debug, Clone)]
enum DompurifyNames {
    Static(&'static [&'static str]),
    Configured(HashSet<String>),
}

impl DompurifyNames {
    fn contains(&self, name: &str) -> bool {
        match self {
            Self::Static(names) => names.binary_search(&name).is_ok(),
            Self::Configured(names) => names.contains(name),
        }
    }
}

#[derive(Debug, Clone)]
struct DompurifyEffectiveConfig {
    allowed_tags: DompurifyNames,
    allowed_attr: DompurifyNames,
    uri_safe_attr: DompurifyNames,
    data_uri_tags: DompurifyNames,
    forbid_tags: DompurifyNames,
    forbid_attr: DompurifyNames,
    forbid_contents: DompurifyNames,
    allow_aria_attr: bool,
    allow_data_attr: bool,
    allow_unknown_protocols: bool,
    keep_content: bool,
    safe_for_xml: bool,
}

impl DompurifyEffectiveConfig {
    fn unconfigured(forbid_style: bool) -> Self {
        Self {
            allowed_tags: DompurifyNames::Static(dompurify_defaults::DEFAULT_ALLOWED_TAGS),
            allowed_attr: DompurifyNames::Static(dompurify_defaults::DEFAULT_ALLOWED_ATTR),
            uri_safe_attr: DompurifyNames::Static(dompurify_defaults::DEFAULT_URI_SAFE_ATTRIBUTES),
            data_uri_tags: DompurifyNames::Static(dompurify_defaults::DEFAULT_DATA_URI_TAGS),
            forbid_tags: DompurifyNames::Static(if forbid_style { &["style"] } else { &[] }),
            forbid_attr: DompurifyNames::Static(&[]),
            forbid_contents: DompurifyNames::Static(dompurify_defaults::DEFAULT_FORBID_CONTENTS),
            allow_aria_attr: true,
            allow_data_attr: true,
            allow_unknown_protocols: false,
            keep_content: true,
            safe_for_xml: true,
        }
    }
}

fn dompurify_config_object(
    config: &MermaidConfig,
) -> Option<&serde_json::Map<String, serde_json::Value>> {
    config
        .get("dompurifyConfig")
        .and_then(serde_json::Value::as_object)
}

fn charge_dompurify_config<S: SanitizeOutputSink>(
    config: &MermaidConfig,
    sink: &S,
) -> Result<(), SanitizeFailure<S::Error>> {
    let Some(explicit) = dompurify_config_object(config) else {
        return Ok(());
    };
    sink.charge_parse_work(explicit.len())
        .map_err(SanitizeFailure::Output)?;
    for values in explicit.values().filter_map(serde_json::Value::as_array) {
        sink.charge_parse_work(values.len())
            .map_err(SanitizeFailure::Output)?;
        let mut string_work = 0usize;
        for (index, value) in values.iter().enumerate() {
            if index.is_multiple_of(64) {
                sink.checkpoint().map_err(SanitizeFailure::Output)?;
            }
            if let Some(value) = value.as_str() {
                string_work = string_work.saturating_add(value.len().div_ceil(256));
            }
        }
        if string_work != 0 {
            sink.charge_parse_work(string_work)
                .map_err(SanitizeFailure::Output)?;
        }
    }
    Ok(())
}

fn dompurify_extract_string_list(
    dompurify_config: Option<&serde_json::Map<String, serde_json::Value>>,
    key: &str,
) -> Vec<String> {
    dompurify_string_list(dompurify_config, key)
        .into_iter()
        .flatten()
        .map(str::to_ascii_lowercase)
        .collect()
}

fn dompurify_string_list<'a>(
    dompurify_config: Option<&'a serde_json::Map<String, serde_json::Value>>,
    key: &str,
) -> Option<impl Iterator<Item = &'a str> + use<'a>> {
    dompurify_config
        .and_then(|o| o.get(key))
        .and_then(serde_json::Value::as_array)
        .map(|values| values.iter().filter_map(serde_json::Value::as_str))
}

struct DompurifyTagLists<'a>(Option<&'a serde_json::Map<String, serde_json::Value>>);

impl<'a> DompurifyTagLists<'a> {
    fn allowed(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        let configured = dompurify_string_list(self.0, "ALLOWED_TAGS");
        let default = configured
            .is_none()
            .then_some(dompurify_defaults::DEFAULT_ALLOWED_TAGS);
        configured
            .into_iter()
            .flatten()
            .chain(default.into_iter().flatten().copied())
            .chain(
                dompurify_string_list(self.0, "ADD_TAGS")
                    .into_iter()
                    .flatten(),
            )
    }

    fn forbidden(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        dompurify_string_list(self.0, "FORBID_TAGS")
            .into_iter()
            .flatten()
    }

    fn allows_paragraph(&self) -> bool {
        if self.0.is_none() {
            return dompurify_defaults::DEFAULT_ALLOWED_TAGS
                .binary_search(&"p")
                .is_ok();
        }
        self.allowed().any(|name| name.eq_ignore_ascii_case("p"))
            && !self.forbidden().any(|name| name.eq_ignore_ascii_case("p"))
    }
}

fn dompurify_effective_config(
    config: &MermaidConfig,
    forbid_style_when_unconfigured: bool,
) -> DompurifyEffectiveConfig {
    let dompurify_cfg = dompurify_config_object(config);
    if dompurify_cfg.is_none() {
        return DompurifyEffectiveConfig::unconfigured(forbid_style_when_unconfigured);
    }

    let allow_aria_attr = dompurify_cfg
        .and_then(|o| o.get("ALLOW_ARIA_ATTR"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let allow_data_attr = dompurify_cfg
        .and_then(|o| o.get("ALLOW_DATA_ATTR"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let allow_unknown_protocols = dompurify_cfg
        .and_then(|o| o.get("ALLOW_UNKNOWN_PROTOCOLS"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let keep_content = dompurify_cfg
        .and_then(|o| o.get("KEEP_CONTENT"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let tags = DompurifyTagLists(dompurify_cfg);
    let mut allowed_tags: HashSet<String> = tags.allowed().map(str::to_ascii_lowercase).collect();

    if allowed_tags.contains("table") {
        allowed_tags.insert("tbody".to_string());
    }

    let mut allowed_attr: HashSet<String> = if dompurify_cfg
        .and_then(|o| o.get("ALLOWED_ATTR"))
        .and_then(|v| v.as_array())
        .is_some()
    {
        dompurify_extract_string_list(dompurify_cfg, "ALLOWED_ATTR")
            .into_iter()
            .collect()
    } else {
        dompurify_defaults::DEFAULT_ALLOWED_ATTR
            .iter()
            .map(|s| s.to_string())
            .collect()
    };

    for a in dompurify_extract_string_list(dompurify_cfg, "ADD_ATTR") {
        allowed_attr.insert(a);
    }

    let mut uri_safe_attr: HashSet<String> = dompurify_defaults::DEFAULT_URI_SAFE_ATTRIBUTES
        .iter()
        .map(|s| s.to_string())
        .collect();
    for a in dompurify_extract_string_list(dompurify_cfg, "ADD_URI_SAFE_ATTR") {
        uri_safe_attr.insert(a);
    }

    let mut data_uri_tags: HashSet<String> = dompurify_defaults::DEFAULT_DATA_URI_TAGS
        .iter()
        .map(|s| s.to_string())
        .collect();
    for t in dompurify_extract_string_list(dompurify_cfg, "ADD_DATA_URI_TAGS") {
        data_uri_tags.insert(t);
    }

    let mut forbid_tags: HashSet<String> = tags.forbidden().map(str::to_ascii_lowercase).collect();

    // DOMPurify inserts the HTML5 parser's implicit `tbody` whenever tables are
    // allowed and removes `tbody` from FORBID_TAGS at the same time. Keeping the
    // implicit container is necessary for a table's rows to survive sanitization;
    // this also applies when callers explicitly supplied FORBID_TAGS or set
    // KEEP_CONTENT=false.
    if allowed_tags.contains("table") {
        forbid_tags.remove("tbody");
    }

    let forbid_attr: HashSet<String> = dompurify_extract_string_list(dompurify_cfg, "FORBID_ATTR")
        .into_iter()
        .collect();

    // Source: the pinned DOMPurify DEFAULT_FORBID_CONTENTS. These elements must
    // not leak raw-text or foreign children when the surrounding tag is removed.
    let mut forbid_contents: HashSet<String> = if dompurify_cfg
        .and_then(|c| c.get("FORBID_CONTENTS"))
        .is_some_and(serde_json::Value::is_array)
    {
        dompurify_extract_string_list(dompurify_cfg, "FORBID_CONTENTS")
            .into_iter()
            .collect()
    } else {
        dompurify_defaults::DEFAULT_FORBID_CONTENTS
            .iter()
            .map(|name| (*name).to_string())
            .collect()
    };
    forbid_contents.extend(dompurify_extract_string_list(
        dompurify_cfg,
        "ADD_FORBID_CONTENTS",
    ));

    DompurifyEffectiveConfig {
        allowed_tags: DompurifyNames::Configured(allowed_tags),
        allowed_attr: DompurifyNames::Configured(allowed_attr),
        uri_safe_attr: DompurifyNames::Configured(uri_safe_attr),
        data_uri_tags: DompurifyNames::Configured(data_uri_tags),
        forbid_tags: DompurifyNames::Configured(forbid_tags),
        forbid_attr: DompurifyNames::Configured(forbid_attr),
        forbid_contents: DompurifyNames::Configured(forbid_contents),
        allow_aria_attr,
        allow_data_attr,
        allow_unknown_protocols,
        keep_content,
        safe_for_xml: dompurify_cfg
            .and_then(|cfg| cfg.get("SAFE_FOR_XML"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true),
    }
}

fn dompurify_is_valid_attribute(
    cfg: &DompurifyEffectiveConfig,
    lc_tag: &str,
    lc_name: &str,
    value: &str,
) -> bool {
    // DOMPurify applies FORBID_ATTR before its data-* and aria-* convenience paths.
    // Keeping that priority here makes every accepted attribute route obey one policy.
    if cfg.forbid_attr.contains(lc_name) {
        return false;
    }
    if cfg.safe_for_xml {
        if lc_name == "patchsrc" || (lc_name == "for" && !matches!(lc_tag, "label" | "output")) {
            return false;
        }
        if value.contains("-->")
            || value.contains("--!>")
            || value.contains("]>")
            || value.match_indices("</").any(|(offset, _)| {
                [
                    "style", "script", "title", "xmp", "textarea", "noscript", "iframe", "noembed",
                    "noframes",
                ]
                .iter()
                .any(|name| {
                    value
                        .get(offset + 2..offset + 2 + name.len())
                        .is_some_and(|tail| tail.eq_ignore_ascii_case(name))
                })
            })
        {
            return false;
        }
    }
    if lc_name == "attributename" && value.contains("href") {
        return false;
    }

    // Renderer evidence markers are injected only after user-authored HTML has been sanitized.
    // Letting source markup retain these names would let it impersonate native math evidence.
    if is_renderer_reserved_math_data_attr_name(lc_name) {
        return false;
    }

    if cfg.allow_data_attr && is_dompurify_data_attr_name(lc_name) {
        return true;
    }

    if cfg.allow_aria_attr && is_dompurify_aria_attr_name(lc_name) {
        return true;
    }

    if !cfg.allowed_attr.contains(lc_name) {
        return false;
    }

    if cfg.uri_safe_attr.contains(lc_name) {
        return true;
    }

    let value_no_ws = remove_dompurify_attr_whitespace(value);

    if is_dompurify_allowed_uri(value_no_ws.as_ref()) {
        return true;
    }

    if matches!(lc_name, "src" | "xlink:href" | "href")
        && lc_tag != "script"
        && value.starts_with("data:")
        && cfg.data_uri_tags.contains(lc_tag)
    {
        return true;
    }

    if cfg.allow_unknown_protocols && !is_dompurify_script_or_data_uri(value_no_ws.as_ref()) {
        return true;
    }

    value.is_empty()
}

/// Decodes one layer of HTML character references using attribute-value semantics.
#[doc(hidden)]
pub fn decode_attr_html_entities(input: &str) -> String {
    // Serialized SVG callers decode exactly one layer. Parsed HTML attributes already contain
    // DOM values and do not pass through this helper.
    merman_model::text::decode_html_attribute_entities_to_unicode(input).into_owned()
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

fn dompurify_like_sanitize_html<S: SanitizeOutputSink>(
    text: &str,
    cfg: &DompurifyEffectiveConfig,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    fragment::sanitize(text, cfg, sink, fragment::Output::Html)
}

pub fn remove_script(text: &str) -> String {
    try_remove_script(text, &STRING_SINK).unwrap_or_default()
}

fn try_remove_script<S: SanitizeOutputSink>(
    text: &str,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    if text.is_empty() || !text.contains('<') {
        return owned_output(text, sink);
    }
    let cfg = DompurifyEffectiveConfig::unconfigured(false);
    dompurify_like_sanitize_html(text, &cfg, sink)
}

fn effective_html_labels(config: &MermaidConfig) -> bool {
    config
        .get_bool("htmlLabels")
        .or_else(|| config.get_bool("flowchart.htmlLabels"))
        .unwrap_or(true)
}

fn is_unformatted_paragraph(text: &str, extended: bool) -> bool {
    let Some(body) = text
        .strip_prefix("<p>")
        .and_then(|text| text.strip_suffix("</p>"))
    else {
        return false;
    };
    // Within one parser chunk the literal grammar needs only a fixed-depth HTML tree,
    // and neither serializer expands any body character. Larger inputs keep the ASCII path.
    if extended && text.len() <= fragment::CHUNK_BYTES {
        return !body.is_empty()
            && body.chars().all(|ch| {
                ch.is_alphanumeric()
                    || matches!(
                        ch,
                        ' ' | '_' | '-' | '.' | ':' | '(' | ')' | '/' | ',' | '?' | '!'
                    )
            });
    }

    let bytes = body.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b' ')
}

fn sanitizer_preserves_unformatted_paragraph(config: &MermaidConfig) -> bool {
    !matches!(label_prepass(config, true), LabelPrepass::EscapeHtml)
        && DompurifyTagLists(dompurify_config_object(config)).allows_paragraph()
}

#[derive(Clone, Copy)]
enum LabelPrepass {
    Identity,
    RemoveScript,
    EscapeHtml,
}

fn label_prepass(config: &MermaidConfig, require_svg_markup_admission: bool) -> LabelPrepass {
    if !effective_html_labels(config) {
        return if require_svg_markup_admission {
            LabelPrepass::RemoveScript
        } else {
            LabelPrepass::Identity
        };
    }

    match config.get_str("securityLevel") {
        Some("antiscript" | "strict" | "sandbox") => LabelPrepass::RemoveScript,
        Some("loose") => LabelPrepass::Identity,
        Some("stricter") => LabelPrepass::EscapeHtml,
        _ => LabelPrepass::EscapeHtml,
    }
}

fn sanitize_more<S: SanitizeOutputSink>(
    text: &str,
    config: &MermaidConfig,
    sink: &S,
    require_svg_markup_admission: bool,
) -> Result<String, SanitizeFailure<S::Error>> {
    match label_prepass(config, require_svg_markup_admission) {
        LabelPrepass::Identity => owned_output(text, sink),
        LabelPrepass::RemoveScript => try_remove_script(text, sink),
        LabelPrepass::EscapeHtml => escape_html_preserving_breaks(text, true, sink),
    }
}

/// Borrows the exact successful output of [`sanitize_text_controlled`] when no rewrite is needed.
///
/// This is conservative. A `None` result leaves sanitization to the existing pipeline.
/// The caller owns cancellation checkpoints and any entity decoding before or after this stage.
#[doc(hidden)]
pub fn borrow_unchanged_sanitized_text<'a>(
    text: &'a str,
    config: &MermaidConfig,
) -> Option<&'a str> {
    // Every policy preserves text without these characters, except `#br#` placeholders
    // under the HTML-escaping prepass. Resolve the policy only when escaping can differ
    // from the identity or script-removal paths.
    match text
        .bytes()
        .position(|byte| matches!(byte, b'<' | b'>' | b'='))
    {
        None => {
            if text.contains("#br#")
                && matches!(label_prepass(config, false), LabelPrepass::EscapeHtml)
            {
                None
            } else {
                Some(text)
            }
        }
        Some(index) if text.as_bytes()[index] == b'<' => None,
        Some(index) => (!matches!(label_prepass(config, false), LabelPrepass::EscapeHtml)
            && !text.as_bytes()[index + 1..].contains(&b'<'))
        .then_some(text),
    }
}

pub fn sanitize_text(text: &str, config: &MermaidConfig) -> String {
    sanitize_label::<_, true>(text, config, &STRING_SINK, LabelOutput::Html).unwrap_or_default()
}

/// Sanitizes a text label while observing the caller's cancellation state.
#[doc(hidden)]
pub fn sanitize_text_controlled(
    text: &str,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    sanitize_label_controlled(text, config, control, LabelOutput::Html)
}

/// Serializes an HTML fragment as XHTML without applying a second sanitization policy.
///
/// Callers retain responsibility for admitting the input. Parsing uses the ordinary string
/// sink's work ceiling; rejection is distinct from an empty fragment.
#[doc(hidden)]
pub fn html_fragment_to_xhtml(text: &str) -> Option<String> {
    fragment::parse_and_serialize(
        text,
        None,
        &STRING_SINK,
        fragment::Output::Xhtml,
        html5ever::ns!(html),
    )
    .ok()
}

/// Prepares sanitized HTML for direct embedding beneath an XHTML parent in SVG.
#[doc(hidden)]
pub fn sanitize_xhtml(text: &str, config: &MermaidConfig) -> String {
    sanitize_label::<_, true>(text, config, &STRING_SINK, LabelOutput::Xhtml).unwrap_or_default()
}

/// Uses the same string projection and parsing bound as [`sanitize_xhtml`].
///
/// Failed projections yield an empty string. Cancellation is propagated unchanged.
#[doc(hidden)]
pub fn sanitize_xhtml_controlled(
    text: &str,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    sanitize_label_controlled(text, config, control, LabelOutput::Xhtml)
}

fn sanitize_label_controlled(
    text: &str,
    config: &MermaidConfig,
    control: &OperationControl,
    output: LabelOutput,
) -> OperationControlResult<String> {
    let sink = StringOutputSink {
        control: Some(control),
    };
    match sanitize_label::<_, true>(text, config, &sink, output) {
        Err(SanitizeFailure::Output(StringOutputError::Cancelled(error))) => Err(error),
        projection => {
            control.checkpoint()?;
            Ok(projection.unwrap_or_default())
        }
    }
}

/// Mirrors SVG `innerHTML` fragment parsing used by Architecture icon labels.
#[doc(hidden)]
pub fn sanitize_xhtml_in_svg_context(text: &str, config: &MermaidConfig) -> String {
    sanitize_xhtml_in_svg_context_with_sink(text, config, &STRING_SINK).unwrap_or_default()
}

/// Fallible projection of the sanitized SVG `innerHTML` assignment.
#[doc(hidden)]
pub fn sanitize_xhtml_in_svg_context_with_sink<S: SanitizeOutputSink>(
    text: &str,
    config: &MermaidConfig,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    let text = sanitize_label::<_, false>(text, config, sink, LabelOutput::HtmlForSvg)?;
    fragment::xhtml_from_sanitized_svg_fragment(&text, sink)
}

/// Fallible XHTML projection with caller-owned parsing and output controls.
#[doc(hidden)]
pub fn sanitize_xhtml_with_sink<S: SanitizeOutputSink>(
    text: &str,
    config: &MermaidConfig,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    sanitize_label::<_, false>(text, config, sink, LabelOutput::Xhtml)
}

/// Runs the shape-helper sanitization stage on serialized FlowDB labels.
///
/// Flowchart shape rendering calls `sanitizeText(decodeEntities(label), config)` after FlowDB has
/// already sanitized the label. DOMPurify returns strings without a literal `<` unchanged; parsing
/// those strings here would decode entity-authored dollar signs into unintended math delimiters.
#[doc(hidden)]
pub fn sanitize_text_as_html_fragment(text: &str, config: &MermaidConfig) -> String {
    sanitize_label::<_, true>(text, config, &STRING_SINK, LabelOutput::ShapeHelperHtml)
        .unwrap_or_default()
}

/// Runs the same shape-helper stage with the caller's cancellation control.
#[doc(hidden)]
pub fn sanitize_text_as_html_fragment_controlled(
    text: &str,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    sanitize_label_controlled(text, config, control, LabelOutput::ShapeHelperHtml)
}

/// Sanitizes text through a caller-owned output sink.
///
/// Unrecoverable input fails closed. Resource-aware callers should implement a sink that
/// rejects output growth and allocation failure according to their local policy.
///
/// This is an internal cross-crate SPI, not a stable extension surface.
#[doc(hidden)]
pub fn sanitize_text_with_sink<S: SanitizeOutputSink>(
    text: &str,
    config: &MermaidConfig,
    sink: &S,
) -> Result<String, SanitizeFailure<S::Error>> {
    sanitize_label::<_, false>(text, config, sink, LabelOutput::Html)
}

#[derive(Clone, Copy)]
enum LabelOutput {
    Html,
    HtmlForSvg,
    ShapeHelperHtml,
    Xhtml,
}

fn sanitize_label<S: SanitizeOutputSink, const EXTENDED_PARAGRAPHS: bool>(
    text: &str,
    config: &MermaidConfig,
    sink: &S,
    output: LabelOutput,
) -> Result<String, SanitizeFailure<S::Error>> {
    let xhtml = matches!(output, LabelOutput::Xhtml);
    if !xhtml && text.is_empty() {
        return Ok(String::new());
    }
    sink.checkpoint().map_err(SanitizeFailure::Output)?;
    let mut config_charged = false;
    if xhtml || text.as_bytes().contains(&b'<') {
        charge_dompurify_config(config, sink)?;
        config_charged = true;
    }
    // Only the string wrappers opt into the extended grammar. A caller-owned sink can
    // observe parser work, storage admission, and checkpoints for these paragraphs.
    if !matches!(output, LabelOutput::ShapeHelperHtml)
        && is_unformatted_paragraph(text, EXTENDED_PARAGRAPHS)
        && sanitizer_preserves_unformatted_paragraph(config)
    {
        return owned_output(text, sink);
    }

    let text = sanitize_more(
        text,
        config,
        sink,
        matches!(output, LabelOutput::HtmlForSvg | LabelOutput::Xhtml),
    )?;
    if !xhtml && !text.contains('<') {
        return Ok(text);
    }
    if !config_charged {
        charge_dompurify_config(config, sink)?;
    }

    fragment::sanitize(
        &text,
        &dompurify_effective_config(config, true),
        sink,
        if xhtml {
            fragment::Output::Xhtml
        } else {
            fragment::Output::Html
        },
    )
}

/// Sanitizes a JSON string or iteratively flattens and sanitizes arbitrarily nested arrays of
/// strings.
///
/// `serde_json::Value::Object` fields and other non-string/non-array JSON values are cloned
/// verbatim without traversal, matching Mermaid's upstream `sanitizeTextOrArray` behavior.
pub fn sanitize_text_or_array(
    value: &serde_json::Value,
    config: &MermaidConfig,
) -> serde_json::Value {
    match value {
        serde_json::Value::String(s) => serde_json::Value::String(sanitize_text(s, config)),
        serde_json::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            let mut stack: Vec<&serde_json::Value> = arr.iter().rev().collect();
            while let Some(item) = stack.pop() {
                match item {
                    serde_json::Value::Array(inner) => {
                        stack.extend(inner.iter().rev());
                    }
                    serde_json::Value::String(s) => {
                        out.push(serde_json::Value::String(sanitize_text(s, config)));
                    }
                    other => out.push(other.clone()),
                }
            }
            serde_json::Value::Array(out)
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg_strict() -> MermaidConfig {
        MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true }
        }))
    }

    #[test]
    fn dompurify_policy_borrows_the_unmodified_configuration_section() {
        let base = MermaidConfig::from_value(json!({
            "dompurifyConfig": { "ADD_ATTR": ["data-label"] },
            "flowchart": { "nodeSpacing": 40 }
        }));
        let mut config = base.clone().with_shared_sections();
        config.set_value("flowchart.nodeSpacing", json!(50));

        assert!(std::ptr::eq(
            dompurify_config_object(&base).unwrap(),
            dompurify_config_object(&config).unwrap(),
        ));
    }

    #[test]
    fn default_policy_vocabulary_is_sorted_and_keeps_implicit_tbody() {
        for names in [
            dompurify_defaults::DEFAULT_ALLOWED_TAGS,
            dompurify_defaults::DEFAULT_ALLOWED_ATTR,
            dompurify_defaults::DEFAULT_URI_SAFE_ATTRIBUTES,
            dompurify_defaults::DEFAULT_DATA_URI_TAGS,
            dompurify_defaults::DEFAULT_FORBID_CONTENTS,
        ] {
            assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let cfg = DompurifyEffectiveConfig::unconfigured(false);
        assert!(!cfg.allowed_tags.contains("table") || cfg.allowed_tags.contains("tbody"));
    }

    #[test]
    fn default_policy_preserves_the_config_object_and_style_stage_boundaries() {
        for value in [
            json!({}),
            json!({"dompurifyConfig": null}),
            json!({"dompurifyConfig": false}),
            json!({"dompurifyConfig": 1}),
            json!({"dompurifyConfig": "default"}),
            json!({"dompurifyConfig": []}),
            json!({"dompurifyConfig": {}}),
        ] {
            let configured = value["dompurifyConfig"].is_object();
            let config = MermaidConfig::from_value(value);
            for forbid_style in [false, true] {
                let cfg = dompurify_effective_config(&config, forbid_style);
                assert_eq!(
                    cfg.forbid_tags.contains("style"),
                    forbid_style && !configured
                );
                assert!(cfg.allowed_tags.contains("style"));
                assert!(cfg.allowed_tags.contains("tbody"));
                assert!(cfg.allowed_attr.contains("style"));
                assert!(cfg.uri_safe_attr.contains("style"));
                assert!(cfg.data_uri_tags.contains("img"));
                assert!(cfg.forbid_contents.contains("script"));
                assert!(!cfg.forbid_attr.contains("style"));
                assert!(cfg.allow_aria_attr && cfg.allow_data_attr);
                assert!(!cfg.allow_unknown_protocols);
                assert!(cfg.keep_content && cfg.safe_for_xml);
            }
        }
    }

    #[test]
    fn borrowed_default_policy_matches_explicit_owned_policy_at_both_stages() {
        for forbid_style in [false, true] {
            let configured = MermaidConfig::from_value(json!({
                "dompurifyConfig": {
                    "FORBID_TAGS": if forbid_style { vec!["style"] } else { vec![] }
                }
            }));
            let borrowed = DompurifyEffectiveConfig::unconfigured(forbid_style);
            let owned = dompurify_effective_config(&configured, true);
            for input in [
                "<p>Is it?</p>",
                "<style>p{color:red}</style><p style='color:red'>two<br>lines</p>",
                "<table><tr><td>one",
                "<b><i>one</b>two</i>",
                "<template><img src=x onerror=alert(1)></template>",
                "<svg><a xlink:href='javascript:alert(1)'>x</a></svg>",
                "<a href='https://example.test' target='_blank'>ok</a>",
                "<img src='data:image/png;base64,AAA' data-x='ok' aria-label='ok'>",
                "<span data-merman-math-native='v1' title='--&gt;'>x</span>",
                "<math><mi>中文 &#x1f600; &amp;</mi></math>",
                "<custom><script>bad</script>content</custom>",
            ] {
                for output in [fragment::Output::Html, fragment::Output::Xhtml] {
                    assert_eq!(
                        fragment::sanitize(input, &borrowed, &STRING_SINK, output),
                        fragment::sanitize(input, &owned, &STRING_SINK, output),
                        "forbid_style={forbid_style}, input={input}"
                    );
                }
            }
        }
    }

    #[test]
    fn html5_recovery_closes_and_reconstructs_formatting_before_serialization() {
        let config = cfg_strict();
        for (input, expected) in [
            ("<b>API", "<b>API</b>"),
            ("<b><i>one</b>two</i>", "<b><i>one</i></b><i>two</i>"),
            ("<p>one<p>two", "<p>one</p><p>two</p>"),
            (
                "<table><tr><td>one",
                "<table><tbody><tr><td>one</td></tr></tbody></table>",
            ),
            ("<template><b>API</b><script>x</script></template>", ""),
            ("<title>head</title><b>API</b>", "<b>API</b>"),
            (
                "<div><template><b>API</b><script>x</script></template></div>",
                "<div><template><b>API</b></template></div>",
            ),
            ("\n  <template><b>API</b></template>", "\n  "),
        ] {
            assert_eq!(sanitize_text(input, &config), expected, "{input}");
            assert_eq!(sanitize_xhtml(input, &config), expected, "{input}");
        }
        let noscript = "<noscript><img src=x onerror=alert(1)></noscript><b>API</b>";
        assert_eq!(
            sanitize_text(noscript, &config),
            r#"<img src="x"><b>API</b>"#
        );
        assert_eq!(
            sanitize_xhtml(noscript, &config),
            r#"<img src="x" /><b>API</b>"#
        );
        assert_eq!(
            sanitize_xhtml("<p><b>API<br><small>domain</small></p>", &config),
            "<p><b>API<br /><small>domain</small></b></p>"
        );
    }

    #[test]
    fn xhtml_projection_owns_namespaces_entities_and_attribute_quoting() {
        let config = cfg_strict();
        assert_eq!(
            sanitize_xhtml("<p title='a &amp; b'>x&nbsp;<br>1 < 2</p>", &config),
            "<p title=\"a &amp; b\">x\u{a0}<br />1 &lt; 2</p>"
        );
        assert_eq!(
            sanitize_xhtml(
                "<svg xmlns='http://www.w3.org/2000/svg'><g xlink:href='#x'/></svg>",
                &config
            ),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><g xmlns:xlink=\"http://www.w3.org/1999/xlink\" xlink:href=\"#x\"></g></svg>"
        );
    }

    #[test]
    fn recovered_tree_removes_foreign_and_rawtext_content_by_pinned_policy() {
        let config = cfg_strict();
        assert_eq!(
            sanitize_text("<xmp><img src=x onerror=alert(1)></xmp><b>after", &config),
            "<b>after</b>"
        );
        assert_eq!(
            sanitize_text("<circle>not SVG</circle><svg><circle/></svg>", &config),
            "<svg><circle></circle></svg>"
        );
        assert_eq!(
            sanitize_text("<svg><unknown><circle/></unknown></svg>", &config),
            "<svg><circle></circle></svg>"
        );
        assert_eq!(
            sanitize_xhtml(
                "<b title='--&gt;' data-x='&lt;/script&gt;'>safe</b>",
                &config
            ),
            "<b>safe</b>"
        );
        let config = MermaidConfig::from_value(
            json!({"securityLevel":"loose","dompurifyConfig":{"ADD_TAGS":["xmp"]}}),
        );
        assert_eq!(
            sanitize_text("<xmp>a & b</xmp>", &config),
            "<xmp>a & b</xmp>"
        );
        assert_eq!(
            sanitize_xhtml("<xmp>a & b</xmp>", &config),
            "<xmp>a &amp; b</xmp>"
        );
        let config = MermaidConfig::from_value(
            json!({"securityLevel":"loose","dompurifyConfig":{"FORBID_CONTENTS":[]}}),
        );
        assert_eq!(
            sanitize_text("<xmp><img src=x onerror=alert(1)></xmp>", &config),
            ""
        );
    }

    #[test]
    fn xhtml_serialization_drops_unbound_or_non_xml_attribute_names() {
        let config = MermaidConfig::from_value(json!({"securityLevel":"loose","dompurifyConfig":{
            "ADD_ATTR":["custom:attr", "a?b", "1attr"]
        }}));
        assert_eq!(
            sanitize_xhtml("<b custom:attr='x' a?b='y' 1attr='z'>ok</b>", &config),
            "<b>ok</b>"
        );
        assert_eq!(
            sanitize_xhtml("<b title='a&#10;b&#9;c&#13;d'>ok</b>", &config),
            "<b title=\"a&#10;b&#9;c&#13;d\">ok</b>"
        );
    }

    #[test]
    fn explicitly_allowed_noscript_cannot_reactivate_serialized_markup() {
        let config = MermaidConfig::from_value(
            json!({"securityLevel":"loose", "dompurifyConfig":{"ADD_TAGS":["noscript", "xmp"]}}),
        );
        let text = "<body><noscript>&lt;img src=x onerror=alert(1)&gt;</noscript></body>";
        for input in [
            text,
            "<body><noscript>&lt;/noscript&gt;&lt;img src=x onerror=alert(1)&gt;</noscript></body>",
            "<body><noscript><img src=x onerror=alert(1)></noscript></body>",
            "<xmp><img src=x onerror=alert(1)></xmp>",
        ] {
            assert_eq!(sanitize_text(input, &config), "", "{input}");
            assert_eq!(sanitize_xhtml(input, &config), "", "{input}");
        }
        let unsafe_config = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "dompurifyConfig": {"ADD_TAGS": ["noscript", "xmp"], "SAFE_FOR_XML": false}
        }));
        assert_eq!(
            sanitize_text(text, &unsafe_config),
            "<noscript>&lt;img src=x onerror=alert(1)&gt;</noscript>"
        );
        assert_eq!(
            sanitize_xhtml(text, &unsafe_config),
            "<noscript>&lt;img src=x onerror=alert(1)&gt;</noscript>"
        );
    }

    #[test]
    fn html5_fragment_lifecycle_is_stack_safe_on_success_and_parse_rejection() {
        // HTML5 tokenizer/tree-builder debug frames exceed 64 KiB even for one span.
        // Optimized builds retain the 64 KiB canary; both profiles test identical depth.
        let stack_bytes = if cfg!(debug_assertions) {
            512 * 1024
        } else {
            64 * 1024
        };
        std::thread::Builder::new()
            .stack_size(stack_bytes)
            .spawn(|| {
                let source = format!("{}API{}", "<span>".repeat(2048), "</span>".repeat(2048));
                let output = sanitize_xhtml(&source, &cfg_strict());
                assert_eq!(output, source);
                struct Reject(usize);
                impl SanitizeOutputSink for Reject {
                    type Error = ();
                    fn check_parse_storage(
                        &self,
                        _: usize,
                        nodes: usize,
                        _: usize,
                    ) -> Result<(), ()> {
                        if nodes > self.0 { Err(()) } else { Ok(()) }
                    }
                    fn checked_output_len(
                        &self,
                        current: usize,
                        additional: usize,
                    ) -> Result<usize, ()> {
                        Ok(current + additional)
                    }
                    fn string_with_capacity(&self, _: usize) -> Result<String, ()> {
                        Ok(String::new())
                    }
                    fn output_buffer(&self, _: usize) -> Result<Vec<u8>, ()> {
                        Ok(Vec::new())
                    }
                    fn push_output_chunk(
                        &self,
                        output: &mut Vec<u8>,
                        chunk: &[u8],
                    ) -> Result<(), ()> {
                        output.extend_from_slice(chunk);
                        Ok(())
                    }
                }
                assert!(matches!(
                    sanitize_xhtml_with_sink(&source, &cfg_strict(), &Reject(512)),
                    Err(SanitizeFailure::Output(()))
                ));
                #[derive(Clone, Copy, Debug, PartialEq, Eq)]
                enum OutputError {
                    Cancelled,
                    Refused,
                }
                struct RejectOutput(OutputError);
                impl SanitizeOutputSink for RejectOutput {
                    type Error = OutputError;
                    fn checked_output_len(
                        &self,
                        current: usize,
                        additional: usize,
                    ) -> Result<usize, Self::Error> {
                        Ok(current + additional)
                    }
                    fn string_with_capacity(&self, _: usize) -> Result<String, Self::Error> {
                        Ok(String::new())
                    }
                    fn output_buffer(&self, _: usize) -> Result<Vec<u8>, Self::Error> {
                        Ok(Vec::new())
                    }
                    fn push_output_chunk(
                        &self,
                        _: &mut Vec<u8>,
                        _: &[u8],
                    ) -> Result<(), Self::Error> {
                        Err(self.0)
                    }
                }
                for error in [OutputError::Cancelled, OutputError::Refused] {
                    // The full deep tree exists before the first serializer output
                    // callback fails. Both errors must survive flat-tree cleanup.
                    assert_eq!(
                        sanitize_xhtml_with_sink(&source, &cfg_strict(), &RejectOutput(error),),
                        Err(SanitizeFailure::Output(error))
                    );
                }
                for input in [
                    "<b><p><i>one</b>two</i></p>",
                    "<table><b><tr><td><i>one</b>two</table>",
                    "<template><table><b><tr><td>one</template>",
                    "<svg><foreignObject><b><p>one</b></foreignObject></svg>",
                ] {
                    for limit in 0..24 {
                        // Refused tree callbacks must remain inert while the HTML5
                        // builder finishes the current chunk's reconstruction rules.
                        let _ = sanitize_xhtml_with_sink(input, &cfg_strict(), &Reject(limit));
                    }
                }
                assert_eq!(sanitize_xhtml("<b>after", &cfg_strict()), "<b>after</b>");
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn preserved_line_breaks_match_mermaid_regex_shape() {
        assert_eq!(
            escape_html_preserving_breaks("A<br>B<BR/>C<br \t/>D<br   >E", true, &STRING_SINK)
                .unwrap(),
            "A<br/>B<br/>C<br/>D<br/>E"
        );
        assert_eq!(
            escape_html_preserving_breaks("A<br\u{00A0}/>B<br\u{FEFF}>C", true, &STRING_SINK,)
                .unwrap(),
            "A<br/>B<br/>C"
        );
        assert_eq!(mermaid_line_break_tag_end("<br / >", 0), None);
        assert_eq!(mermaid_line_break_tag_end("<brx>", 0), None);
        assert_eq!(mermaid_line_break_tag_end("</br>", 0), Some(5));
        assert_eq!(mermaid_line_break_tag_end("< br>", 0), None);
        assert_eq!(
            escape_html_preserving_breaks("#br<br>", true, &STRING_SINK).unwrap(),
            "<br/>br#"
        );
        assert_eq!(
            escape_html_preserving_breaks("<br>br#", true, &STRING_SINK).unwrap(),
            "<br/>br#"
        );
        assert_eq!(
            escape_html_preserving_breaks("#br<br>br#", true, &STRING_SINK).unwrap(),
            "<br/>br<br/>"
        );
        assert_eq!(
            escape_html_preserving_breaks("a#br#b", true, &STRING_SINK).unwrap(),
            "a<br/>b"
        );
        assert_eq!(
            escape_html_preserving_breaks("a=b", true, &STRING_SINK).unwrap(),
            "a&equals;b"
        );
        assert_eq!(
            escape_html_preserving_breaks("<b>x</b>", true, &STRING_SINK).unwrap(),
            "&lt;b&gt;x&lt;/b&gt;"
        );
    }

    #[test]
    fn sanitize_more_uses_root_html_labels_before_deprecated_flowchart_fallback() {
        let root_false = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "htmlLabels": false,
            "flowchart": { "htmlLabels": true }
        }));
        assert_eq!(
            sanitize_more(r#"<b a=1>ok</b>"#, &root_false, &STRING_SINK, false).unwrap(),
            r#"<b a=1>ok</b>"#
        );
        assert_eq!(
            sanitize_more(r#"<b a=1>ok</b>"#, &root_false, &STRING_SINK, true).unwrap(),
            "<b>ok</b>"
        );

        let root_true = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "htmlLabels": true,
            "flowchart": { "htmlLabels": false }
        }));
        assert_eq!(
            sanitize_more(r#"<b a=1>ok</b>"#, &root_true, &STRING_SINK, false).unwrap(),
            r#"<b>ok</b>"#
        );

        let deprecated_false = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": false }
        }));
        assert_eq!(
            sanitize_more(r#"<b a=1>ok</b>"#, &deprecated_false, &STRING_SINK, false).unwrap(),
            r#"<b a=1>ok</b>"#
        );
    }

    #[test]
    fn xhtml_admission_applies_both_policies_when_html_labels_are_disabled() {
        let config = MermaidConfig::from_value(json!({
            "htmlLabels": false,
            "dompurifyConfig": { "ADD_ATTR": ["custom"], "FORBID_ATTR": ["title"] }
        }));
        let text = r#"<b custom="cosmetic" title="optional">label</b>"#;
        assert_eq!(sanitize_xhtml(text, &config), "<b>label</b>");
        assert_eq!(sanitize_xhtml_in_svg_context(text, &config), "<b>label</b>");
        assert_eq!(
            sanitize_text(text, &config),
            r#"<b custom="cosmetic">label</b>"#
        );
    }

    #[test]
    fn invalid_xml_scalars_are_rejected_before_attribute_admission() {
        for scalar in ['\u{1}', '\u{fffe}', '\u{ffff}'] {
            let attribute = format!("label{scalar}text");
            assert_eq!(dompurify_normalize_dom_uri_attribute(&attribute), None);
            let text = format!(r#"<b title="{attribute}">label</b>"#);
            assert_eq!(sanitize_xhtml(&text, &cfg_strict()), "<b>label</b>");
        }
    }

    #[test]
    fn decode_attr_entities_matches_browser_attribute_semantics_without_regex() {
        assert_eq!(
            decode_attr_html_entities("javascript&colon;alert&NewLine;one&Tab;two"),
            "javascript:alert\none\ttwo"
        );
        assert_eq!(
            decode_attr_html_entities("a&#58;b&#00058;c&#058d"),
            "a:b:c:d"
        );
        let high_code_point = char::from_u32(0x3adef).expect("valid HTML numeric reference");
        assert_eq!(
            decode_attr_html_entities("a&#x3a;b&#X0003A;c&#x03adef"),
            format!("a:b:c{high_code_point}")
        );
        assert_eq!(decode_attr_html_entities("&Colon;"), "∷");
        assert_eq!(decode_attr_html_entities("&COLON;"), "&COLON;");
        assert_eq!(
            decode_attr_html_entities("&colon &newline &tab &#59; &#x3b;"),
            "&colon &newline &tab ; ;"
        );
        assert_eq!(decode_attr_html_entities("jav&#x61;script:"), "javascript:");
    }

    #[test]
    fn dompurify_attr_name_matchers_follow_source_regex_boundaries() {
        assert!(is_dompurify_data_attr_name("data-x"));
        assert!(is_dompurify_data_attr_name("data-x.y_9-"));
        assert!(is_dompurify_data_attr_name("data-\u{00B7}"));
        assert!(is_dompurify_data_attr_name("data-\u{FFFF}"));
        assert!(!is_dompurify_data_attr_name("data-"));
        assert!(!is_dompurify_data_attr_name("data-\u{00B6}"));
        assert!(!is_dompurify_data_attr_name("data-x:y"));
        assert!(!is_dompurify_data_attr_name("data-\u{10000}"));

        assert!(is_dompurify_aria_attr_name("aria-label"));
        assert!(is_dompurify_aria_attr_name("aria-foo_bar"));
        assert!(!is_dompurify_aria_attr_name("aria-"));
        assert!(!is_dompurify_aria_attr_name("aria.label"));
        assert!(!is_dompurify_aria_attr_name("aria-\u{00B7}"));
    }

    #[test]
    fn dompurify_attr_whitespace_cleanup_matches_source_regex_boundaries() {
        assert_eq!(
            remove_dompurify_attr_whitespace(
                "java\u{0000}\u{0020}\u{00A0}\u{1680}\u{180E}\u{2000}\u{2029}\u{205F}\u{3000}script:"
            ),
            "javascript:"
        );
        assert_eq!(
            remove_dompurify_attr_whitespace("java\u{0021}script:"),
            "java\u{0021}script:"
        );
        assert_eq!(
            remove_dompurify_attr_whitespace("java\u{202A}script:"),
            "java\u{202A}script:"
        );
        assert_eq!(
            remove_dompurify_attr_whitespace("java\u{FEFF}script:"),
            "java\u{FEFF}script:"
        );
    }

    #[test]
    fn dompurify_script_or_data_uri_matches_source_regex_boundaries() {
        assert!(is_dompurify_script_or_data_uri("javascript:alert(1)"));
        assert!(is_dompurify_script_or_data_uri("JavaSCRIPT:alert(1)"));
        assert!(is_dompurify_script_or_data_uri("vbscript:alert(1)"));
        assert!(is_dompurify_script_or_data_uri("_script:alert(1)"));
        assert!(is_dompurify_script_or_data_uri("1script:alert(1)"));
        assert!(is_dompurify_script_or_data_uri("data:text/html,alert(1)"));
        assert!(is_dompurify_script_or_data_uri("DATA:text/html,alert(1)"));
        assert!(!is_dompurify_script_or_data_uri("script:alert(1)"));
        assert!(!is_dompurify_script_or_data_uri("java-script:alert(1)"));
        assert!(!is_dompurify_script_or_data_uri(
            "jav\u{00E1}script:alert(1)"
        ));
        assert!(!is_dompurify_script_or_data_uri("datax:text/html,alert(1)"));
        assert!(!is_dompurify_script_or_data_uri("javascript"));
    }

    #[test]
    fn dompurify_allowed_uri_matches_source_regex_boundaries() {
        for uri in [
            "http://example.test",
            "https://example.test",
            "ftp://example.test",
            "ftps://example.test",
            "mailto:user@example.test",
            "tel:+123",
            "callto:user",
            "sms:+123",
            "cid:content-id",
            "xmpp:user@example.test",
            "matrix:r/example:example.test",
            "MATRIX:r/example:example.test",
            "/relative",
            "#fragment",
            "?query",
            "1-relative",
            ":colon-relative",
            "abc",
            "abc/path",
            "abc?query",
            "abc123:allowed-by-source-prefix",
            "abc_def:allowed-by-source-prefix",
        ] {
            assert!(is_dompurify_allowed_uri(uri), "{uri}");
        }

        for uri in [
            "",
            "javascript:alert(1)",
            "data:text/html,1",
            "foo:bar",
            "abc+def:bar",
            "abc.def:bar",
            "abc-def:bar",
        ] {
            assert!(!is_dompurify_allowed_uri(uri), "{uri}");
        }
    }

    #[test]
    fn dompurify_uri_attribute_normalization_preserves_the_representation_layer() {
        for value in [
            "https://example.test",
            "jav&#x61;script:alert(1)",
            "javascript&#58;alert(1)",
            "javascript&colon;alert(1)",
        ] {
            assert_eq!(
                dompurify_normalize_dom_uri_attribute(value).as_deref(),
                Some(value),
                "DOM: {value}"
            );
        }
        assert_eq!(
            dompurify_normalize_dom_uri_attribute(""),
            Some(String::new())
        );
        assert_eq!(
            dompurify_normalize_dom_uri_attribute("  https://example.test  "),
            Some("https://example.test".into())
        );
        assert_eq!(
            dompurify_normalize_dom_uri_attribute(" \t\n "),
            Some(String::new())
        );
        for value in [
            "java\nscript:alert(1)",
            "java\tscript:alert(1)",
            "\u{FEFF}javascript:alert(1)",
            "javascript:alert(1)",
            "data:text/html,alert(1)",
            "vbscript:alert(1)",
            "unknown:ticket",
            "about:blank",
        ] {
            assert_eq!(
                dompurify_normalize_dom_uri_attribute(value),
                None,
                "DOM: {value}"
            );
        }

        assert_eq!(
            dompurify_normalize_serialized_uri_attribute("jav&#x61;script:alert(1)"),
            None
        );
        assert_eq!(
            dompurify_normalize_serialized_uri_attribute("jav&amp;#x61;script:alert(1)"),
            Some("jav&#x61;script:alert(1)".into())
        );
        assert_eq!(
            dompurify_normalize_serialized_uri_attribute("javascript&amp;colon;ticket"),
            Some("javascript&colon;ticket".into())
        );
        assert_eq!(
            dompurify_normalize_serialized_uri_attribute("javascript&Colon;ticket"),
            Some("javascript∷ticket".into())
        );
        assert_eq!(
            dompurify_normalize_serialized_uri_attribute(""),
            Some(String::new())
        );
    }

    #[test]
    fn remove_script_strips_script_blocks_and_javascript_urls_and_events() {
        let label_string = r#"1
		Act1: Hello 1<script src="http://abc.com/script1.js"></script>1
		<b>Act2</b>:
		1<script>
			alert('script run......');
		</script>1
	1"#;

        let exactly_string = r#"1
		Act1: Hello 11
		<b>Act2</b>:
		11
	1"#;

        assert_eq!(remove_script(label_string).trim(), exactly_string);

        let url_in = r#"This is a <a href="javascript:runHijackingScript();">clean link</a> + <a href="javascript:runHijackingScript();">clean link</a>
  and <a href="javascript&colon;bypassedMining();">me too</a>"#;
        let url_out = r#"This is a <a>clean link</a> + <a>clean link</a>
  and <a>me too</a>"#;
        assert_eq!(remove_script(url_in).trim(), url_out);

        assert_eq!(
            remove_script(r#"<img onerror="alert('hello');">"#).trim(),
            "<img>"
        );
    }

    #[test]
    fn remove_script_decodes_colon_entities_before_url_validation_without_regex() {
        assert_eq!(
            remove_script(
                r#"<a href="javascript&#58;alert(1)">decimal</a><a href="javascript&#x3A;alert(1)">hex</a>"#
            ),
            "<a>decimal</a><a>hex</a>"
        );
    }

    #[test]
    fn remove_script_preserves_target_and_adds_noopener_for_blank() {
        assert_eq!(
            remove_script(
                r#"<a href="https://mermaid.js.org/" target="_blank">note about mermaid</a>"#
            )
            .trim(),
            r#"<a href="https://mermaid.js.org/" target="_blank" rel="noopener">note about mermaid</a>"#
        );

        assert_eq!(
            remove_script(
                r#"<a href="https://mermaid.js.org/" target="_self">note about mermaid</a>"#
            )
            .trim(),
            r#"<a href="https://mermaid.js.org/" target="_self">note about mermaid</a>"#
        );
    }

    #[test]
    fn malformed_select_markup_is_recovered_without_executable_children() {
        let payload = "<select><xmp><script>alert(1)</script></xmp></select>";
        for security_level in ["strict", "loose"] {
            let config = MermaidConfig::from_value(json!({
                "securityLevel": security_level,
                "htmlLabels": true
            }));
            let recovered = sanitize_text_with_sink(payload, &config, &STRING_SINK).unwrap();
            assert!(!recovered.contains("<script"), "{recovered}");
            assert!(recovered.starts_with("<select>"), "{recovered}");
            assert!(recovered.ends_with("</select>"), "{recovered}");
        }
    }

    #[test]
    fn remove_script_removes_iframes() {
        let out = remove_script(
            r#"<iframe src="http://abc.com/script1.js"></iframe>
    <iframe src="http://example.com/iframeexample"></iframe>"#,
        );
        assert_eq!(out.trim(), "");
    }

    #[test]
    fn sanitize_text_strict_runs_remove_script_and_forbids_style() {
        let cfg = cfg_strict();
        assert_eq!(
            sanitize_text(r#"<style>.x{color:red}</style><b>ok</b>"#, &cfg),
            "<b>ok</b>"
        );
        assert!(
            !sanitize_text("javajavascript:script:alert(1)", &cfg).contains("javascript:alert(1)")
        );
    }

    #[test]
    fn sanitize_text_matches_mermaid_common_spec_minimally() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true }
        }));
        let malicious = "javajavascript:script:alert(1)";
        let out = sanitize_text(malicious, &cfg);
        assert!(!out.contains("javascript:alert(1)"));
    }

    #[test]
    fn unformatted_ascii_paragraph_fast_path_obeys_the_effective_sanitizer_policy() {
        let input = "<p>ASCII 123  Label</p>";
        for (config, expected) in [
            (json!({ "securityLevel": "strict" }), input),
            (json!({ "securityLevel": "antiscript" }), input),
            (json!({ "securityLevel": "sandbox" }), input),
            (json!({ "securityLevel": "loose" }), input),
            (
                json!({
                    "securityLevel": "strict",
                    "dompurifyConfig": { "FORBID_TAGS": ["p"] }
                }),
                "ASCII 123  Label",
            ),
            (
                json!({
                    "securityLevel": "loose",
                    "dompurifyConfig": { "ALLOWED_TAGS": [] }
                }),
                "ASCII 123  Label",
            ),
            (
                json!({
                    "securityLevel": "loose",
                    "dompurifyConfig": {
                        "ALLOWED_TAGS": [],
                        "ADD_TAGS": ["P"]
                    }
                }),
                input,
            ),
            (
                json!({
                    "securityLevel": "loose",
                    "dompurifyConfig": {
                        "FORBID_TAGS": ["p"],
                        "KEEP_CONTENT": false
                    }
                }),
                "",
            ),
            (
                json!({
                    "securityLevel": "custom",
                    "htmlLabels": false
                }),
                input,
            ),
        ] {
            let config = MermaidConfig::from_value(config);
            assert_eq!(sanitize_text(input, &config), expected);
        }

        let unknown_security =
            MermaidConfig::from_value(json!({ "securityLevel": "custom", "htmlLabels": true }));
        assert_ne!(sanitize_text(input, &unknown_security), input);
    }

    #[test]
    fn string_paragraph_grammar_matches_the_parser_and_policy() {
        let control = OperationControl::new();
        let configs = [
            cfg_strict(),
            MermaidConfig::from_value(json!({
                "securityLevel": "loose",
                "dompurifyConfig": { "FORBID_TAGS": ["P"] }
            })),
            MermaidConfig::from_value(json!({ "securityLevel": "custom", "htmlLabels": true })),
        ];
        for (input, extended) in [
            ("<p>(Build_42: 项目/A-B, ready?!) </p>", true),
            ("<p>日本語 한국어 العربية Étude 𝟙</p>", true),
            ("<p> ? </p>", true),
            ("<p></p>", false),
            ("<p>A &amp; B</p>", false),
            ("<p>A > B</p>", false),
            ("<p>e\u{301} 🧪</p>", false),
            ("<p>A\u{a0}B</p>", false),
            ("<p>A\r\nB</p>", false),
            ("<p>A\0B</p>", false),
            ("<p><b>项目</b></p>", false),
        ] {
            assert_eq!(is_unformatted_paragraph(input, true), extended, "{input:?}");
            assert!(!is_unformatted_paragraph(input, false), "{input:?}");
            for config in &configs {
                assert_eq!(
                    sanitize_text(input, config),
                    sanitize_text_with_sink(input, config, &STRING_SINK).unwrap(),
                );
                let xhtml = sanitize_xhtml(input, config);
                assert_eq!(
                    xhtml,
                    sanitize_xhtml_with_sink(input, config, &STRING_SINK).unwrap(),
                );
                assert_eq!(
                    sanitize_xhtml_controlled(input, config, &control).unwrap(),
                    xhtml,
                    "{input:?}",
                );
            }
        }
    }

    #[test]
    fn string_paragraph_size_fallback_keeps_the_ascii_shortcut() {
        let config = cfg_strict();
        let fill = "a".repeat(fragment::CHUNK_BYTES - "<p>项𠀀?</p>".len());
        let exact = format!("<p>项𠀀?{fill}</p>");
        let oversized = format!("<p>项𠀀?{fill}a</p>");
        assert!(is_unformatted_paragraph(&exact, true));
        assert!(!is_unformatted_paragraph(&oversized, true));
        assert_eq!(sanitize_text(&exact, &config), exact);
        assert_eq!(sanitize_xhtml(&oversized, &config), oversized);

        let ascii = format!("<p>{}</p>", "a".repeat(fragment::CHUNK_BYTES));
        assert!(is_unformatted_paragraph(&ascii, true));
        assert!(is_unformatted_paragraph(&ascii, false));
    }

    #[test]
    fn sanitize_text_preserves_mermaid_line_break_tags_without_regex() {
        let cfg = MermaidConfig::from_value(json!({
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text("A<br \t/>B<BR>C", &cfg);
        assert!(out.contains("A<br"));
        assert!(out.contains(">B<br"));
        assert!(out.ends_with(">C"));
        assert!(!out.contains("&lt;br"));
    }

    #[test]
    fn html_fragment_sanitization_serializes_entity_authored_angle_text() {
        let cfg = MermaidConfig::from_value(json!({
            "htmlLabels": false,
            "flowchart": { "htmlLabels": false }
        }));
        let source = "x &lt; y and y > z";

        assert_eq!(sanitize_text(source, &cfg), source);
        assert_eq!(
            sanitize_text_as_html_fragment(source, &cfg),
            "x &lt; y and y > z"
        );
        assert_eq!(
            sanitize_text_as_html_fragment(r#"<span title="a > b">x > y</span>"#, &cfg),
            r#"<span title="a > b">x &gt; y</span>"#
        );
    }

    #[test]
    fn controlled_html_fragment_preserves_shape_label_projection() {
        let config = MermaidConfig::from_value(json!({
            "htmlLabels": false,
            "dompurifyConfig": { "FORBID_ATTR": ["title"] }
        }));
        let control = OperationControl::new();
        for (input, expected) in [
            ("", ""),
            ("Price &#36;5", "Price &#36;5"),
            (r#"<b title="note">A > B</b>"#, "<b>A &gt; B</b>"),
        ] {
            assert_eq!(sanitize_text_as_html_fragment(input, &config), expected);
            assert_eq!(
                sanitize_text_as_html_fragment_controlled(input, &config, &control).unwrap(),
                expected
            );
        }
        control.cancel();
        let cancelled = control.checkpoint().unwrap_err();
        assert_eq!(
            sanitize_text_as_html_fragment_controlled("<b>Label</b>", &config, &control),
            Err(cancelled)
        );
    }

    #[test]
    fn html_fragment_sanitization_removes_comments_without_losing_following_text() {
        let cfg = MermaidConfig::from_value(json!({
            "htmlLabels": false,
            "flowchart": { "htmlLabels": false }
        }));

        assert_eq!(
            sanitize_text_as_html_fragment(
                r#"<span title="a > b">a > c</span><!-- x > y --><span>b</span>"#,
                &cfg,
            ),
            r#"<span title="a > b">a &gt; c</span><span>b</span>"#
        );
    }

    #[test]
    fn sanitize_text_sandbox_runs_remove_script_like_mermaid() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "sandbox",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(r#"<b a=1>ok</b><br/>x"#, &cfg);
        assert!(out.contains("<b"));
        assert!(out.contains("ok"));
        assert!(out.contains("<br"));
        assert!(!out.contains("&lt;"));
        assert!(!out.contains("&equals;"));
    }

    #[test]
    fn sanitize_text_dompurify_config_add_attr_allows_onclick_like_dompurify() {
        // Mermaid supports passing `dompurifyConfig` through to DOMPurify.
        // Reference: `repo-ref/mermaid/packages/mermaid/src/diagrams/common/common.ts`.
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": { "ADD_ATTR": ["onclick"] }
        }));
        assert_eq!(
            sanitize_text(r#"<b onclick="alert(1)">ok</b>"#, &cfg),
            r#"<b onclick="alert(1)">ok</b>"#
        );
    }

    #[test]
    fn sanitize_text_dompurify_config_forbid_attr_removes_href_like_dompurify() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": { "FORBID_ATTR": ["href"] }
        }));
        assert_eq!(sanitize_text(r#"<a href="/x">y</a>"#, &cfg), "<a>y</a>");
    }

    #[test]
    fn sanitize_text_dompurify_forbid_attr_overrides_aria_and_data_defaults() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": {
                "FORBID_ATTR": ["aria-label", "data-secret"]
            }
        }));

        assert_eq!(
            sanitize_text(
                r#"<span aria-label="visible" data-secret="hidden" title="kept">text</span>"#,
                &cfg,
            ),
            r#"<span title="kept">text</span>"#,
        );
    }

    #[test]
    fn sanitize_text_dompurify_defaults_strip_unknown_attribute_and_keep_style_attr() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true }
        }));
        assert_eq!(sanitize_text(r#"<b foo="bar">ok</b>"#, &cfg), "<b>ok</b>");
        assert_eq!(
            sanitize_text(r#"<b style="color:red">ok</b>"#, &cfg),
            r#"<b style="color:red">ok</b>"#
        );
    }

    #[test]
    fn sanitize_text_dompurify_defaults_remove_unknown_tag_keep_content() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true }
        }));
        assert_eq!(
            sanitize_text(r#"<custom-tag onclick="alert(1)">x</custom-tag>"#, &cfg),
            "x"
        );
    }

    #[test]
    fn sanitize_text_dompurify_defaults_allow_aria_and_data_attrs() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(
            r#"<b data-x="1" data-x.y_9-="2" aria-label="x" aria-foo_bar="y" data-x:y="bad" aria.foo="bad" foo="bar">ok</b>"#,
            &cfg,
        );
        assert!(!out.contains("foo="));
        assert!(!out.contains("data-x:y="));
        assert!(!out.contains("aria.foo="));
        assert!(out.contains(r#"data-x="1""#));
        assert!(out.contains(r#"data-x.y_9-="2""#));
        assert!(out.contains(r#"aria-label="x""#));
        assert!(out.contains(r#"aria-foo_bar="y""#));
        assert!(out.starts_with("<b"));
        assert!(out.ends_with(">ok</b>"));

        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": { "ALLOW_DATA_ATTR": false, "ALLOW_ARIA_ATTR": false }
        }));
        assert_eq!(
            sanitize_text(
                r#"<b data-x="1" data-x.y_9-="2" aria-label="x">ok</b>"#,
                &cfg
            ),
            "<b>ok</b>"
        );
    }

    #[test]
    fn sanitize_text_strips_renderer_reserved_math_data_attributes() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(
            concat!(
                r#"<span class="merman-prepared-math" data-user-value="kept" "#,
                r#"data-merman-math-native="unavailable" "#,
                r#"data-merman-prepared-math-native="v1" "#,
                r#"data-merman-prepared-math-occurrence="flowchart/node-label/0" "#,
                r#"data-merman-prepared-math-width="10">x</span>"#,
            ),
            &cfg,
        );

        assert!(out.contains(r#"data-user-value="kept""#), "{out}");
        assert!(!out.contains("data-merman-math-"), "{out}");
        assert!(!out.contains("data-merman-prepared-math-"), "{out}");
    }

    #[test]
    fn sanitize_text_allows_svg_elements_inside_svg_container() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(
            r#"<svg><path fill="currentColor" d="M224 0c-17.7 0-32 14.3-32 32v19.2"/></svg>"#,
            &cfg,
        );
        assert!(out.contains("<svg"));
        assert!(out.contains("<path"));
        assert!(out.contains("fill=\"currentColor\""));
        assert!(out.contains("d=\"M224 0c-17.7"));
    }

    #[test]
    fn sanitize_text_strips_javascript_xlink_href_in_svg() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(
            r#"<svg><a xlink:href="javascript:alert(1)">x</a></svg>"#,
            &cfg,
        );
        assert!(out.contains("<svg"));
        assert!(out.contains("<a"));
        assert!(out.contains(">x</a>"));
        assert!(!out.to_ascii_lowercase().contains("javascript:"));
        assert!(!out.to_ascii_lowercase().contains("xlink:href"));
    }

    #[test]
    fn sanitize_text_strips_javascript_href_after_dompurify_attr_whitespace_cleanup() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text("<a href=\"java\u{00A0}script:alert(1)\">x</a>", &cfg);
        assert!(out.contains("<a"));
        assert!(out.contains(">x</a>"));
        assert!(!out.to_ascii_lowercase().contains("javascript:"));
        assert!(!out.to_ascii_lowercase().contains("href="));
    }

    #[test]
    fn sanitize_text_strips_script_schemes_obfuscated_with_html_character_references() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(
            concat!(
                r#"<a href="jav&#x61;script:alert(1)">hex</a>"#,
                r#"<a href="java&#115;cript:alert(2)">decimal</a>"#,
                r#"<a href="https://mermaid.js.org/">safe</a>"#,
            ),
            &cfg,
        );

        assert!(out.contains(">hex</a>"));
        assert!(out.contains(">decimal</a>"));
        assert_eq!(out.matches("href=").count(), 1, "{out}");
        assert!(out.contains(r#"href="https://mermaid.js.org/""#));
    }

    #[test]
    fn sanitize_text_dompurify_allowed_uri_matches_pinned_source_schemes() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(
            r#"<a href="matrix:r/example:example.test">matrix</a><a href="foo:bar">foo</a>"#,
            &cfg,
        );
        assert!(out.contains(r#"href="matrix:r/example:example.test""#));
        assert!(out.contains(">matrix</a>"));
        assert!(out.contains(">foo</a>"));
        assert!(!out.contains(r#"href="foo:bar""#));
    }

    #[test]
    fn sanitize_text_allow_unknown_protocols_still_blocks_script_or_data_uri() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": { "ALLOW_UNKNOWN_PROTOCOLS": true }
        }));
        let out = sanitize_text(
            r#"<a href="foo:bar">ok</a><a href="javascript:alert(1)">bad</a><a href="data:text/html,1">data</a>"#,
            &cfg,
        );
        assert!(out.contains(r#"href="foo:bar""#));
        assert!(out.contains(">ok</a>"));
        assert!(out.contains(">bad</a>"));
        assert!(out.contains(">data</a>"));
        assert!(!out.to_ascii_lowercase().contains("javascript:"));
        assert!(!out.to_ascii_lowercase().contains("data:text/html"));
    }

    #[test]
    fn sanitize_text_dompurify_hook_target_depends_on_allow_data_attr() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true }
        }));
        let out = sanitize_text(
            r#"<a href="https://mermaid.js.org/" target="_blank">x</a>"#,
            &cfg,
        );
        assert!(out.contains("target=\"_blank\""));
        assert!(out.contains("rel=\"noopener\""));

        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "strict",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": { "ALLOW_DATA_ATTR": false }
        }));
        let out = sanitize_text(
            r#"<a href="https://mermaid.js.org/" target="_blank">x</a>"#,
            &cfg,
        );
        assert!(!out.contains("target=\"_blank\""));
        // In Mermaid strict mode, the `removeScript()` pass adds `rel=noopener` before the second
        // DOMPurify pass runs, so `rel` can remain even if the target is later removed.
        assert!(out.contains("rel=\"noopener\""));
    }

    #[test]
    fn sanitize_text_dompurify_keep_content_false_removes_custom_element_content() {
        let cfg = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": { "KEEP_CONTENT": false }
        }));
        assert_eq!(sanitize_text("<custom-tag>x</custom-tag>", &cfg), "");
    }

    #[test]
    fn html5_table_policy_keeps_explicit_and_implicit_tbody() {
        let config = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "flowchart": { "htmlLabels": true },
            "dompurifyConfig": {
                "FORBID_TAGS": ["tbody"],
                "KEEP_CONTENT": false
            }
        }));
        let expected = "<table><tbody><tr><td>one</td></tr></tbody></table>";
        for input in [
            "<table><tr><td>one</td></tr></table>",
            "<table><tbody><tr><td>one</td></tr></tbody></table>",
        ] {
            assert_eq!(sanitize_text(input, &config), expected);
            assert_eq!(sanitize_xhtml(input, &config), expected);
        }
    }

    #[test]
    fn html5_core_sink_bounds_ancestor_scan_amplification() {
        let config = MermaidConfig::from_value(json!({"securityLevel": "loose"}));
        let span = format!("{}API{}", "<span>".repeat(4096), "</span>".repeat(4096));
        assert_eq!(
            sanitize_xhtml_with_sink(&span, &config, &STRING_SINK).unwrap(),
            span
        );
        let div = format!("{}API{}", "<div>".repeat(4096), "</div>".repeat(4096));
        assert!(matches!(
            sanitize_xhtml_with_sink(&div, &config, &STRING_SINK),
            Err(SanitizeFailure::RejectedInput)
        ));
        assert_eq!(sanitize_text(&div, &config), "");
        let control = OperationControl::new();
        assert_eq!(
            sanitize_xhtml_controlled(&div, &config, &control),
            Ok(String::new())
        );
        assert_eq!(
            sanitize_xhtml_controlled("<p>after</p>", &config, &control).unwrap(),
            "<p>after</p>",
        );
    }

    #[test]
    fn controlled_xhtml_replays_sticky_cancellation() {
        use merman_model::{CancelReason, OperationPhase};

        let config = cfg_strict();
        let control = OperationControl::new().for_phase(OperationPhase::Semantic);
        control.cancel();
        let cancelled = OperationCancelled {
            phase: OperationPhase::Semantic,
            reason: CancelReason::Requested,
        };
        assert_eq!(
            sanitize_xhtml_controlled("<p>Build_42?</p>", &config, &control),
            Err(cancelled),
        );
        let emit_control = control.for_phase(OperationPhase::Emit);
        assert_eq!(
            sanitize_xhtml_controlled("<p><b>label</b></p>", &config, &emit_control),
            Err(cancelled),
        );
    }

    #[test]
    fn sanitize_text_or_array_flattens_and_sanitizes_nested_arrays() {
        let cfg = cfg_strict();

        assert_eq!(
            sanitize_text_or_array(&json!("<script>alert(1)</script><b>ok</b>"), &cfg),
            json!("<b>ok</b>")
        );
        for unchanged in [json!(42), json!(true), json!(null), json!({"k": "v"})] {
            assert_eq!(sanitize_text_or_array(&unchanged, &cfg), unchanged);
        }

        // 1-level array
        assert_eq!(
            sanitize_text_or_array(&json!(["<script>alert(1)</script>a", "<b>b</b>"]), &cfg),
            json!(["a", "<b>b</b>"])
        );

        // 2-level array
        assert_eq!(
            sanitize_text_or_array(
                &json!(["a", ["<script>alert(1)</script>b", "c"], "d"]),
                &cfg
            ),
            json!(["a", "b", "c", "d"])
        );

        // 3-level nested arrays must not bypass sanitization
        assert_eq!(
            sanitize_text_or_array(&json!([[["<script>alert(1)</script>"]]]), &cfg),
            json!([""])
        );
        assert_eq!(
            sanitize_text_or_array(&json!([[["<script>alert(1)</script>safe"]]]), &cfg),
            json!(["safe"])
        );

        // Mixed nested arrays preserve left-to-right order, flatten empty arrays, and keep
        // non-array / non-string items unchanged while sanitizing all nested strings.
        assert_eq!(
            sanitize_text_or_array(
                &json!([
                    "first",
                    [],
                    [
                        1,
                        true,
                        null,
                        {"raw": 2},
                        ["<img src=x onerror=alert(1)>", [[]], ["<b>last</b>"]]
                    ]
                ]),
                &cfg,
            ),
            json!([
                "first",
                1,
                true,
                null,
                {"raw": 2},
                r#"<img src="x">"#,
                "<b>last</b>"
            ])
        );
    }

    #[test]
    fn sanitize_text_or_array_handles_deeply_nested_arrays_without_stack_overflow() {
        let stack_bytes = if cfg!(debug_assertions) {
            512 * 1024
        } else {
            64 * 1024
        };
        std::thread::Builder::new()
            .stack_size(stack_bytes)
            .spawn(|| {
                let cfg = cfg_strict();
                let mut deep = json!("<script>alert(1)</script>deep");
                for _ in 0..2_000 {
                    deep = serde_json::Value::Array(vec![deep]);
                }

                let sanitized = sanitize_text_or_array(&deep, &cfg);
                assert_eq!(sanitized, json!(["deep"]));

                // Unwrap iteratively so serde_json::Value's recursive Drop cannot overflow the
                // constrained test stack.
                while let serde_json::Value::Array(mut items) = deep {
                    deep = items.pop().unwrap_or(serde_json::Value::Null);
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct TestCancelError;

    struct CountingCancelSink {
        checkpoints: std::cell::Cell<usize>,
        checkpoints_after_alloc: std::cell::Cell<usize>,
        checked_len_calls: std::cell::Cell<usize>,
        allocations: std::cell::Cell<usize>,
        cancel_at_checkpoint: Option<usize>,
        cancel_after_alloc_checkpoint: Option<usize>,
    }

    impl CountingCancelSink {
        fn cancel_at(checkpoint: usize) -> Self {
            Self {
                checkpoints: std::cell::Cell::new(0),
                checkpoints_after_alloc: std::cell::Cell::new(0),
                checked_len_calls: std::cell::Cell::new(0),
                allocations: std::cell::Cell::new(0),
                cancel_at_checkpoint: Some(checkpoint),
                cancel_after_alloc_checkpoint: None,
            }
        }

        fn cancel_after_alloc(checkpoint: usize) -> Self {
            Self {
                checkpoints: std::cell::Cell::new(0),
                checkpoints_after_alloc: std::cell::Cell::new(0),
                checked_len_calls: std::cell::Cell::new(0),
                allocations: std::cell::Cell::new(0),
                cancel_at_checkpoint: None,
                cancel_after_alloc_checkpoint: Some(checkpoint),
            }
        }
    }

    impl SanitizeOutputSink for CountingCancelSink {
        type Error = TestCancelError;

        fn checkpoint(&self) -> Result<(), Self::Error> {
            let count = self.checkpoints.get() + 1;
            self.checkpoints.set(count);
            if self.cancel_at_checkpoint == Some(count) {
                return Err(TestCancelError);
            }
            if self.allocations.get() > 0 {
                let after = self.checkpoints_after_alloc.get() + 1;
                self.checkpoints_after_alloc.set(after);
                if self.cancel_after_alloc_checkpoint == Some(after) {
                    return Err(TestCancelError);
                }
            }
            Ok(())
        }

        fn checked_output_len(
            &self,
            current: usize,
            additional: usize,
        ) -> Result<usize, Self::Error> {
            self.checked_len_calls.set(self.checked_len_calls.get() + 1);
            current.checked_add(additional).ok_or(TestCancelError)
        }

        fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
            self.allocations.set(self.allocations.get() + 1);
            Ok(String::with_capacity(capacity))
        }

        fn output_buffer(&self, input_len: usize) -> Result<Vec<u8>, Self::Error> {
            Ok(Vec::with_capacity(input_len))
        }

        fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Self::Error> {
            output.extend_from_slice(chunk);
            Ok(())
        }
    }

    #[test]
    fn escape_html_preserving_breaks_stops_promptly_on_cancellation_in_both_passes() {
        let long_label = "a=b<br/>".repeat(512);
        assert_eq!(long_label.len(), 4_096);

        // Pass 1 cancellation via sanitize_text_with_sink under htmlLabels: true + unknown/missing
        // securityLevel stops before allocating the output string or scanning the full label.
        for cfg_json in [
            json!({ "htmlLabels": true, "securityLevel": "custom" }),
            json!({ "htmlLabels": true }),
        ] {
            let cfg = MermaidConfig::from_value(cfg_json);
            // Checkpoint 1: sanitize_label entry; 2: pass 1 cursor == 0; 3: pass 1 cursor >= 1024.
            let sink = CountingCancelSink::cancel_at(3);
            assert_eq!(
                sanitize_text_with_sink(&long_label, &cfg, &sink),
                Err(SanitizeFailure::Output(TestCancelError)),
            );
            assert_eq!(sink.allocations.get(), 0);
            assert!(
                sink.checked_len_calls.get() < 1_500,
                "expected pass 1 to stop around 1024 bytes, checked {} items",
                sink.checked_len_calls.get(),
            );
        }

        // Pass 2 cancellation stops promptly after string_with_capacity without finishing the
        // 4,096-byte scan (which would otherwise reach at least 4 checkpoints in pass 2).
        let pass2_sink = CountingCancelSink::cancel_after_alloc(2);
        assert_eq!(
            escape_html_preserving_breaks(&long_label, true, &pass2_sink),
            Err(SanitizeFailure::Output(TestCancelError)),
        );
        assert_eq!(pass2_sink.allocations.get(), 1);
        assert_eq!(pass2_sink.checkpoints_after_alloc.get(), 2);

        // Long whitespace inside a `<br ...>` tag also observes cancellation in pass 1.
        let padded_br = format!("<br{}>", " ".repeat(4_096));
        let br_sink = CountingCancelSink::cancel_at(2);
        assert_eq!(
            escape_html_preserving_breaks(&padded_br, true, &br_sink),
            Err(SanitizeFailure::Output(TestCancelError)),
        );
        assert_eq!(br_sink.allocations.get(), 0);
        assert_eq!(br_sink.checked_len_calls.get(), 0);

        // Controlled API propagates cancellation under htmlLabels: true + missing securityLevel.
        let control = OperationControl::new();
        control.cancel();
        let cancelled = control.checkpoint().unwrap_err();
        let missing_level_cfg = MermaidConfig::from_value(json!({ "htmlLabels": true }));
        assert_eq!(
            sanitize_text_controlled(&long_label, &missing_level_cfg, &control),
            Err(cancelled),
        );
    }

    #[test]
    fn sanitize_label_checks_cancellation_before_non_xhtml_fast_path_owned_output() {
        let cases = [
            ("<p>ASCII 123 Label</p>", cfg_strict()),
            ("plain label", cfg_strict()),
            (
                "<b>label</b>",
                MermaidConfig::from_value(json!({ "htmlLabels": false })),
            ),
            (
                "plain loose",
                MermaidConfig::from_value(json!({ "securityLevel": "loose" })),
            ),
        ];

        for (input, cfg) in &cases {
            let sink = CountingCancelSink::cancel_at(1);
            assert_eq!(
                sanitize_text_with_sink(input, cfg, &sink),
                Err(SanitizeFailure::Output(TestCancelError)),
                "input={input:?}",
            );
            assert_eq!(sink.checkpoints.get(), 1, "input={input:?}");
            assert_eq!(sink.checked_len_calls.get(), 0, "input={input:?}");
            assert_eq!(sink.allocations.get(), 0, "input={input:?}");
        }

        let svg_sink = CountingCancelSink::cancel_at(1);
        assert_eq!(
            sanitize_xhtml_in_svg_context_with_sink("plain", &cfg_strict(), &svg_sink),
            Err(SanitizeFailure::Output(TestCancelError)),
        );
        assert_eq!(svg_sink.checkpoints.get(), 1);
        assert_eq!(svg_sink.checked_len_calls.get(), 0);
        assert_eq!(svg_sink.allocations.get(), 0);

        // Empty non-XHTML input still returns early without allocating.
        let empty_sink = CountingCancelSink::cancel_at(1);
        assert_eq!(
            sanitize_text_with_sink("", &cfg_strict(), &empty_sink),
            Ok(String::new()),
        );
        assert_eq!(empty_sink.allocations.get(), 0);

        // Controlled string wrapper observes cancellation on non-XHTML fast paths too.
        let control = OperationControl::new();
        control.cancel();
        let cancelled = control.checkpoint().unwrap_err();
        for (input, cfg) in &cases {
            assert_eq!(
                sanitize_text_controlled(input, cfg, &control),
                Err(cancelled),
                "input={input:?}",
            );
        }
    }

    #[test]
    fn sanitize_escape_html_break_placeholder_charges_dompurify_config() {
        struct TightWorkSink;
        impl SanitizeOutputSink for TightWorkSink {
            type Error = ();
            fn checkpoint(&self) -> Result<(), Self::Error> {
                Ok(())
            }
            fn parse_work_limit(&self, _input_bytes: usize) -> Option<usize> {
                Some(8)
            }
            fn checked_output_len(
                &self,
                current: usize,
                additional: usize,
            ) -> Result<usize, Self::Error> {
                current.checked_add(additional).ok_or(())
            }
            fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
                Ok(String::with_capacity(capacity))
            }
            fn output_buffer(&self, input_len: usize) -> Result<Vec<u8>, Self::Error> {
                Ok(Vec::with_capacity(input_len))
            }
            fn push_output_chunk(
                &self,
                output: &mut Vec<u8>,
                chunk: &[u8],
            ) -> Result<(), Self::Error> {
                output.extend_from_slice(chunk);
                Ok(())
            }
        }

        let cfg = MermaidConfig::from_value(json!({
            "htmlLabels": true,
            "dompurifyConfig": {
                "ALLOWED_TAGS": ["b", "i", "u", "s", "em", "strong", "span", "div", "br", "p"]
            }
        }));
        assert_eq!(
            sanitize_text_with_sink("a#br#b", &cfg, &TightWorkSink),
            Err(SanitizeFailure::RejectedInput)
        );
    }
}
