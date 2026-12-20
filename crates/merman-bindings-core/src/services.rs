use crate::{BindingError, ConstructorServiceKey, common};
#[cfg(feature = "native-fonts")]
use merman::svg::export::{NativeFontContext, NativeFontError, NativeFontLimits};
#[cfg(feature = "svg-slim")]
use std::sync::Arc;

/// Immutable binding-owned icon registry constructed through [`build_icon_registry`].
///
/// The renderer registry stays behind a private field so every binding transport receives the
/// same structured construction errors and cannot bypass the canonical admission seam.
#[cfg(feature = "svg-slim")]
#[derive(Clone)]
pub struct BindingIconRegistry {
    inner: merman::svg::IconRegistry,
}

#[cfg(feature = "svg-slim")]
impl BindingIconRegistry {
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub(crate) fn renderer_registry(&self) -> merman::svg::IconRegistry {
        self.inner.clone()
    }
}

#[cfg(feature = "svg-slim")]
impl std::fmt::Debug for BindingIconRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BindingIconRegistry")
            .field("entry_count", &self.len())
            .finish_non_exhaustive()
    }
}

/// Immutable constructor-owned services shared by a reusable binding engine.
///
/// Foreign transports remain responsible for callback admission, retention, quiescence, and
/// out-of-lock destruction. This value only carries transport-neutral Rust service objects into
/// the engine's single materialization path.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct BindingEngineServices {
    #[cfg(feature = "svg-slim")]
    host_text_measurer: Option<Arc<dyn crate::HostTextMeasurer>>,
    #[cfg(feature = "native-fonts")]
    native_font_context: Option<NativeFontContext>,
    #[cfg(feature = "svg-slim")]
    icon_registry: Option<BindingIconRegistry>,
}

impl std::fmt::Debug for BindingEngineServices {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = formatter.debug_struct("BindingEngineServices");
        #[cfg(feature = "svg-slim")]
        debug.field("host_text_measurer", &self.host_text_measurer.is_some());
        #[cfg(feature = "native-fonts")]
        debug.field("native_font_context", &self.native_font_context.is_some());
        #[cfg(feature = "svg-slim")]
        debug.field("icon_registry", &self.icon_registry.is_some());
        debug.finish_non_exhaustive()
    }
}

