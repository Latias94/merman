use super::order::{OrderedItems, OrderedMembers, OrderedYaml};
use super::{REWRITE_SCAN_CHECKPOINT_BYTES, checkpoint_scan_offset};
use crate::repair::{
    MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH, MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES,
};
use crate::{AnalysisCancellationToken, AnalysisCancelled};
use serde_json::{Number, Value};

const INDENT_STEP: usize = 2;
const MAX_SIMPLE_KEY_COLUMNS: usize = 1024;
const INDENT: &str = "                                                                ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WriteFailure {
    Cancelled,
    Limit,
}

impl From<AnalysisCancelled> for WriteFailure {
    fn from(_: AnalysisCancelled) -> Self {
        Self::Cancelled
    }
}

/// Emits only the YAML block subset needed for JSON-shaped frontmatter.
pub(super) struct YamlWriter<'a> {
    text: String,
    cancellation: &'a AnalysisCancellationToken,
    next_checkpoint: usize,
}

enum Frame<'a> {
    Mapping(OrderedMembers<'a>, BlockPosition),
    Sequence(OrderedItems<'a>, BlockPosition),
}

struct BlockPosition {
    column: usize,
    first_inline: bool,
}

#[derive(Clone, Copy)]
enum Prefix {
    Key { column: usize },
    Dash { column: usize },
}

impl Prefix {
    fn column(self) -> usize {
        match self {
            Self::Key { column } | Self::Dash { column } => column,
        }
    }
}

impl<'a> YamlWriter<'a> {
    pub(super) fn new(cancellation: &'a AnalysisCancellationToken) -> Self {
        Self {
            text: String::new(),
            cancellation,
            next_checkpoint: REWRITE_SCAN_CHECKPOINT_BYTES,
        }
    }

    pub(super) fn write_entry(
        &mut self,
        key: &str,
        value: &OrderedYaml<'_>,
    ) -> Result<(), WriteFailure> {
        self.write_key(key, 0, false)?;
        self.write_mapping_value(0, value, true)
    }

    /// Emits the fragment after an existing `:` at the given dedented key column.
    /// The fragment includes its leading separation and its final LF.
    pub(super) fn write_value_fragment(
        &mut self,
        key_column: usize,
        value: &OrderedYaml<'_>,
    ) -> Result<(), WriteFailure> {
        self.write_mapping_value(key_column, value, false)
    }

    fn write_mapping_value(
        &mut self,
        key_column: usize,
        value: &OrderedYaml<'_>,
        allow_block_scalars: bool,
    ) -> Result<(), WriteFailure> {
        self.cancellation.checkpoint()?;
        if key_column > MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES {
            return Err(WriteFailure::Limit);
        }
        let mut stack = Vec::new();
        self.write_value(
            value,
            Prefix::Key { column: key_column },
            &mut stack,
            allow_block_scalars,
        )?;
        while let Some(frame) = stack.last_mut() {
            let child = match frame {
                Frame::Mapping(members, position) => {
                    if let Some((key, value)) = members.next(self.cancellation)? {
                        let column = position.column;
                        self.write_key(key, column, std::mem::take(&mut position.first_inline))?;
                        Some((value, Prefix::Key { column }))
                    } else {
                        None
                    }
                }
                Frame::Sequence(items, position) => {
                    if let Some(value) = items.next() {
                        let column = position.column;
                        if !std::mem::take(&mut position.first_inline) {
                            self.indent(column)?;
                        }
                        self.push("-")?;
                        Some((value, Prefix::Dash { column }))
                    } else {
                        None
                    }
                }
            };
            if let Some((value, prefix)) = child {
                self.write_value(&value, prefix, &mut stack, allow_block_scalars)?;
            } else {
                stack.pop();
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<String, AnalysisCancelled> {
        self.cancellation.checkpoint()?;
        Ok(self.text)
    }

    fn write_value<'value>(
        &mut self,
        ordered: &OrderedYaml<'value>,
        prefix: Prefix,
        stack: &mut Vec<Frame<'value>>,
        allow_block_scalars: bool,
    ) -> Result<(), WriteFailure> {
        let column = prefix.column();
        let first_inline = matches!(prefix, Prefix::Dash { .. });
        let frame = match ordered.value {
            Value::Object(object) if !object.is_empty() => {
                self.check_depth(stack.len())?;
                let position = BlockPosition {
                    column: column + INDENT_STEP,
                    first_inline,
                };
                Some(Frame::Mapping(
                    ordered.members(object, self.cancellation)?,
                    position,
                ))
            }
            Value::Array(items) if !items.is_empty() => {
                self.check_depth(stack.len())?;
                let position = BlockPosition {
                    column: column + if first_inline { INDENT_STEP } else { 0 },
                    first_inline,
                };
                Some(Frame::Sequence(
                    ordered.items(items, self.cancellation)?,
                    position,
                ))
            }
            _ => None,
        };
        if let Some(frame) = frame {
            stack.try_reserve(1).map_err(|_| WriteFailure::Limit)?;
            self.push(if first_inline { " " } else { "\n" })?;
            stack.push(frame);
            return Ok(());
        }

        self.push(" ")?;
        match ordered.value {
            Value::Null => self.push("null")?,
            Value::Bool(value) => self.push(if *value { "true" } else { "false" })?,
            Value::Number(number) => self.write_number(number)?,
            Value::String(value) => match self.string_spelling(value, false)?.layout {
                StringLayout::Literal {
                    explicit_indent,
                    clip,
                } if allow_block_scalars => {
                    return self.write_literal(value, column + INDENT_STEP, explicit_indent, clip);
                }
                StringLayout::Literal { .. } => self.write_quoted(value)?,
                layout => self.write_string(value, layout)?,
            },
            Value::Array(_) => self.push("[]")?,
            Value::Object(_) => self.push("{}")?,
        }
        self.push("\n")
    }

    fn check_depth(&self, depth: usize) -> Result<(), WriteFailure> {
        if depth >= MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH {
            return Err(WriteFailure::Limit);
        }
        Ok(())
    }

    fn write_key(&mut self, key: &str, column: usize, inline: bool) -> Result<(), WriteFailure> {
        let spelling = self.string_spelling(key, true)?;
        let explicit = spelling.columns > MAX_SIMPLE_KEY_COLUMNS;
        if !inline {
            self.indent(column)?;
        }
        if explicit {
            self.push("? ")?;
        }
        self.write_string(key, spelling.layout)?;
        if explicit {
            self.push("\n")?;
            self.indent(column)?;
        }
        self.push(":")
    }

    fn write_number(&mut self, number: &Number) -> Result<(), WriteFailure> {
        let text = number.to_string();
        if !number.is_f64() {
            return self.push(&text);
        }
        let exponent = text.find(['e', 'E']);
        let mantissa = &text[..exponent.unwrap_or(text.len())];
        self.push(mantissa)?;
        if !mantissa.contains('.') {
            self.push(".0")?;
        }
        if let Some(index) = exponent {
            self.push("e")?;
            let power = &text[index + 1..];
            if !power.starts_with(['+', '-']) {
                self.push("+")?;
            }
            self.push(power)?;
        }
        Ok(())
    }

    fn string_spelling(&self, value: &str, key: bool) -> Result<StringSpelling, WriteFailure> {
        if value.len() > MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES {
            return Err(WriteFailure::Limit);
        }
        let bytes = value.as_bytes();
        let mut quote = needs_quotes_at_boundary(value);
        let mut numeric = matches!(bytes.first(), Some(b'0'..=b'9' | b'+' | b'-' | b'.' | b'_'));
        let radix = matches!(
            value.strip_prefix(['-', '+']).unwrap_or(value).as_bytes(),
            [b'0', b'b' | b'B' | b'o' | b'O' | b'x' | b'X', ..]
        );
        let mut has_digit = false;
        let mut previous: Option<char> = None;
        let mut first_content = None;
        let mut multiline = false;
        let mut block_safe = true;
        let mut columns = 0;
        let mut quoted_columns = 2;
        let mut next_checkpoint = REWRITE_SCAN_CHECKPOINT_BYTES;
        for (offset, character) in value.char_indices() {
            checkpoint_scan_offset(offset, &mut next_checkpoint, self.cancellation)?;
            columns += 1;
            if character == '\n' {
                multiline = true;
            } else {
                first_content.get_or_insert(character);
                block_safe &= !needs_escape(character);
            }
            quote |= needs_escape(character)
                || (character == '#' && previous.is_some_and(char::is_whitespace))
                || (character == ' ' && previous == Some(':'))
                || (key && character == ':');
            has_digit |= character.is_ascii_digit();
            numeric &= character.is_ascii_digit()
                || matches!(character, '+' | '-' | '.' | '_' | ':' | 'e' | 'E')
                || (radix
                    && (character.is_ascii_hexdigit()
                        || matches!(character, 'o' | 'O' | 'x' | 'X')));
            quoted_columns += if let Some(escape) = named_escape(character) {
                escape.len()
            } else if needs_escape(character) {
                if character <= '\u{ff}' { 4 } else { 6 }
            } else {
                1
            };
            previous = Some(character);
        }
        quote |= previous == Some(':') || (numeric && has_digit);

        let trailing = value.strip_suffix('\n');
        let (layout, columns) = if !key && matches!(value, "." | "#" | "-") {
            (StringLayout::Punctuation, 3)
        } else if !key
            && multiline
            && block_safe
            && first_content.is_some()
            && trailing.is_none_or(|content| !content.ends_with('\n'))
        {
            (
                StringLayout::Literal {
                    explicit_indent: first_content == Some(' '),
                    clip: trailing.is_some(),
                },
                0,
            )
        } else if quote {
            (StringLayout::Quoted, quoted_columns)
        } else {
            (StringLayout::Plain, columns)
        };
        Ok(StringSpelling { layout, columns })
    }

    fn write_string(&mut self, value: &str, layout: StringLayout) -> Result<(), WriteFailure> {
        match layout {
            StringLayout::Plain => self.push(value),
            StringLayout::Punctuation => {
                self.push("'")?;
                self.push(value)?;
                self.push("'")
            }
            StringLayout::Quoted => self.write_quoted(value),
            StringLayout::Literal { .. } => unreachable!(),
        }
    }

    fn write_quoted(&mut self, value: &str) -> Result<(), WriteFailure> {
        self.push("\"")?;
        let mut start = 0;
        let mut next_checkpoint = REWRITE_SCAN_CHECKPOINT_BYTES;
        for (offset, character) in value.char_indices() {
            checkpoint_scan_offset(offset, &mut next_checkpoint, self.cancellation)?;
            if let Some(escape) = named_escape(character) {
                self.push(&value[start..offset])?;
                self.push(escape)?;
            } else if needs_escape(character) {
                self.push(&value[start..offset])?;
                self.write_hex_escape(character)?;
            } else {
                continue;
            }
            start = offset + character.len_utf8();
        }
        self.push(&value[start..])?;
        self.push("\"")
    }

    fn write_hex_escape(&mut self, character: char) -> Result<(), WriteFailure> {
        const HEX: &[u8] = b"0123456789ABCDEF";
        let mut bytes = *b"\\u0000";
        let len = if character <= '\u{ff}' {
            bytes[1] = b'x';
            4
        } else {
            6
        };
        let mut code = u32::from(character);
        for digit in bytes[2..len].iter_mut().rev() {
            *digit = HEX[(code & 0xf) as usize];
            code >>= 4;
        }
        self.push(std::str::from_utf8(&bytes[..len]).expect("YAML hex escapes are ASCII"))
    }

    fn write_literal(
        &mut self,
        value: &str,
        column: usize,
        explicit_indent: bool,
        clip: bool,
    ) -> Result<(), WriteFailure> {
        self.push(if explicit_indent { "|2" } else { "|" })?;
        self.push(if clip { "\n" } else { "-\n" })?;
        for line in value.strip_suffix('\n').unwrap_or(value).split('\n') {
            if !line.is_empty() {
                self.indent(column)?;
                self.push(line)?;
            }
            self.push("\n")?;
        }
        Ok(())
    }

    fn indent(&mut self, mut column: usize) -> Result<(), WriteFailure> {
        while column >= INDENT.len() {
            self.push(INDENT)?;
            column -= INDENT.len();
        }
        self.push(&INDENT[..column])
    }

    fn push(&mut self, value: &str) -> Result<(), WriteFailure> {
        let required_len = self
            .text
            .len()
            .checked_add(value.len())
            .ok_or(WriteFailure::Limit)?;
        if required_len > MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES {
            return Err(WriteFailure::Limit);
        }
        while required_len >= self.next_checkpoint {
            self.cancellation.checkpoint()?;
            self.next_checkpoint += REWRITE_SCAN_CHECKPOINT_BYTES;
        }
        self.text
            .try_reserve(value.len())
            .map_err(|_| WriteFailure::Limit)?;
        self.text.push_str(value);
        Ok(())
    }
}

struct StringSpelling {
    layout: StringLayout,
    columns: usize,
}

enum StringLayout {
    Plain,
    Punctuation,
    Quoted,
    Literal { explicit_indent: bool, clip: bool },
}

fn needs_quotes_at_boundary(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.first().is_none_or(u8::is_ascii_whitespace)
        || bytes.last().is_some_and(u8::is_ascii_whitespace)
    {
        return true;
    }
    if matches!(
        bytes,
        [b'-' | b'?']
            | [
                b',' | b':'
                    | b'['
                    | b']'
                    | b'{'
                    | b'}'
                    | b'#'
                    | b'&'
                    | b'*'
                    | b'!'
                    | b'|'
                    | b'>'
                    | b'\''
                    | b'"'
                    | b'%'
                    | b'@'
                    | b'`',
                ..
            ]
    ) || (matches!(bytes.first(), Some(b'-' | b'?'))
        && bytes.get(1).is_some_and(u8::is_ascii_whitespace))
    {
        return true;
    }
    if value
        .strip_prefix("---")
        .or_else(|| value.strip_prefix("..."))
        .is_some_and(|rest| rest.as_bytes().first().is_none_or(u8::is_ascii_whitespace))
    {
        return true;
    }
    matches!(value, "~" | "<<" | "=" | ".")
        || matches!(
            bytes,
            [
                b'0'..=b'9',
                b'0'..=b'9',
                b'0'..=b'9',
                b'0'..=b'9',
                b'-',
                b'0'..=b'9',
                ..
            ]
        )
        || [
            "null", "true", "false", "yes", "no", "y", "n", "on", "off", "nan", "inf", ".nan",
            ".inf",
        ]
        .iter()
        .any(|word| {
            value
                .strip_prefix(['+', '-'])
                .unwrap_or(value)
                .eq_ignore_ascii_case(word)
        })
}

fn needs_escape(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}'
        )
}

fn named_escape(character: char) -> Option<&'static str> {
    Some(match character {
        '"' => "\\\"",
        '\\' => "\\\\",
        '\0' => "\\0",
        '\u{7}' => "\\a",
        '\u{8}' => "\\b",
        '\t' => "\\t",
        '\n' => "\\n",
        '\u{b}' => "\\v",
        '\u{c}' => "\\f",
        '\r' => "\\r",
        '\u{1b}' => "\\e",
        '\u{85}' => "\\N",
        '\u{2028}' => "\\L",
        '\u{2029}' => "\\P",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_core::preprocess::{parse_frontmatter_yaml_fields, split_frontmatter_block};
    use merman_model::json::ordered::{JsonOrderScope, OrderedJson};
    use serde_json::json;

    #[derive(Clone, Copy)]
    struct TrackAll;

    impl JsonOrderScope for TrackAll {
        fn member(self, _key: &str) -> Option<Self> {
            Some(self)
        }

        fn array_item(self) -> Option<Self> {
            Some(self)
        }
    }

    fn render_field(key: &str, value: &OrderedJson) -> String {
        let cancellation = AnalysisCancellationToken::new();
        let mut writer = YamlWriter::new(&cancellation);
        writer
            .write_entry(key, &OrderedYaml::field(&value.value, value.view()))
            .unwrap();
        writer.finish().unwrap()
    }

    fn assert_decodes(body: &str, key: &str, expected: &Value) {
        let document = format!("---\n{body}---\nflowchart TD\nA-->B\n");
        let frontmatter = split_frontmatter_block(&document).expect("frontmatter fences");
        let fields = parse_frontmatter_yaml_fields(&frontmatter.dedented_body)
            .unwrap_or_else(|error| panic!("{error}: {body:?}"));
        assert_eq!(fields.get(key), Some(expected), "{body:?}");
    }

    #[test]
    fn preserves_block_layout_and_takes_values_from_repair_evidence() {
        let order = OrderedJson::deserialize_with_scope(
            &mut serde_json::Deserializer::from_str(
                r#"{"theme":"retired","nodes":[{"zebra":true,"alpha":null},[0]]}"#,
            ),
            TrackAll,
        )
        .unwrap();
        let value = json!({
            "nodes": [{ "added": true }, { "alpha": null, "zebra": false }, [1, 2]],
            "theme": "dark",
            "ignoredByOrder": {},
            "tail": [],
        });
        let cancellation = AnalysisCancellationToken::new();
        let mut writer = YamlWriter::new(&cancellation);
        writer
            .write_entry("config", &OrderedYaml::field(&value, order.view()))
            .unwrap();
        let body = writer.finish().unwrap();
        assert_eq!(
            body,
            concat!(
                "config:\n  theme: dark\n  nodes:\n",
                "  - added: true\n  - zebra: false\n    alpha: null\n  - - 1\n    - 2\n",
                "  ignoredByOrder: {}\n  tail: []\n",
            )
        );
        assert_decodes(&body, "config", &value);
    }

    #[test]
    fn round_trips_ambiguous_scalars_and_literal_keys_through_frontmatter() {
        let value = json!({
            "": "",
            "null": "Null",
            "false": "true",
            "01": "012",
            "<<": "0x1234",
            "time": "12:34",
            "commas, [brackets]": "plain in block style",
            "date": "2026-11-30",
            "separator": "---",
            "items": [
                ".5", "-.5", "1e3", "1.2E+3", "+.inf", ".NaN", "yes", "~",
                "0o17", "0b11", "1_000", "&name", "*name", "!str", "# note", "a: b",
                "a # b", "a#b", "a:b", "Arial, sans-serif", "  padded ", "\u{a0}42",
                1.0, -0.0, 1.0e23, 2.0e-23, 18446744073709551615_u64,
            ],
            "two lines": "first line\nsecond line",
            "clip": "first line\nsecond line\n",
            "tail": "first\n\n",
            "with indent": " leading space\nlast line",
            "escaped": "前\0\t\r\n\"\\\u{1f}\u{85}\u{2028}\u{2029}\u{feff}\u{ffff}🙂",
        });
        let body = render_field("config", &value.clone().into());
        assert!(body.contains("  \"<<\": \"0x1234\"\n"));
        assert!(body.contains("  two lines: |-\n    first line\n    second line\n"));
        assert!(body.contains("  clip: |\n    first line\n    second line\n"));
        assert!(body.contains("  commas, [brackets]: plain in block style\n"));
        assert!(body.contains("  - Arial, sans-serif\n"));
        assert!(body.contains("  - -0.0\n"));
        assert_decodes(&body, "config", &value);

        let tail = json!(["line\n", "last\n\n"]);
        assert_decodes(&render_field("last", &tail.clone().into()), "last", &tail);
        let clip = json!("only line\n");
        assert_decodes(&render_field("last", &clip.clone().into()), "last", &clip);
    }

    #[test]
    fn emits_explicit_keys_only_past_the_yaml_simple_key_boundary() {
        let value = json!([1, 2]);
        for (key, explicit) in [("字".repeat(1024), false), ("\"".repeat(512), true)] {
            let body = render_field(&key, &value.clone().into());
            assert_eq!(body.starts_with("? "), explicit);
            assert_decodes(&body, &key, &value);
        }
    }

    #[test]
    fn mapping_value_fragment_leaves_the_key_to_the_caller() {
        let content = OrderedJson::from(json!({"theme": "dark"}));
        let cancellation = AnalysisCancellationToken::new();
        let mut writer = YamlWriter::new(&cancellation);
        writer
            .write_value_fragment(2, &OrderedYaml::field(&content.value, content.view()))
            .unwrap();
        let fragment = writer.finish().unwrap();
        assert_eq!(fragment, "\n    theme: dark\n");
        let document = format!("parent:\n  'config':{fragment}  title: unchanged\n");
        assert_decodes(
            &document,
            "parent",
            &json!({"config": content.value, "title": "unchanged"}),
        );
    }

    #[test]
    fn writer_checks_the_exact_output_and_nesting_boundaries() {
        let exact = MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES - "value: \n".len();
        let cancellation = AnalysisCancellationToken::new();
        for (len, fits) in [(exact, true), (exact + 1, false)] {
            let value = OrderedJson::from(Value::String("x".repeat(len)));
            let mut writer = YamlWriter::new(&cancellation);
            let result =
                writer.write_entry("value", &OrderedYaml::field(&value.value, value.view()));
            if fits {
                assert_eq!(result, Ok(()));
                assert_eq!(
                    writer.finish().unwrap().len(),
                    MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES
                );
            } else {
                assert_eq!(result, Err(WriteFailure::Limit));
            }
        }
        for (depth, expected) in [
            (MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH, Ok(())),
            (
                MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH + 1,
                Err(WriteFailure::Limit),
            ),
        ] {
            let value = OrderedJson::from(
                (0..depth).fold(Value::Null, |child, _| Value::Array(vec![child])),
            );
            let mut writer = YamlWriter::new(&cancellation);
            assert_eq!(
                writer.write_entry("value", &OrderedYaml::field(&value.value, value.view())),
                expected
            );
        }
    }

    #[test]
    fn writer_observes_cancellation_during_scalar_scan_and_output() {
        let text = "x".repeat(REWRITE_SCAN_CHECKPOINT_BYTES * 3);
        let value = OrderedJson::from(json!(text));
        for successful_checkpoints in [1, 3] {
            let cancellation = AnalysisCancellationToken::new();
            cancellation.cancel_after_checkpoints(successful_checkpoints);
            let mut writer = YamlWriter::new(&cancellation);
            assert_eq!(
                writer.write_entry("value", &OrderedYaml::field(&value.value, value.view())),
                Err(WriteFailure::Cancelled),
            );
        }
    }
}
