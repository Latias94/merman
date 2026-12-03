use super::{
    ExpansionBudget, ParseIssue, UsecaseJsonInfinity, UsecaseJsonStringEncoding, json_string,
};
use merman_model::{OperationCancelled, OperationControl, OperationControlResult, SourceSpan};
use serde::de::IgnoredAny;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::{self, Read};
use std::ops::Bound;

#[derive(Debug)]
pub(super) struct ParsedJson {
    pub value: Value,
    pub string_encoding: Option<UsecaseJsonStringEncoding>,
    pub property_order: BTreeMap<String, Vec<String>>,
    pub non_finite_numbers: BTreeMap<String, UsecaseJsonInfinity>,
}

/// Validate syntax with serde_json and construct literal objects alongside their
/// source order. JavaScript numbers that JSON.stringify emits as null retain
/// their infinity metadata.
pub(super) fn parse(
    source: &str,
    offset: usize,
    control: &OperationControl,
    budget: &mut ExpansionBudget,
) -> OperationControlResult<Result<ParsedJson, ParseIssue>> {
    control.checkpoint()?;
    let validation = if source.len() < ValidationReader::CHECKPOINT_BYTES {
        serde_json::from_str::<IgnoredAny>(source)
    } else {
        serde_json::from_reader::<_, IgnoredAny>(ValidationReader {
            bytes: source.as_bytes(),
            offset: 0,
            control,
        })
    };
    control.checkpoint()?;
    if let Err(error) = validation {
        return Ok(Err(json_error(source, offset, error)));
    }
    let encoded = json_string::contains_unpaired(source, control)?;
    let mut collector = Collector {
        source,
        offset: 0,
        base: offset,
        depth: 0,
        property_order: BTreeMap::new(),
        non_finite_numbers: BTreeMap::new(),
        encoded,
        control,
        budget,
    };
    let value = match collector.collect_value(&mut String::new()) {
        Ok(value) => value,
        Err(CollectError::Cancelled(error)) => return Err(error),
        Err(CollectError::Issue(issue)) => return Ok(Err(issue)),
        Err(CollectError::Invalid(local)) => {
            return Ok(Err(ParseIssue::new(
                "Invalid JSON token or nesting depth",
                SourceSpan::new(offset + local, offset + local),
            )));
        }
    };
    if !value.is_object() {
        return Ok(Err(ParseIssue::new(
            "JSON value must have an object root",
            SourceSpan {
                start: offset,
                end: offset,
            },
        )));
    }
    Ok(Ok(ParsedJson {
        value,
        string_encoding: encoded.then_some(UsecaseJsonStringEncoding::JsonUtf16),
        property_order: collector.property_order,
        non_finite_numbers: collector.non_finite_numbers,
    }))
}

struct ValidationReader<'a> {
    bytes: &'a [u8],
    offset: usize,
    control: &'a OperationControl,
}

impl ValidationReader<'_> {
    const CHECKPOINT_BYTES: usize = 4096;
}

impl Read for ValidationReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let within_chunk = self.offset % Self::CHECKPOINT_BYTES;
        if within_chunk == 0 {
            self.control
                .checkpoint()
                .map_err(|_| io::Error::other("Operation cancelled"))?;
        }
        let count = buffer.len().min(Self::CHECKPOINT_BYTES - within_chunk);
        let read = self.bytes.read(&mut buffer[..count])?;
        self.offset += read;
        Ok(read)
    }
}

fn json_error(source: &str, offset: usize, error: serde_json::Error) -> ParseIssue {
    let line_start = source
        .split_inclusive('\n')
        .take(error.line().saturating_sub(1))
        .map(str::len)
        .sum::<usize>();
    let mut local = if error.is_eof() {
        source.len()
    } else {
        line_start
            .saturating_add(error.column().saturating_sub(1))
            .min(source.len())
    };
    while !source.is_char_boundary(local) {
        local -= 1;
    }
    ParseIssue::new(
        format!("Invalid JSON: {error}"),
        SourceSpan {
            start: offset + local,
            end: offset + local,
        },
    )
}