impl BindingEngineServices {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            #[cfg(feature = "svg-slim")]
            host_text_measurer: None,
            #[cfg(feature = "native-fonts")]
            native_font_context: None,
            #[cfg(feature = "svg-slim")]
            icon_registry: None,
        }
    }

    #[cfg(feature = "svg-slim")]
    #[must_use]
    pub fn with_host_text_measurer(mut self, measurer: Arc<dyn crate::HostTextMeasurer>) -> Self {
        self.host_text_measurer = Some(measurer);
        self
    }

    /// Installs already loaded fonts for operation-local measurement and native painting.
    ///
    /// Engine construction rejects a simultaneous host text measurer or explicit JSON text
    /// measurement selector. No font source is acquired while installing this service.
    #[cfg(feature = "native-fonts")]
    #[must_use]
    pub fn with_native_font_context(mut self, context: NativeFontContext) -> Self {
        self.native_font_context = Some(context);
        self
    }

    /// Loads caller-owned font bytes and installs strict glyph coverage for native services.
    #[cfg(feature = "native-fonts")]
    #[doc(hidden)]
    pub fn from_strict_native_font_bytes(
        fonts: Vec<Vec<u8>>,
        limits: NativeFontLimits,
        control: &crate::OperationControl,
    ) -> Result<Self, NativeFontError> {
        let context = NativeFontContext::from_font_bytes(fonts, limits, control)?
            .with_strict_glyph_coverage(true);
        Ok(Self::new().with_native_font_context(context))
    }

    #[cfg(feature = "svg-slim")]
    #[must_use]
    pub fn with_icon_registry(mut self, registry: BindingIconRegistry) -> Self {
        self.icon_registry = (!registry.is_empty()).then_some(registry);
        self
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        #[cfg(feature = "svg-slim")]
        {
            let empty = self.host_text_measurer.is_none() && self.icon_registry.is_none();
            #[cfg(feature = "native-fonts")]
            let empty = empty && self.native_font_context.is_none();
            empty
        }
        #[cfg(not(feature = "svg-slim"))]
        {
            true
        }
    }

    pub(crate) fn validate_options(
        &self,
        options: &common::BindingOptions,
    ) -> Result<(), BindingError> {
        #[cfg(feature = "native-fonts")]
        if self.native_font_context.is_some() {
            if self.host_text_measurer.is_some() {
                return Err(BindingError::invalid_argument(
                    "constructor service `native-font-context` conflicts with constructor service `host-text-measurement`",
                ));
            }
            if options.text_measurement_selector_explicit {
                return Err(BindingError::invalid_argument(
                    "constructor service `native-font-context` conflicts with explicit option `environment.text_measurement`",
                ));
            }
        }
        #[cfg(feature = "svg-slim")]
        if self.host_text_measurer.is_some() && options.text_measurement_selector_explicit {
            return Err(BindingError::invalid_argument(
                "constructor service `host-text-measurement` conflicts with explicit option `environment.text_measurement`",
            ));
        }
        #[cfg(not(feature = "svg-slim"))]
        let _ = options;
        Ok(())
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn host_text_measurer(&self) -> Option<Arc<dyn crate::HostTextMeasurer>> {
        self.host_text_measurer.as_ref().map(Arc::clone)
    }

    #[cfg(feature = "native-fonts")]
    pub(crate) fn native_font_context(&self) -> Option<NativeFontContext> {
        self.native_font_context.clone()
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn icon_registry(&self) -> Option<merman::svg::IconRegistry> {
        self.icon_registry
            .as_ref()
            .map(BindingIconRegistry::renderer_registry)
    }

    pub(crate) fn service_keys(&self) -> impl Iterator<Item = ConstructorServiceKey> {
        #[cfg(feature = "svg-slim")]
        {
            [
                self.host_text_measurer
                    .is_some()
                    .then_some(ConstructorServiceKey::HostTextMeasurement),
                self.icon_registry
                    .is_some()
                    .then_some(ConstructorServiceKey::IconRegistry),
                #[cfg(feature = "native-fonts")]
                self.native_font_context
                    .is_some()
                    .then_some(ConstructorServiceKey::NativeFontContext),
            ]
            .into_iter()
            .flatten()
        }
        #[cfg(not(feature = "svg-slim"))]
        {
            std::iter::empty()
        }
    }
}

/// Checks a transport's measured JSON length and returns the next aggregate byte count.
/// The transport can validate the registration name before committing that count.
#[cfg(feature = "svg-slim")]
pub fn preflight_icon_pack_json_bytes(
    pack_index: usize,
    json_bytes: usize,
    input_bytes: usize,
) -> Result<usize, BindingError> {
    use crate::IconRegistryResourceLimitId::{MaxInputBytes, MaxPackBytes};

    let pack_bytes = u64::try_from(json_bytes).unwrap_or(u64::MAX);
    if pack_bytes > MaxPackBytes.fixed_value() {
        return Err(BindingError::icon_registry_resource_limit(
            MaxPackBytes,
            pack_bytes,
            Some(pack_index),
            "icon pack bytes exceed the fixed per-pack ceiling",
        ));
    }

    let next_input_bytes = input_bytes.checked_add(json_bytes).ok_or_else(|| {
        BindingError::icon_registry_resource_limit(
            MaxInputBytes,
            u64::MAX,
            Some(pack_index),
            "aggregate icon pack byte accounting overflowed",
        )
    })?;
    let total_bytes = u64::try_from(next_input_bytes).unwrap_or(u64::MAX);
    if total_bytes > MaxInputBytes.fixed_value() {
        return Err(BindingError::icon_registry_resource_limit(
            MaxInputBytes,
            total_bytes,
            Some(pack_index),
            "aggregate icon pack bytes exceed the fixed registry ceiling",
        ));
    }
    Ok(next_input_bytes)
}

/// Checks the registration-name byte length obtained by the transport.
#[cfg(feature = "svg-slim")]
pub fn preflight_icon_pack_registration_name_bytes(
    pack_index: usize,
    registration_name_bytes: usize,
) -> Result<(), BindingError> {
    use crate::IconRegistryResourceLimitId::MaxPrefixBytes;

    let prefix_bytes = u64::try_from(registration_name_bytes).unwrap_or(u64::MAX);
    if prefix_bytes > MaxPrefixBytes.fixed_value() {
        return Err(BindingError::icon_registry_resource_limit(
            MaxPrefixBytes,
            prefix_bytes,
            Some(pack_index),
            "icon registry registration name exceeds the fixed byte ceiling",
        ));
    }
    Ok(())
}

#[cfg(feature = "svg-slim")]
#[doc(hidden)]
#[must_use]
pub fn icon_pack_with_optional_name<'a>(
    json: &'a [u8],
    registration_name: Option<&'a str>,
) -> crate::IconPack<'a> {
    let pack = crate::IconPack::new(json);
    match registration_name {
        Some(name) => pack.with_registration_name(name),
        None => pack,
    }
}