struct Collector<'a> {
    source: &'a str,
    offset: usize,
    base: usize,
    depth: usize,
    non_finite_numbers: BTreeMap<String, UsecaseJsonInfinity>,
    encoded: bool,
    property_order: BTreeMap<String, Vec<String>>,
    control: &'a OperationControl,
    budget: &'a mut ExpansionBudget,
}

#[derive(Clone, Copy)]
struct ValueMetadata {
    object_order: bool,
    nested_order: bool,
    infinity: bool,
    nested_infinity: bool,
}

enum CollectError {
    Cancelled(OperationCancelled),
    Issue(ParseIssue),
    Invalid(usize),
}

impl From<OperationCancelled> for CollectError {
    fn from(error: OperationCancelled) -> Self {
        Self::Cancelled(error)
    }
}

impl Collector<'_> {
    fn skip_whitespace(&mut self) -> OperationControlResult<()> {
        let mut checked = self.offset;
        while self
            .source
            .as_bytes()
            .get(self.offset)
            .is_some_and(u8::is_ascii_whitespace)
        {
            if self.offset - checked == 4096 {
                self.control.checkpoint()?;
                checked = self.offset;
            }
            self.offset += 1;
        }
        Ok(())
    }

    fn consume(&mut self, byte: u8) -> Result<(), CollectError> {
        if self.source.as_bytes().get(self.offset) != Some(&byte) {
            return Err(CollectError::Invalid(self.offset));
        }
        self.offset += 1;
        Ok(())
    }

    fn admit(&mut self, items: usize, bytes: usize) -> Result<(), CollectError> {
        let start = self.base + self.offset;
        self.budget
            .admit(
                items,
                bytes,
                "Usecase JSON expansion",
                SourceSpan::new(start, start),
            )
            .map_err(CollectError::Issue)
    }

    fn collect_value(&mut self, pointer: &mut String) -> Result<Value, CollectError> {
        self.control.checkpoint()?;
        self.skip_whitespace()?;
        self.admit(1, 0)?;
        match self.source.as_bytes().get(self.offset) {
            Some(byte @ (b'{' | b'[')) => {
                // serde_json admits 127 nested containers before its recursion limit.
                if self.depth >= 127 {
                    return Err(CollectError::Invalid(self.offset));
                }
                let object = *byte == b'{';
                self.depth += 1;
                let result = if object {
                    self.collect_object(pointer)
                } else {
                    self.collect_array(pointer)
                };
                self.depth -= 1;
                result
            }
            Some(b'"') => self.read_string().map(Value::String),
            Some(_) => {
                // Scalars have already been validated by serde_json.
                let start = self.offset;
                while self.source.as_bytes().get(self.offset).is_some_and(|byte| {
                    !byte.is_ascii_whitespace() && !matches!(byte, b',' | b']' | b'}')
                }) {
                    if (self.offset - start).is_multiple_of(4096) {
                        self.control.checkpoint()?;
                    }
                    self.offset += 1;
                }
                let literal = &self.source[start..self.offset];
                match literal {
                    "null" => Ok(Value::Null),
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    _ => {
                        let number = literal
                            .parse::<f64>()
                            .map_err(|_| CollectError::Invalid(start))?;
                        if number.is_infinite() {
                            let infinity = if number.is_sign_negative() {
                                UsecaseJsonInfinity::Negative
                            } else {
                                UsecaseJsonInfinity::Positive
                            };
                            self.admit(1, pointer.len())?;
                            self.non_finite_numbers.insert(pointer.clone(), infinity);
                            Ok(Value::Null)
                        } else {
                            Ok(merman_model::json::number_value(number))
                        }
                    }
                }
            }
            None => Err(CollectError::Invalid(self.offset)),
        }
    }

    fn collect_object(&mut self, pointer: &mut String) -> Result<Value, CollectError> {
        self.consume(b'{')?;
        let mut order = Vec::new();
        let mut properties = HashMap::<_, (_, ValueMetadata)>::new();
        self.skip_whitespace()?;
        if self.source.as_bytes().get(self.offset) != Some(&b'}') {
            loop {
                let property = self.read_string()?;
                let parent_len = pointer.len();
                pointer.push('/');
                let mut next_checkpoint = 0;
                for (index, character) in property.char_indices() {
                    if index >= next_checkpoint {
                        self.control.checkpoint()?;
                        next_checkpoint = index + 4096;
                    }
                    match character {
                        '~' => pointer.push_str("~0"),
                        '/' => pointer.push_str("~1"),
                        _ => pointer.push(character),
                    }
                }
                if let Some((_, metadata)) = properties.get(&property) {
                    self.delete_metadata(pointer, *metadata)?;
                } else {
                    self.admit(1, property.len())?;
                    order.push(property.clone());
                }
                self.skip_whitespace()?;
                self.consume(b':')?;
                let order_count = self.property_order.len();
                let infinity_count = self.non_finite_numbers.len();
                let value = self.collect_value(pointer)?;
                let object_order = value.is_object();
                let infinity = value.is_null() && self.non_finite_numbers.len() > infinity_count;
                let metadata = ValueMetadata {
                    object_order,
                    nested_order: self.property_order.len() - order_count
                        > usize::from(object_order),
                    infinity,
                    nested_infinity: self.non_finite_numbers.len() - infinity_count
                        > usize::from(infinity),
                };
                properties.insert(property, (value, metadata));
                pointer.truncate(parent_len);
                self.skip_whitespace()?;
                if self.source.as_bytes().get(self.offset) == Some(&b'}') {
                    break;
                }
                self.consume(b',')?;
                self.skip_whitespace()?;
            }
        }
        self.consume(b'}')?;
        self.admit(1, pointer.len())?;
        let mut values = Map::new();
        for (index, property) in order.iter().enumerate() {
            if index.is_multiple_of(128) {
                self.control.checkpoint()?;
            }
            if let Some((key, (value, _))) = properties.remove_entry(property) {
                values.insert(key, value);
            }
        }
        self.property_order.insert(pointer.clone(), order);
        Ok(Value::Object(values))
    }

    fn collect_array(&mut self, pointer: &mut String) -> Result<Value, CollectError> {
        self.consume(b'[')?;
        self.skip_whitespace()?;
        let mut values = Vec::new();
        if self.source.as_bytes().get(self.offset) != Some(&b']') {
            loop {
                let parent_len = pointer.len();
                let _ = write!(pointer, "/{}", values.len());
                values.push(self.collect_value(pointer)?);
                pointer.truncate(parent_len);
                self.skip_whitespace()?;
                if self.source.as_bytes().get(self.offset) == Some(&b']') {
                    break;
                }
                self.consume(b',')?;
            }
        }
        self.consume(b']')?;
        Ok(Value::Array(values))
    }

    fn read_string(&mut self) -> Result<String, CollectError> {
        let start = self.offset;
        let token = json_string::scan(self.source, start, self.control)?;
        let bytes = if self.encoded {
            token.canonical_len().unwrap_or(usize::MAX)
        } else {
            token.utf8_len.ok_or(CollectError::Invalid(start))?
        };
        self.admit(0, bytes)?;
        self.control.checkpoint()?;
        self.offset = token.end;
        let literal = &self.source[start..self.offset];
        if self.encoded {
            json_string::canonical(literal)
        } else {
            serde_json::from_str(literal)
        }
        .map_err(|_| CollectError::Invalid(start))
    }

    fn delete_metadata(
        &mut self,
        pointer: &mut String,
        metadata: ValueMetadata,
    ) -> OperationControlResult<()> {
        if metadata.object_order {
            self.property_order.remove(pointer.as_str());
        }
        if metadata.infinity {
            self.non_finite_numbers.remove(pointer.as_str());
        }
        if !metadata.nested_order && !metadata.nested_infinity {
            return Ok(());
        }
        pointer.push('/');
        if metadata.nested_order {
            delete_descendants(&mut self.property_order, pointer, self.control)?;
        }
        if metadata.nested_infinity {
            delete_descendants(&mut self.non_finite_numbers, pointer, self.control)?;
        }
        pointer.pop();
        Ok(())
    }
}

fn delete_descendants<T>(
    entries: &mut BTreeMap<String, T>,
    prefix: &str,
    control: &OperationControl,
) -> OperationControlResult<()> {
    let start = Bound::Included(prefix);
    if entries
        .range::<str, _>((start, Bound::Unbounded))
        .next()
        .is_some_and(|(key, _)| key.starts_with(prefix))
    {
        let end = format!("{}0", &prefix[..prefix.len() - 1]);
        for _ in entries.extract_if(prefix.to_owned()..end, |_, _| true) {
            control.checkpoint()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(source: &str, offset: usize) -> Result<ParsedJson, ParseIssue> {
        super::parse(
            source,
            offset,
            &OperationControl::new(),
            &mut ExpansionBudget::default(),
        )
        .unwrap()
    }

    #[test]
    fn deep_sibling_metadata_hits_the_pointer_budget() {
        let opening = format!("{{\"{}\":", "~".repeat(500)).repeat(120);
        let closing = "}".repeat(120);
        for item in ["{}", "1e309"] {
            let source = format!(
                "{opening}[{}{item}]{closing}",
                format!("{item},").repeat(40_000)
            );
            let error = parse(&source, 0).unwrap_err();
            assert!(error.message.contains("16777216 UTF-8 bytes"), "{error:?}");
            assert!(error.span.start < source.len() / 2, "{error:?}");
        }
    }

    #[test]
    fn flat_json_values_hit_the_item_budget() {
        let source = format!("{{\"items\":[{}0]}}", "0,".repeat(200_000));
        let error = parse(&source, 0).unwrap_err();
        assert!(error.message.contains("200000 items"), "{error:?}");
    }

    #[test]
    fn string_budget_is_checked_before_decoding() {
        for (literal, encoded, bytes) in [
            (r#""aé😀\n\u0041\u00e9\u20ac\ud83d\ude00""#, false, 18),
            (r#""aé😀\n\u0041\u00e9\u20ac\ud83d\ude00""#, true, 62),
            (r#""\ud800\ud801\udc00\udc01""#, true, 26),
        ] {
            for remaining in [bytes - 1, bytes] {
                let control = OperationControl::new();
                let mut budget = ExpansionBudget {
                    bytes: ExpansionBudget::MAX_BYTES - remaining,
                    ..ExpansionBudget::default()
                };
                let mut collector = Collector {
                    source: literal,
                    offset: 0,
                    base: 0,
                    depth: 0,
                    property_order: BTreeMap::new(),
                    non_finite_numbers: BTreeMap::new(),
                    encoded,
                    control: &control,
                    budget: &mut budget,
                };
                if remaining < bytes {
                    control.cancel_after_checkpoints(1);
                    assert!(matches!(
                        collector.read_string(),
                        Err(CollectError::Issue(_))
                    ));
                    assert_eq!(collector.offset, 0);
                    assert_eq!(
                        collector.budget.bytes,
                        ExpansionBudget::MAX_BYTES - remaining
                    );
                } else {
                    let Ok(decoded) = collector.read_string() else {
                        panic!("string must fit the exact byte budget: {literal}");
                    };
                    assert_eq!(decoded.len(), bytes);
                    assert_eq!(collector.budget.bytes, ExpansionBudget::MAX_BYTES);
                }
            }
        }
    }

    #[test]
    fn controlled_validation_preserves_large_json_error_offsets() {
        for tail in ["\"x\":01}", "\"x\":true,}", "\"x\":\"bad\\q\"}", "\"x\":"] {
            let source = format!("{{\n\"prefix\":\"{}\",\n{tail}", "é".repeat(4096));
            let expected = json_error(
                &source,
                31,
                serde_json::from_str::<IgnoredAny>(&source).unwrap_err(),
            );
            let actual = parse(&source, 31).unwrap_err();
            assert_eq!(actual.span, expected.span, "{tail}");
            assert_eq!(actual.message, expected.message, "{tail}");
        }
    }

    #[test]
    fn controlled_json_observes_cancellation_in_value_collection_and_utf16_scan() {
        let siblings = format!("{{\"items\":[{}{}}}", "1e309,".repeat(4096), "null]");
        let escaped = format!(r#"{{"items":"{}"}}"#, r"\ud83d\ude00".repeat(4096));
        for (source, checkpoints, collecting) in [
            (&siblings, 40, true),
            (&escaped, 5, false),
            (&escaped, 18, false),
        ] {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(checkpoints);
            let mut budget = ExpansionBudget::default();
            assert!(super::parse(source, 0, &control, &mut budget).is_err());
            if collecting {
                assert!(budget.items > 0);
            } else {
                assert_eq!(budget.items, 0);
            }
        }
    }

    #[test]
    fn internal_serde_keys_remain_literal_at_every_depth() {
        let parsed = parse(
            r#"{"$serde_json::private::RawValue":"true","nested":[{"\u0024serde_json::private::RawValue":"{}"},{"$serde_json::private::Number":"123"}]}"#,
            0,
        )
        .unwrap();
        assert_eq!(
            parsed.value,
            json!({
                "$serde_json::private::RawValue": "true",
                "nested": [
                    {"$serde_json::private::RawValue": "{}"},
                    {"$serde_json::private::Number": "123"}
                ]
            })
        );
        assert_eq!(
            parsed.property_order[""],
            ["$serde_json::private::RawValue", "nested"]
        );
        assert_eq!(
            parsed.property_order["/nested/0"],
            ["$serde_json::private::RawValue"]
        );
    }

    #[test]
    fn numbers_follow_javascript_binary64_and_normalize_negative_zero() {
        let ParsedJson { value, .. } = parse(r#"{"safe":9007199254740991,"rounded":9007199254740993,"nested":[-9007199254740993,1e20,1e21,-0],"boundary":9223372036854775808}"#, 0).unwrap();
        assert_eq!(value["safe"], json!(9007199254740991_i64));
        assert_eq!(value["rounded"], json!(9007199254740992_i64));
        assert_eq!(value["nested"][0], json!(-9007199254740992_i64));
        assert_eq!(value["nested"][1].as_f64(), Some(1e20));
        assert_eq!(value["nested"][2].as_f64(), Some(1e21));
        assert_eq!(value["nested"][3], json!(0));
        assert_eq!(value["boundary"].as_f64(), Some(9223372036854775808.0));
        assert_ne!(value["boundary"], json!(i64::MAX));
    }

    #[test]
    fn nested_arrays_and_escaped_json_pointers_preserve_source_order() {
        let ParsedJson { property_order: order, .. } = parse(
            r#"{"a/b":{"items":[{"~name":"first","id":1},{"id":2,"details":{"enabled":true}}]},"10":10,"2":2,"empty":{},"emptyArray":[]}"#,
            0,
        )
        .expect("valid object");
        assert_eq!(
            order,
            BTreeMap::from([
                (
                    "".into(),
                    vec![
                        "a/b".into(),
                        "10".into(),
                        "2".into(),
                        "empty".into(),
                        "emptyArray".into()
                    ]
                ),
                ("/a~1b".into(), vec!["items".into()]),
                ("/a~1b/items/0".into(), vec!["~name".into(), "id".into()]),
                ("/a~1b/items/1".into(), vec!["id".into(), "details".into()]),
                ("/a~1b/items/1/details".into(), vec!["enabled".into()]),
                ("/empty".into(), vec![]),
            ])
        );
    }

    #[test]
    fn duplicate_keys_keep_first_position_and_replace_old_subtree() {
        let ParsedJson { value, property_order: order, .. } = parse(
            r#"{"entry":{"discarded":{"old":true}},"entrySibling":{"keep":true},"tail":0,"entry":{"second":2,"first":1,"\u0073econd":3}}"#,
            0,
        )
        .expect("valid object");
        assert_eq!(
            value,
            json!({"entry":{"second":3,"first":1},"entrySibling":{"keep":true},"tail":0})
        );
        assert_eq!(
            order,
            BTreeMap::from([
                (
                    "".into(),
                    vec!["entry".into(), "entrySibling".into(), "tail".into()]
                ),
                ("/entry".into(), vec!["second".into(), "first".into()]),
                ("/entrySibling".into(), vec!["keep".into()]),
            ])
        );
        let ParsedJson {
            property_order: order,
            ..
        } = parse(r#"{"a":[{"old":{}}],"a/b":{"keep":1},"a":null}"#, 0)
            .expect("valid duplicate scalar replacement");
        assert_eq!(order.len(), 2);
        assert_eq!(order["/a~1b"], vec!["keep"]);
    }

    #[test]
    fn strings_do_not_expose_delimiters_and_invalid_json_reports_source_offset() {
        let ParsedJson {
            property_order: order,
            ..
        } = parse(
            r#"{"text":"a } { [ ] \"quoted\"","nested":{"text":"{\"key\":1}"}}"#,
            0,
        )
        .expect("valid strings");
        assert_eq!(order.len(), 2);
        assert_eq!(order["/nested"], vec!["text"]);
        let error = parse("{\r\n  \"key\": true,\r\n}", 30).expect_err("trailing comma");
        assert_eq!(error.span.start, 49);
        assert!(error.message.starts_with("Invalid JSON:"));
        let error = parse(r#"{"a":"#, 7).expect_err("incomplete value");
        assert_eq!(error.span.start, 12);
        for source in ["true", "null", "[]"] {
            let error = parse(source, 12).expect_err("root must be an object");
            assert_eq!(error.span.start, 12);
            assert_eq!(error.message, "JSON value must have an object root");
        }
    }
    #[test]
    fn finite_decimal_rounding_matches_javascript_in_core_only_builds() {
        let parsed = parse(
            r#"{"fraction":0.12345678901234567,"maximum":1.7976931348623158e308}"#,
            0,
        )
        .unwrap();
        assert_eq!(parsed.value["fraction"].as_f64(), Some(0.12345678901234566));
        assert_eq!(parsed.value["maximum"].as_f64(), Some(f64::MAX));
        assert!(parsed.non_finite_numbers.is_empty());
    }

    #[test]
    fn non_finite_numbers_preserve_render_values_and_serialize_as_null() {
        let parsed = parse(r#"{"1e309":"-1e309","a/b":[1e309,-1e309,null,-0],"nested":{"~key":1e400},"underflow":1e-9999}"#, 0).unwrap();
        assert_eq!(
            parsed.value,
            json!({"1e309":"-1e309","a/b":[null,null,null,0],"nested":{"~key":null},"underflow":0})
        );
        assert_eq!(
            parsed.non_finite_numbers,
            BTreeMap::from([
                ("/a~1b/0".into(), UsecaseJsonInfinity::Positive),
                ("/a~1b/1".into(), UsecaseJsonInfinity::Negative),
                ("/nested/~0key".into(), UsecaseJsonInfinity::Positive),
            ])
        );
    }

    #[test]
    fn duplicate_keys_clear_non_finite_values_without_losing_replacement_ranges() {
        let parsed = parse(r#"{"a":1e309,"a":null,"b":{"old":[1e309]},"b":{},"c":false,"\u0063":-1e309,"cSibling":1e309}"#, 0).unwrap();
        assert_eq!(
            parsed.value,
            json!({"a":null,"b":{},"c":null,"cSibling":null})
        );
        assert_eq!(
            parsed.non_finite_numbers,
            BTreeMap::from([
                ("/c".into(), UsecaseJsonInfinity::Negative),
                ("/cSibling".into(), UsecaseJsonInfinity::Positive),
            ])
        );
        assert!(!parsed.property_order.contains_key("/b/old"));
    }

    #[test]
    fn repeated_plain_null_replacements_preserve_sibling_metadata() {
        let parent = "p".repeat(4096);
        let duplicates = r#""null":null,"empty":[0,null],"#.repeat(4096);
        let source = format!(
            r#"{{"{parent}":{{"keep":1e309,"null":-1e309,"empty":[{{"old":1e309}}],{duplicates}"tail":0}}}}"#
        );
        let parsed = parse(&source, 0).unwrap();
        assert_eq!(parsed.value[&parent]["null"], Value::Null);
        assert_eq!(parsed.value[&parent]["empty"], json!([0, null]));
        assert_eq!(
            parsed.property_order[&format!("/{parent}")],
            ["keep", "null", "empty", "tail"]
        );
        assert_eq!(parsed.property_order.len(), 2);
        assert_eq!(
            parsed.non_finite_numbers,
            BTreeMap::from([(format!("/{parent}/keep"), UsecaseJsonInfinity::Positive),])
        );
    }

    #[test]
    fn non_finite_fallback_preserves_json_validation_depth_and_offsets() {
        for source in [
            r#"{"x":NaN}"#,
            r#"{"x":Infinity}"#,
            r#"{"x":-Infinity}"#,
            r#"{"x":1e309,"bad":01}"#,
        ] {
            assert!(parse(source, 0).is_err(), "{source}");
        }
        let source = "{\n\"x\":1e309,\n\"bad\":true,\n}";
        let error = parse(source, 31).unwrap_err();
        assert_eq!(error.span.start, 31 + source.len() - 1);
        for depth in [126, 127, 128, 300] {
            let finite = format!(r#"{{"value":{}1{}}}"#, "[".repeat(depth), "]".repeat(depth));
            let infinite = finite.replacen("1", "1e309", 1);
            assert_eq!(
                parse(&finite, 0).is_ok(),
                parse(&infinite, 0).is_ok(),
                "depth {depth}"
            );
        }
    }
    fn parsed_node(source: &str) -> super::super::UsecaseJsonNode {
        let parsed = parse(source, 0).unwrap();
        super::super::UsecaseJsonNode {
            id: "Data".into(),
            value: parsed.value,
            string_encoding: parsed.string_encoding,
            property_order: parsed.property_order,
            non_finite_numbers: parsed.non_finite_numbers,
            classes: Vec::new(),
            styles: Vec::new(),
        }
    }

    #[test]
    fn unpaired_utf16_strings_are_lossless_until_the_display_boundary() {
        let node = parsed_node(
            r#"{"high":"\uD800","low":"\udc00","pair":"\ud83d\ude00","plain":"hello","replacement":"�","adjacent":"\ud800\ud801\udc00","escaped":"\ud800\n"}"#,
        );
        assert_eq!(
            node.string_encoding,
            Some(UsecaseJsonStringEncoding::JsonUtf16)
        );
        for (name, expected) in [
            ("high", vec![0xd800]),
            ("low", vec![0xdc00]),
            ("pair", vec![0xd83d, 0xde00]),
            ("replacement", vec![0xfffd]),
            ("adjacent", vec![0xd800, 0xd801, 0xdc00]),
            ("escaped", vec![0xd800, 0x000a]),
        ] {
            let key = json_string::canonical(&serde_json::to_string(name).unwrap()).unwrap();
            let value = node.value[&key].as_str().unwrap();
            assert_eq!(node.string_code_units(value).unwrap(), expected);
            assert_eq!(
                node.display_string(value).unwrap(),
                String::from_utf16_lossy(&expected)
            );
        }
        let encoded = serde_json::to_string(&node).unwrap();
        assert!(encoded.contains("\"stringEncoding\":\"json-utf16\""));
        let decoded: super::super::UsecaseJsonNode = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, node);
        let exported = node.to_javascript_json().unwrap();
        let reparsed = parsed_node(&exported);
        assert_eq!(reparsed.value, node.value);
        assert_eq!(reparsed.property_order, node.property_order);
    }

    #[test]
    fn utf16_keys_do_not_collide_with_literal_escapes_or_replacement_characters() {
        let node = parsed_node(
            r#"{"\ud800":1,"\ud801":2,"�":3,"\\ud800":4,"\uD800":5,"😀":6,"\ud83d\ude00":7}"#,
        );
        assert_eq!(node.value.as_object().unwrap().len(), 5);
        let order = &node.property_order[""];
        let units: Vec<_> = order
            .iter()
            .map(|key| node.string_code_units(key).unwrap())
            .collect();
        assert_eq!(
            units,
            [
                vec![0xd800],
                vec![0xd801],
                vec![0xfffd],
                "\\ud800".encode_utf16().collect(),
                vec![0xd83d, 0xde00]
            ]
        );
        assert_eq!(node.value[&order[0]], json!(5));
        assert_eq!(node.value[&order[4]], json!(7));
    }

    #[test]
    fn utf16_duplicate_subtrees_clear_order_and_infinity_metadata() {
        let node = parsed_node(
            r#"{"\ud800":{"old":1e309},"tail":1,"\uD800":{"final":-1e309},"text":"\udc00"}"#,
        );
        let root_order = &node.property_order[""];
        let pointer = format!("/{}", root_order[0]);
        let final_key = json_string::canonical(r#""final""#).unwrap();
        assert_eq!(
            node.property_order[&pointer].as_slice(),
            std::slice::from_ref(&final_key)
        );
        assert_eq!(
            node.non_finite_numbers,
            BTreeMap::from([(
                format!("{pointer}/{final_key}"),
                UsecaseJsonInfinity::Negative
            )])
        );
        let exported = node.to_javascript_json().unwrap();
        assert!(exported.contains("null"));
        let reparsed = parsed_node(&exported);
        assert_eq!(reparsed.value, node.value);
        assert!(reparsed.non_finite_numbers.is_empty());
    }

    #[test]
    fn ordinary_unicode_and_old_typed_json_keep_the_original_shape() {
        let node = parsed_node(r#"{"emoji":"\ud83d\ude00","text":"hello"}"#);
        assert_eq!(node.string_encoding, None);
        assert_eq!(node.value["emoji"], json!("😀"));
        assert!(matches!(
            node.display_string("hello").unwrap(),
            std::borrow::Cow::Borrowed(_)
        ));
        let serialized = serde_json::to_string(&node).unwrap();
        assert!(!serialized.contains("stringEncoding"));
        let legacy = r#"{"id":"Data","value":{"text":"hello"},"propertyOrder":{"": ["text"]},"classes":[],"styles":[]}"#;
        let legacy: super::super::UsecaseJsonNode = serde_json::from_str(legacy).unwrap();
        assert_eq!(legacy.string_encoding, None);
        assert_eq!(legacy.to_javascript_json().unwrap(), r#"{"text":"hello"}"#);
    }

    #[test]
    fn utf16_support_keeps_json_syntax_and_original_error_offsets() {
        for source in [
            r#"{"key":"\ud800",}"#,
            r#"{"key":"\ud80x"}"#,
            r#"{"key":"\ud800","bad":01}"#,
            r#"{"key":"\ud800","bad":NaN}"#,
        ] {
            let expected = serde_json::from_str::<IgnoredAny>(source).unwrap_err();
            let expected = json_error(source, 31, expected);
            let actual = parse(source, 31).unwrap_err();
            assert_eq!(actual.span, expected.span, "{source}");
        }
    }
}