/// Builds one immutable registry through the canonical binding error-mapping seam.
#[cfg(feature = "svg-slim")]
pub fn build_icon_registry<'a>(
    packs: impl IntoIterator<Item = crate::IconPack<'a>>,
) -> Result<BindingIconRegistry, BindingError> {
    merman::svg::IconRegistry::from_packs(packs)
        .map(|inner| BindingIconRegistry { inner })
        .map_err(BindingError::from)
}

/// Admits already loaded packs from `[{"json":"...","registrationName":"optional"}]`.
///
/// This transport envelope does not parse Iconify content or acquire pack sources. All pack
/// content and fixed constructor limits remain owned by [`build_icon_registry`].
#[cfg(feature = "svg-slim")]
pub fn build_icon_registry_from_json(
    packs_json: &[u8],
) -> Result<BindingIconRegistry, BindingError> {
    icon_pack_wire::build(packs_json)
}

#[cfg(feature = "svg-slim")]
mod icon_pack_wire {
    use super::{BindingError, BindingIconRegistry, preflight_icon_pack_json_bytes};
    use crate::{
        BindingStatus, IconRegistryResourceLimitId as Limit, icon_pack_with_optional_name,
    };
    use merman::svg::IconRegistryBuilder;
    use serde::de::{DeserializeSeed, Error, SeqAccess, Visitor};
    use serde::{Deserialize, Deserializer};
    use serde_json::value::RawValue;
    use std::borrow::Cow;

    const MAX_PACKS: usize = Limit::MaxPacks.fixed_value() as usize;
    const MAX_ENVELOPE_BYTES: usize = 6
        * (Limit::MaxInputBytes.fixed_value() as usize
            + MAX_PACKS * Limit::MaxPrefixBytes.fixed_value() as usize)
        + MAX_PACKS * br#"{"json":"","registrationName":""},"#.len()
        + 2;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct JsonPack<'a> {
        #[serde(borrow)]
        json: JsonString<'a>,
        #[serde(borrow)]
        registration_name: Option<JsonString<'a>>,
    }

    struct JsonString<'a> {
        raw: &'a str,
        content: &'a str,
        decoded_bytes: usize,
    }

    impl<'de: 'a, 'a> Deserialize<'de> for JsonString<'a> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let raw = <&RawValue>::deserialize(deserializer)?.get();
            let content = raw
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .ok_or_else(|| D::Error::custom("expected an icon pack string"))?;
            let decoded_bytes = decoded_len(content)
                .ok_or_else(|| D::Error::custom("invalid icon pack string escape"))?;
            Ok(Self {
                raw,
                content,
                decoded_bytes,
            })
        }
    }

    impl<'a> JsonString<'a> {
        fn decode(&self) -> Result<Cow<'a, str>, serde_json::Error> {
            if self.decoded_bytes == self.content.len() {
                Ok(Cow::Borrowed(self.content))
            } else {
                serde_json::from_str(self.raw).map(Cow::Owned)
            }
        }
    }

    fn decoded_len(mut content: &str) -> Option<usize> {
        let mut decoded_bytes = 0;
        while let Some((literal, escape)) = content.split_once('\\') {
            decoded_bytes += literal.len();
            if let Some(digits) = escape.strip_prefix('u') {
                let unit = unicode_unit(digits)?;
                content = digits.get(4..)?;
                if (0xd800..=0xdbff).contains(&unit) {
                    let digits = content.strip_prefix("\\u")?;
                    let low = unicode_unit(digits)?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return None;
                    }
                    decoded_bytes += 4;
                    content = digits.get(4..)?;
                } else {
                    decoded_bytes += char::from_u32(u32::from(unit))?.len_utf8();
                }
            } else {
                decoded_bytes += 1;
                content = escape.get(1..)?;
            }
        }
        Some(decoded_bytes + content.len())
    }

    fn unicode_unit(digits: &str) -> Option<u16> {
        u16::from_str_radix(digits.get(..4)?, 16).ok()
    }

    fn trim_json_whitespace(input: &str) -> &str {
        input.trim_start_matches([' ', '\t', '\r', '\n'])
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    enum PackField {
        Json,
        RegistrationName,
    }

    fn object_key(input: &str) -> Result<(PackField, &str), &'static str> {
        const MAX_KEY_BYTES: usize = 6 * "registrationName".len() + 2;

        if !input.starts_with('"') {
            return Err("expected an icon pack key string");
        }
        let bounded = &input[..input.floor_char_boundary(MAX_KEY_BYTES)];
        let mut tokens = serde_json::Deserializer::from_str(bounded).into_iter::<&RawValue>();
        let key = tokens
            .next()
            .and_then(Result::ok)
            .ok_or("invalid or oversized icon pack key string")?;
        let field = serde_json::from_str(key.get()).map_err(|_| "unknown icon pack field")?;
        Ok((field, &input[tokens.byte_offset()..]))
    }

    fn shallow_value_tail(input: &str) -> Option<&str> {
        if input.starts_with('"') {
            let mut tokens = serde_json::Deserializer::from_str(input).into_iter::<&RawValue>();
            tokens.next()?.ok()?;
            Some(&input[tokens.byte_offset()..])
        } else {
            input.strip_prefix("null")
        }
    }

    fn shallow_pack_tail(input: &str) -> Result<&str, &'static str> {
        let (close, mut tail) = if let Some(tail) = input.strip_prefix('{') {
            ('}', tail)
        } else {
            (
                ']',
                input.strip_prefix('[').ok_or("expected a flat icon pack")?,
            )
        };
        tail = trim_json_whitespace(tail);
        if let Some(rest) = tail.strip_prefix(close) {
            return Ok(rest);
        }

        let mut seen_json = false;
        let mut seen_registration_name = false;
        loop {
            if close == '}' {
                let (field, rest) = object_key(tail)?;
                let seen = match field {
                    PackField::Json => &mut seen_json,
                    PackField::RegistrationName => &mut seen_registration_name,
                };
                if std::mem::replace(seen, true) {
                    return Err("duplicate icon pack field");
                }
                tail = trim_json_whitespace(rest)
                    .strip_prefix(':')
                    .map(trim_json_whitespace)
                    .ok_or("expected a colon after the icon pack key")?;
            }
            let rest = shallow_value_tail(tail).ok_or("expected an icon pack string or null")?;
            let rest = trim_json_whitespace(rest);
            if let Some(tail) = rest.strip_prefix(close) {
                return Ok(tail);
            }
            tail = trim_json_whitespace(rest.strip_prefix(',').ok_or("expected a separator")?);
        }
    }

    enum Rejection {
        Count,
        Prefix(u64),
        JsonBytes(usize),
    }

    struct PackSeed<'a, 'de> {
        input: &'de str,
        index: usize,
        rejection: &'a mut Option<Rejection>,
    }

    impl<'de> DeserializeSeed<'de> for PackSeed<'_, 'de> {
        type Value = (JsonPack<'de>, &'de str);

        fn deserialize<D: Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<Self::Value, D::Error> {
            if self.index == MAX_PACKS {
                *self.rejection = Some(Rejection::Count);
                return Err(D::Error::custom("too many icon packs"));
            }
            let tail = shallow_pack_tail(self.input).map_err(D::Error::custom)?;
            Ok((JsonPack::deserialize(deserializer)?, tail))
        }
    }

    struct PacksVisitor<'a, 'de> {
        input: &'de str,
        packs: &'a mut Vec<JsonPack<'de>>,
        rejection: &'a mut Option<Rejection>,
    }

    impl<'de> Visitor<'de> for PacksVisitor<'_, 'de> {
        type Value = ();

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an array of already loaded icon packs")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<(), A::Error> {
            let mut tail = self.input;
            let mut input_bytes = 0;
            while let Some((pack, rest)) = sequence.next_element_seed(PackSeed {
                input: tail,
                index: self.packs.len(),
                rejection: self.rejection,
            })? {
                let index = self.packs.len();
                if let Some(name) = &pack.registration_name {
                    let actual = name.decoded_bytes as u64;
                    if actual > Limit::MaxPrefixBytes.fixed_value() {
                        *self.rejection = Some(Rejection::Prefix(actual));
                        return Err(A::Error::custom("icon pack registration name is too long"));
                    }
                }
                let json_bytes = pack.json.decoded_bytes;
                self.packs.push(pack);
                match preflight_icon_pack_json_bytes(index, json_bytes, input_bytes) {
                    Ok(next) => input_bytes = next,
                    Err(_) => {
                        *self.rejection = Some(Rejection::JsonBytes(json_bytes));
                        return Err(A::Error::custom("icon pack byte limit exceeded"));
                    }
                }
                let rest = trim_json_whitespace(rest);
                tail = trim_json_whitespace(rest.strip_prefix(',').unwrap_or(rest));
            }
            Ok(())
        }
    }

    fn invalid_envelope() -> BindingError {
        BindingError::invalid_argument(
            "invalid icon pack JSON envelope; expected an array of {json, registrationName?}",
        )
    }

    pub(super) fn build(packs_json: &[u8]) -> Result<BindingIconRegistry, BindingError> {
        if packs_json.len() > MAX_ENVELOPE_BYTES {
            return Err(BindingError::invalid_argument(
                "icon pack JSON envelope exceeds the capacity derived from fixed registry limits",
            ));
        }
        let input = std::str::from_utf8(packs_json).map_err(|error| {
            BindingError::new(
                BindingStatus::Utf8Error,
                format!("invalid icon pack JSON envelope UTF-8: {error}"),
            )
        })?;
        let tail = trim_json_whitespace(input)
            .strip_prefix('[')
            .ok_or_else(invalid_envelope)?;
        let mut deserializer = serde_json::Deserializer::from_str(input);
        let mut packs = Vec::new();
        let mut rejection = None;
        let parsed = deserializer.deserialize_seq(PacksVisitor {
            input: trim_json_whitespace(tail),
            packs: &mut packs,
            rejection: &mut rejection,
        });
        match rejection {
            Some(Rejection::Count) => {
                return Err(BindingError::icon_registry_resource_limit(
                    Limit::MaxPacks,
                    (MAX_PACKS + 1) as u64,
                    Some(MAX_PACKS),
                    "icon pack count exceeds the fixed registry ceiling",
                ));
            }
            None => {
                parsed.map_err(|_| invalid_envelope())?;
                deserializer.end().map_err(|_| invalid_envelope())?;
            }
            _ => {}
        }

        let pack_count = packs.len();
        let mut builder = IconRegistryBuilder::new();
        for (index, pack) in packs.into_iter().enumerate() {
            let name = pack
                .registration_name
                .as_ref()
                .map(JsonString::decode)
                .transpose()
                .map_err(|_| invalid_envelope())?;
            let decoded;
            let json = if let Some(Rejection::JsonBytes(bytes)) = rejection
                && index + 1 == pack_count
            {
                pack.json
                    .content
                    .as_bytes()
                    .get(..bytes)
                    .ok_or_else(invalid_envelope)?
            } else {
                decoded = pack.json.decode().map_err(|_| invalid_envelope())?;
                decoded.as_bytes()
            };
            let icon_pack = icon_pack_with_optional_name(json, name.as_deref());
            builder = builder.add_pack(icon_pack).map_err(BindingError::from)?;
        }

        if let Some(Rejection::Prefix(actual)) = rejection {
            let limit = Limit::MaxPrefixBytes;
            return Err(BindingError::icon_registry_resource_limit(
                limit,
                actual,
                Some(pack_count),
                format!(
                    "icon registry build failed (resource_limit_exceeded) in pack {pack_count}: registration name is not a valid Iconify prefix [{} actual={actual} max={}]",
                    limit.stable_id(),
                    limit.fixed_value(),
                ),
            ));
        }
        builder
            .build()
            .map(|inner| BindingIconRegistry { inner })
            .map_err(BindingError::from)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn assert_key_rejected(pack: &str, reason: &str) {
            assert_eq!(shallow_pack_tail(pack), Err(reason));
            let wire = format!("[{pack}]");
            assert_eq!(build(wire.as_bytes()).unwrap_err(), invalid_envelope());
        }

        #[test]
        fn rejects_oversized_key_without_colon() {
            let key = format!(r"{}\u0062", "a".repeat(64 * 1024));
            let pack = format!(r#"{{"{key}"}}"#);
            assert_key_rejected(&pack, "invalid or oversized icon pack key string");
            assert_key_rejected(r#"{"json"}"#, "expected a colon after the icon pack key");
        }

        #[test]
        fn rejects_unknown_and_duplicate_keys_before_values() {
            let pack = format!(r#"{{"x":0{}}}"#, r#","json":"{}""#.repeat(4096));
            assert_key_rejected(&pack, "unknown icon pack field");
            for pack in [
                r#"{"json":"{}","j\u0073on":0}"#,
                r#"{"registrationName":null,"registration\u004eame":0,"json":"{}"}"#,
            ] {
                assert_key_rejected(pack, "duplicate icon pack field");
            }
        }

        #[test]
        fn accepts_fully_escaped_key_at_raw_byte_bound() {
            let key = r"\u0072\u0065\u0067\u0069\u0073\u0074\u0072\u0061\u0074\u0069\u006f\u006e\u004e\u0061\u006d\u0065";
            let wire = format!(r#"[{{"{key}":"fleet","json":"{{\"icons\":{{}}}}"}}]"#);
            assert!(build(wire.as_bytes()).unwrap().is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_services_exist_without_optional_features() {
        let services = BindingEngineServices::new();
        assert!(services.is_empty());
        assert!(services.clone().is_empty());
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn empty_icon_registry_is_normalized_to_no_service() {
        let registry = build_icon_registry(std::iter::empty::<crate::IconPack<'_>>())
            .expect("an empty registry is a valid immutable value");
        let services = BindingEngineServices::new().with_icon_registry(registry);

        assert!(services.is_empty());
        assert!(services.icon_registry().is_none());
        assert_eq!(services.service_keys().count(), 0);
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn json_icon_admission_rejects_envelope_shape_and_preserves_pack_errors() {
        for invalid in [
            r#"{}"#,
            r#"[{}]"#,
            r#"[{"json":{}}]"#,
            r#"[{"json":null}]"#,
            r#"[{"json":"{}","registrationName":false}]"#,
            r#"[{"json":"{}","url":"https://example.invalid/pack.json"}]"#,
            r#"[{"json":"{}","json":"{}"}]"#,
            r#"[{"json":"{}","registrationName":null,"registration\u004eame":"fleet"}]"#,
            r#"[{"json":"\ud800"}]"#,
            r#"[{"json":"{}","registrationName":"\udc00"}]"#,
            r#"[] true"#,
        ] {
            let error = build_icon_registry_from_json(invalid.as_bytes()).unwrap_err();
            assert_eq!(error.status(), crate::BindingStatus::InvalidArgument);
            assert_eq!(
                error.message(),
                "invalid icon pack JSON envelope; expected an array of {json, registrationName?}"
            );
        }
        for valid in [
            r#"[]"#,
            r#"[{"j\u0073on":"{\"prefix\":\"test\",\"icons\":{}}","registrationName":null}]"#,
            r#"[["{\"prefix\":\"test\",\"icons\":{}}",null]]"#,
            r#"[{"json":"{\"prefix\":\"test\",\"icons\":{},\"info\":{\"name\":\"é\u263a\ud83d\ude80\"}}"}]"#,
        ] {
            assert!(
                build_icon_registry_from_json(valid.as_bytes())
                    .unwrap()
                    .is_empty()
            );
        }

        for json in [
            r#"{"prefix":"test","icons":{"bad":{"body":"<path>"}}}"#,
            r#"{"prefix":"test","icons":{},"icons":{}}"#,
        ] {
            let wire = serde_json::to_vec(&serde_json::json!([{
                "json": json, "registrationName": "fleet",
            }]))
            .unwrap();
            let from_json = build_icon_registry_from_json(&wire).unwrap_err();
            let direct = build_icon_registry([
                crate::IconPack::new(json.as_bytes()).with_registration_name("fleet")
            ])
            .unwrap_err();
            assert_eq!(from_json, direct);
        }
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn json_icon_admission_bounds_pack_count_and_preserves_prefix_limits() {
        let maximum = crate::IconRegistryResourceLimitId::MaxPacks.fixed_value() as usize;
        let empty = serde_json::json!({"json": r#"{"prefix":"test","icons":{}}"#});
        let exact = serde_json::to_vec(&vec![empty.clone(); maximum]).unwrap();
        assert!(build_icon_registry_from_json(&exact).unwrap().is_empty());
        for count in [maximum + 1, maximum + 2, maximum * 2] {
            let too_many = serde_json::to_vec(&vec![empty.clone(); count]).unwrap();
            let error = build_icon_registry_from_json(&too_many).unwrap_err();
            assert_eq!(error.status(), crate::BindingStatus::ResourceLimitExceeded);
            let resource = error.resource_details().unwrap();
            assert_eq!(resource.limit_id, "max_icon_registry_packs");
            assert_eq!(resource.actual, (maximum + 1) as u64);
            assert_eq!(resource.max, maximum as u64);
            assert_eq!(resource.profile, "constructor-fixed");
            assert_eq!(
                error.icon_registry_details().unwrap().pack_index,
                Some(maximum as u64)
            );
        }
        let invalid_seventeenth = format!(
            "{},{{\"json\":",
            std::str::from_utf8(&exact[..exact.len() - 1]).unwrap()
        );
        let error = build_icon_registry_from_json(invalid_seventeenth.as_bytes()).unwrap_err();
        assert_eq!(error.status(), crate::BindingStatus::ResourceLimitExceeded);
        assert_eq!(
            error.resource_details().unwrap().actual,
            (maximum + 1) as u64
        );

        let maximum = crate::IconRegistryResourceLimitId::MaxPrefixBytes.fixed_value() as usize;
        for length in [maximum, maximum + 1] {
            let name = "a".repeat(length);
            let escaped = r"\u0061".repeat(length);
            for registration_name in [&name, &escaped] {
                let wire = format!(
                    r#"[{{"registrationName":"{registration_name}","json":"{{\"icons\":{{}}}}"}}]"#
                );
                let result = build_icon_registry_from_json(wire.as_bytes());
                if length == maximum {
                    assert!(result.unwrap().is_empty());
                } else {
                    let error = result.unwrap_err();
                    let direct = build_icon_registry([
                        crate::IconPack::new(br#"{"icons":{}}"#).with_registration_name(&name)
                    ])
                    .unwrap_err();
                    assert_eq!(error, direct);
                    assert_eq!(error.status().code_name(), "MERMAN_RESOURCE_LIMIT_EXCEEDED");
                }
            }
        }
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn json_icon_admission_bounds_decoded_pack_and_aggregate_bytes() {
        use crate::IconRegistryResourceLimitId::{MaxInputBytes, MaxPackBytes};

        let maximum = MaxPackBytes.fixed_value() as usize;
        let mut oversized = r#"[{"registrationName":"fleet","json":"\u0061"#.to_owned();
        oversized.extend(std::iter::repeat_n('a', maximum + 4));
        oversized.push_str(r#""},invalid tail"#);
        let error = build_icon_registry_from_json(oversized.as_bytes()).unwrap_err();
        let direct =
            build_icon_registry([crate::IconPack::new(&oversized.as_bytes()[..maximum + 5])
                .with_registration_name("fleet")])
            .unwrap_err();
        assert_eq!(error, direct);
        assert_eq!(error.status().code_name(), "MERMAN_RESOURCE_LIMIT_EXCEEDED");
        assert_eq!(
            error.resource_details().unwrap().limit_id,
            MaxPackBytes.stable_id()
        );
        assert_eq!(error.resource_details().unwrap().actual, maximum as u64 + 5);

        let mut pack = br#"{"prefix":"test","icons":{}}"#.to_vec();
        pack.resize(maximum, b' ');
        let admitted = std::str::from_utf8(&pack).unwrap();
        let admitted = serde_json::to_string(admitted).unwrap();
        let wire = format!(
            r#"[{{"json":{admitted}}},{{"json":{admitted}}},{{"json":"\u0061","registrationName":"fleet"}},invalid tail"#
        );
        let error = build_icon_registry_from_json(wire.as_bytes()).unwrap_err();
        let direct = build_icon_registry([
            crate::IconPack::new(&pack),
            crate::IconPack::new(&pack),
            crate::IconPack::new(b"a").with_registration_name("fleet"),
        ])
        .unwrap_err();
        assert_eq!(error, direct);
        assert_eq!(error.status().code_name(), "MERMAN_RESOURCE_LIMIT_EXCEEDED");
        assert_eq!(
            error.resource_details().unwrap().limit_id,
            MaxInputBytes.stable_id()
        );
        assert_eq!(
            error.resource_details().unwrap().actual,
            MaxInputBytes.fixed_value() + 1
        );
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn json_icon_admission_reports_invalid_utf8() {
        for input in [b"\xff".as_slice(), b"[{\"json\":\"\xff\"}]", b"[]\xff"] {
            let error = build_icon_registry_from_json(input).unwrap_err();
            assert_eq!(error.status(), crate::BindingStatus::Utf8Error);
            assert_eq!(error.status().code_name(), "MERMAN_UTF8_ERROR");
        }
    }

    #[cfg(all(feature = "svg-slim", feature = "diagram-flowchart"))]
    #[test]
    fn json_icon_services_render_with_registration_override_and_engine_isolation() {
        let json = r#"{"prefix":"original","icons":{"rocket":{"body":"<path data-icon=\"json-service\" d=\"M0 0H16V16H0z\"/>"}}}"#;
        let wire = serde_json::to_vec(&serde_json::json!([{
            "json": json, "registrationName": "fleet",
        }]))
        .unwrap();
        let registry = build_icon_registry_from_json(&wire).unwrap();
        drop(wire);
        let engine = crate::BindingEngine::from_options_and_services(
            b"",
            BindingEngineServices::new().with_icon_registry(registry),
        )
        .unwrap();
        let plain = crate::BindingEngine::new(b"").unwrap();
        let source = b"flowchart TD\nA@{ icon: \"fleet:rocket\", label: \"A\" }";
        let render = |engine: &crate::BindingEngine, options: &[u8]| {
            String::from_utf8(
                engine
                    .execute(
                        crate::BindingOperationRequest::new("svg", source)
                            .with_options_json(options),
                    )
                    .unwrap()
                    .into_data(),
            )
            .unwrap()
        };
        assert!(render(&engine, b"").contains("json-service"));
        assert!(!render(&plain, b"").contains("json-service"));
        assert!(render(&engine, br#"{"svg":{"diagram_id":"override"}}"#).contains("json-service"));
        drop(engine);
        assert!(!render(&plain, b"").contains("json-service"));
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn canonical_icon_factory_preserves_structured_limit_details() {
        let maximum =
            usize::try_from(crate::IconRegistryResourceLimitId::MaxPrefixBytes.fixed_value())
                .expect("fixed prefix limit fits usize");
        let registration_name = "a".repeat(maximum + 1);
        let error = build_icon_registry([
            crate::IconPack::new(br#"{"icons":{}}"#).with_registration_name(&registration_name)
        ])
        .expect_err("registration-name limit + 1 must fail through the binding seam");

        assert_eq!(error.status(), crate::BindingStatus::ResourceLimitExceeded);
        let resource = error.resource_details().expect("resource details");
        assert_eq!(
            resource.limit_id,
            crate::IconRegistryResourceLimitId::MaxPrefixBytes.stable_id()
        );
        assert_eq!(resource.actual, u64::try_from(maximum + 1).unwrap());
        assert_eq!(resource.max, u64::try_from(maximum).unwrap());
        assert_eq!(resource.profile, "constructor-fixed");

        let icon = error.icon_registry_details().expect("icon details");
        assert_eq!(icon.kind_id, "resource_limit_exceeded");
        assert_eq!(icon.pack_index, Some(0));
        assert_eq!(icon.registration_name, None);

        let payload: serde_json::Value =
            serde_json::from_slice(&crate::binding_error_payload_json_bytes(&error))
                .expect("binding error JSON");
        assert_eq!(
            payload["details"]["resource"]["limit_id"],
            resource.limit_id
        );
        assert_eq!(payload["details"]["icon_registry"]["kind_id"], icon.kind_id);
        for duplicate in ["limit_id", "actual", "maximum"] {
            assert!(
                payload["details"]["icon_registry"].get(duplicate).is_none(),
                "icon-specific details must not duplicate resource field {duplicate:?}"
            );
        }
        assert!(!payload.to_string().contains(&registration_name));
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn canonical_icon_factory_maps_content_and_allocation_failures_by_ownership() {
        let invalid = build_icon_registry([crate::IconPack::new(
            br#"{"prefix":"test","icons":{"bad":{"body":"<path>"}}}"#,
        )])
        .expect_err("invalid XML must fail through the canonical factory");
        assert_eq!(invalid.status(), crate::BindingStatus::InvalidArgument);
        assert!(invalid.resource_details().is_none());
        assert_eq!(
            invalid
                .icon_registry_details()
                .map(|details| details.kind_id),
            Some("invalid_xml")
        );

        assert_eq!(
            crate::common::icon_registry_error_status(
                merman::svg::IconRegistryBuildErrorKind::AllocationFailed,
            ),
            crate::BindingStatus::InternalError
        );
        assert_eq!(
            crate::common::icon_registry_error_status(
                merman::svg::IconRegistryBuildErrorKind::ArithmeticOverflow,
            ),
            crate::BindingStatus::InternalError
        );

        let invalid_utf8 = build_icon_registry([crate::IconPack::new(&[0xff])])
            .expect_err("invalid pack UTF-8 must retain the transport-wide UTF-8 status");
        assert_eq!(invalid_utf8.status(), crate::BindingStatus::Utf8Error);
        assert_eq!(
            invalid_utf8
                .icon_registry_details()
                .map(|details| details.kind_id),
            Some("invalid_utf8")
        );
    }
}

#[cfg(all(
    feature = "outlined-svg",
    feature = "system-fonts",
    not(target_family = "wasm")
))]
pub(crate) fn outlined_svg_system_fonts(
    control: &crate::OperationControl,
) -> Result<NativeFontContext, NativeFontError> {
    use crate::OperationPhase;
    use std::sync::{Mutex, OnceLock, TryLockError};

    #[cfg(test)]
    OUTLINED_FONT_CATALOG_REQUESTS.with(|count| count.set(count.get() + 1));
    static CATALOG: OnceLock<NativeFontContext> = OnceLock::new();
    static DISCOVERY: Mutex<()> = Mutex::new(());
    loop {
        control.terminal_checkpoint_at(OperationPhase::Admission)?;
        if let Some(context) = CATALOG.get() {
            return Ok(context.for_operation(control));
        }
        let _guard = match DISCOVERY.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
        };
        if let Some(context) = CATALOG.get() {
            return Ok(context.for_operation(control));
        }
        let context = merman::svg::export::NativeFontOptions::default()
            .with_system_fonts(true)
            .load(control)?;
        let _ = CATALOG.set(context.for_operation(&crate::OperationControl::new()));
        return Ok(context);
    }
}

#[cfg(all(
    test,
    feature = "outlined-svg",
    feature = "system-fonts",
    not(target_family = "wasm")
))]
thread_local! {
    pub(crate) static OUTLINED_FONT_CATALOG_REQUESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
