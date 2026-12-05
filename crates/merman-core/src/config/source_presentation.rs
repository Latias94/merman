//! Admission of source-provided presentation values before they enter trusted configuration.
//!
//! All source strings follow Mermaid's markup/data-URL filtering. CSS fields additionally admit
//! individual values, never declarations or stylesheets. Host configuration and output-consumer
//! CSS policies have separate owners; this is deliberately not a stylesheet sanitizer.

use crate::{OperationControl, OperationControlResult};
#[cfg(feature = "css-styles")]
use cssparser::{BasicParseErrorKind, ParseError, Parser, Token};
use merman_model::json::ordered::OrderedJsonRef;
use merman_model::source::SourceCapability;
#[cfg(feature = "css-styles")]
use merman_model::text::is_xml_1_0_char;
use serde_json::Value;
use std::fmt::Write;

#[derive(Clone, Copy)]
enum ConfigLocation<'a> {
    Root,
    Section(&'a str),
    Nested,
    Css,
    SankeyNodeColors,
    SankeyPaint,
    TreeViewIcons,
    Literal,
}

impl<'a> ConfigLocation<'a> {
    fn member(self, key: &'a str, site_config: bool) -> Self {
        match (self, key) {
            (Self::Css | Self::Literal, _) => self,
            (Self::SankeyNodeColors, _) | (Self::Section("sankey"), "linkColor") => {
                Self::SankeyPaint
            }
            (Self::TreeViewIcons, _) => Self::Literal,
            (Self::Section("sankey"), "nodeColors") => Self::SankeyNodeColors,
            (Self::Section("treeView"), "filenameIcons" | "extensionIcons") => Self::TreeViewIcons,
            _ if (site_config && key == "theme_variables")
                || is_presentation_field(key)
                || is_family_paint_field(self, key) =>
            {
                Self::Css
            }
            (Self::Root, _) => Self::Section(key),
            _ => Self::Nested,
        }
    }

    fn item(self) -> Self {
        match self {
            Self::SankeyNodeColors => Self::SankeyPaint,
            Self::TreeViewIcons => Self::Literal,
            _ => self,
        }
    }

    fn admits(self, value: &Value) -> bool {
        match self {
            Self::Css => value.as_str().is_none_or(is_css_value),
            Self::SankeyNodeColors => value.is_object() || value.is_array(),
            Self::SankeyPaint => value.as_str().is_some_and(is_css_value),
            _ => true,
        }
    }

    fn rejects_source(self, value: &Value) -> bool {
        if matches!(self, Self::SankeyNodeColors | Self::TreeViewIcons) {
            return !value.is_object();
        }
        value.as_str().is_some_and(rejects_source_string) || !self.admits(value)
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UntrustedSiteConfigError {
    #[error("site_config must be a JSON object")]
    NotObject,
    #[error("site_config.{field} is not admitted in untrusted options: {reason}")]
    HostOnly {
        field: &'static str,
        reason: &'static str,
    },
    #[error("{path} contains a CSS value that is not admitted in untrusted options")]
    PresentationValue { path: String },
    #[error("{path}: {capability}")]
    UnsupportedCapability {
        capability: SourceCapability,
        path: String,
    },
}

const HOST_ONLY_SITE_FIELDS: &[(&str, &str)] = &[
    ("themeCSS", "raw stylesheets require a trusted host"),
    ("theme_css", "raw stylesheets require a trusted host"),
    ("secure", "only the host can configure secure keys"),
    ("maxEdges", "only the host can configure parser limits"),
    ("max_edges", "only the host can configure parser limits"),
    ("maxTextSize", "only the host can configure parser limits"),
    ("max_text_size", "only the host can configure parser limits"),
    ("securityLevel", "only the host can configure SVG security"),
    ("security_level", "only the host can configure SVG security"),
    (
        "dompurifyConfig",
        "only the host can configure SVG security",
    ),
    (
        "dompurify_config",
        "only the host can configure SVG security",
    ),
];

#[derive(Clone, Copy)]
enum SiteConfigSegment<'a> {
    Key(&'a str),
    Index(usize),
}

fn site_config_children<'a>(
    value: OrderedJsonRef<'a>,
) -> impl Iterator<Item = (SiteConfigSegment<'a>, OrderedJsonRef<'a>)> {
    let members = value
        .entries()
        .map(|(key, child)| (SiteConfigSegment::Key(key), child));
    let items = value
        .value
        .as_array()
        .into_iter()
        .flat_map(move |items| value.items(items))
        .enumerate()
        .map(|(index, child)| (SiteConfigSegment::Index(index), child));
    members.chain(items)
}

struct SiteConfigFrame<'a, Children> {
    children: Children,
    segment: Option<SiteConfigSegment<'a>>,
    location: ConfigLocation<'a>,
}

/// Checks site configuration supplied through an untrusted options transport.
pub fn validate_untrusted_site_config(value: &Value) -> Result<(), UntrustedSiteConfigError> {
    validate_untrusted_site_config_ordered(value.into())
}

/// Checks site configuration while preserving authored member order in value diagnostics.
pub fn validate_untrusted_site_config_ordered(
    value: OrderedJsonRef<'_>,
) -> Result<(), UntrustedSiteConfigError> {
    let root = value
        .value
        .as_object()
        .ok_or(UntrustedSiteConfigError::NotObject)?;
    for &(field, reason) in HOST_ONLY_SITE_FIELDS {
        if root.contains_key(field) {
            return Err(UntrustedSiteConfigError::HostOnly { field, reason });
        }
    }

    let mut stack = vec![SiteConfigFrame {
        children: site_config_children(value),
        segment: None,
        location: ConfigLocation::Root,
    }];
    while let Some(frame) = stack.last_mut() {
        let Some((segment, child)) = frame.children.next() else {
            stack.pop();
            continue;
        };
        let location = match segment {
            SiteConfigSegment::Key(key) => frame.location.member(key, true),
            SiteConfigSegment::Index(_) => frame.location.item(),
        };
        let capability = required_capability(location, segment, child.value);
        if capability.is_some() || (!child.value.is_null() && !location.admits(child.value)) {
            let mut path = String::from("site_config");
            for segment in stack
                .iter()
                .filter_map(|frame| frame.segment)
                .chain(std::iter::once(segment))
            {
                match segment {
                    SiteConfigSegment::Key(key) => {
                        path.push('.');
                        path.push_str(key);
                    }
                    SiteConfigSegment::Index(index) => {
                        let _ = write!(path, "[{index}]");
                    }
                }
            }
            return Err(match capability {
                Some(capability) => {
                    UntrustedSiteConfigError::UnsupportedCapability { capability, path }
                }
                None => UntrustedSiteConfigError::PresentationValue { path },
            });
        }
        if child.value.is_object() || child.value.is_array() {
            stack.push(SiteConfigFrame {
                children: site_config_children(child),
                segment: Some(segment),
                location,
            });
        }
    }
    Ok(())
}

fn required_capability(
    location: ConfigLocation<'_>,
    segment: SiteConfigSegment<'_>,
    value: &Value,
) -> Option<SourceCapability> {
    if value.is_null() {
        return None;
    }
    if !cfg!(feature = "css-styles")
        && (matches!(location, ConfigLocation::Css | ConfigLocation::SankeyPaint)
            && value.is_string()
            || matches!(segment, SiteConfigSegment::Key("themeCSS" | "theme_css")))
    {
        return Some(SourceCapability::CssStyles);
    }
    if !cfg!(feature = "rich-html")
        && matches!(
            segment,
            SiteConfigSegment::Key("htmlLabels" | "html_labels")
        )
        && value.as_bool() == Some(true)
    {
        return Some(SourceCapability::RichHtml);
    }
    None
}

/// Checks authored configuration before filtering can drop unsupported presentation values.
#[cfg(all(
    feature = "source-config",
    not(all(feature = "css-styles", feature = "rich-html"))
))]
pub(crate) fn validate_source_capabilities_controlled(
    value: &Value,
    control: &OperationControl,
) -> OperationControlResult<Result<(), SourceCapability>> {
    let mut stack = vec![(value, ConfigLocation::Root)];
    while let Some((value, location)) = stack.pop() {
        control.checkpoint()?;
        for (segment, child) in site_config_children(value.into()) {
            let location = match segment {
                SiteConfigSegment::Key(key) => location.member(key, false),
                SiteConfigSegment::Index(_) => location.item(),
            };
            if let Some(capability) = required_capability(location, segment, child.value) {
                return Ok(Err(capability));
            }
            if child.value.is_array() || child.value.is_object() {
                stack.push((child.value, location));
            }
        }
    }
    Ok(Ok(()))
}

pub(super) fn filter(value: &mut Value, control: &OperationControl) -> OperationControlResult<()> {
    let mut stack = vec![(value, ConfigLocation::Root)];
    while let Some((current, location)) = stack.pop() {
        control.checkpoint()?;
        match current {
            Value::Object(map) => {
                let rejected = map
                    .iter()
                    .filter(|(key, child)| location.member(key, false).rejects_source(child))
                    .map(|(key, _)| key.clone())
                    .collect::<Vec<_>>();
                for key in rejected {
                    if let Some(old) = map.remove(&key) {
                        super::drop_value_nonrecursive(old);
                    }
                }
                for (key, child) in map.iter_mut() {
                    stack.push((child, location.member(key, false)));
                }
            }
            Value::Array(items) => {
                // Keep array positions: a rejected font candidate must not authorize another
                // candidate by shifting an index in a family-specific configuration array.
                let item = location.item();
                for child in items {
                    if item.rejects_source(child) {
                        super::replace_value_nonrecursive(child, Value::Null);
                    } else {
                        stack.push((child, item));
                    }
                }
            }
            _ => {}
        }
    }
    control.checkpoint()
}

fn rejects_source_string(value: &str) -> bool {
    value.contains('<') || value.contains('>') || value.contains("url(data:")
}

pub(crate) fn is_presentation_field(key: &str) -> bool {
    key == "themeVariables"
        || [
            "fontFamily",
            "fontWeight",
            "fontSize",
            "FontFamily",
            "FontWeight",
            "FontSize",
        ]
        .iter()
        .any(|suffix| key.ends_with(suffix))
}

fn is_family_paint_field(location: ConfigLocation<'_>, key: &str) -> bool {
    match location {
        ConfigLocation::Section("radar") => matches!(key, "axisColor" | "graticuleColor"),
        ConfigLocation::Section("treemap") => matches!(
            key,
            "titleColor"
                | "labelColor"
                | "valueColor"
                | "sectionStrokeColor"
                | "sectionStrokeWidth"
                | "sectionFillColor"
                | "leafStrokeColor"
                | "leafStrokeWidth"
                | "leafFillColor"
        ),
        ConfigLocation::Section("journey") => {
            matches!(
                key,
                "titleColor" | "sectionColours" | "actorColours" | "sectionFills"
            )
        }
        ConfigLocation::Section("c4") => key.ends_with("_color"),
        _ => false,
    }
}

#[cfg(feature = "css-styles")]
fn is_css_value(value: &str) -> bool {
    if value.chars().any(|ch| {
        !is_xml_1_0_char(ch)
            || matches!(ch, '<' | '>' | '&')
            || (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    }) || merman_model::text::restore_mermaid_entity_spelling(value).as_ref() != value
    {
        return false;
    }

    // CSS tokenizers recover EOF by closing strings and functions. A real delimiter following
    // the value must remain at the top level, or the original value could consume renderer CSS.
    let terminated = format!("{value}\n;");
    let mut parser = Parser::new(&terminated);
    components(&mut parser, 0, value.len() + 1).is_ok()
}

#[cfg(not(feature = "css-styles"))]
fn is_css_value(_value: &str) -> bool {
    false
}

#[cfg(feature = "css-styles")]
fn components(
    parser: &mut Parser<'_>,
    depth: usize,
    boundary: usize,
) -> Result<(), ParseError<()>> {
    loop {
        let start = parser.position().byte_index();
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if depth > 0 && matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        match token {
            Token::Semicolon if depth == 0 && start == boundary => {
                return parser.expect_exhausted().map_err(Into::into);
            }
            Token::Ident(_)
            | Token::Hash(_)
            | Token::IDHash(_)
            | Token::QuotedString(_)
            | Token::Number { .. }
            | Token::Percentage { .. }
            | Token::Dimension { .. }
            | Token::WhiteSpace(_)
            | Token::Comma
            | Token::Delim('+' | '-' | '*' | '/') => {}
            Token::Function(name) if depth < 32 && is_value_function(&name) => {
                parser.parse_nested_block(|nested| components(nested, depth + 1, boundary))?;
            }
            Token::ParenthesisBlock if depth > 0 && depth < 32 => {
                parser.parse_nested_block(|nested| components(nested, depth + 1, boundary))?;
            }
            _ => return Err(ParseError::custom(())),
        }
    }
}

#[cfg(feature = "css-styles")]
fn is_value_function(name: &str) -> bool {
    // Resource loading and host CSS substitution are not source presentation capabilities.
    // cssparser decodes escaped names before this comparison, including escaped `url` spellings.
    [
        "rgb",
        "rgba",
        "hsl",
        "hsla",
        "hwb",
        "lab",
        "lch",
        "oklab",
        "oklch",
        "color",
        "color-mix",
        "light-dark",
        "calc",
        "min",
        "max",
        "clamp",
        "drop-shadow",
    ]
    .iter()
    .any(|allowed| name.eq_ignore_ascii_case(allowed))
}

#[cfg(all(test, feature = "css-styles"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chart_css_values_are_admitted_as_components() {
        let mut config = json!({
            "radar": {"axisColor": "red;", "graticuleColor": "rgb(1\r\n2\t3)"},
            "treemap": {"sectionStrokeWidth": "2px;", "valueColor": "#123"},
            "journey": {"sectionFills": ["red;", "#abc"], "titleColor": "bl\u{fffe}ue"},
            "c4": {"person_bg_color": "#fff;", "relationship_line_color": "#777"}
        });
        filter(&mut config, &OperationControl::new()).unwrap();
        assert_eq!(
            config,
            json!({
                "radar": {"graticuleColor": "rgb(1\r\n2\t3)"},
                "treemap": {"valueColor": "#123"},
                "journey": {"sectionFills": [null, "#abc"]},
                "c4": {"relationship_line_color": "#777"}
            })
        );
    }

    #[test]
    fn family_paint_field_names_remain_literal_in_other_config() {
        let expected = json!({
            "treeView": {"filenameIcons": {
                "palette_color": "mdi:palette",
                "axisColor": "fa:bell",
                "titleColor": "mdi:format-title"
            }},
            "treemap": {"metadata": {"labelColor": "Color: blue"}}
        });
        let mut config = expected.clone();
        filter(&mut config, &OperationControl::new()).unwrap();
        assert_eq!(config, expected);
    }

    #[test]
    fn accepts_complete_literal_presentation_values() {
        for value in [
            "#181818",
            "hsl(-120, 0%, 9.4%)",
            "rgb(1 2 3 / 50%)",
            "18px",
            "600",
            "Inter, sans-serif",
            "\"Noto Sans CJK SC\", sans-serif",
            "宋体",
            "calc(100% - (2 * 1px))",
            "drop-shadow(1px 2px 2px rgba(185,185,185,1))",
        ] {
            assert!(is_css_value(value), "{value}");
        }
    }

    #[test]
    fn rejects_css_escape_resource_and_entity_injection() {
        for value in [
            "red;stroke:blue",
            "x;a{b} :not(&){background:green !important} c{d}",
            "</style><script>alert(1)</script>",
            "url(https://example.com/x)",
            "URL('#x')",
            r"u\72l('#x')",
            "image-set('https://example.com/x' 1x)",
            "var(--host-value)",
            "attr(data-value)",
            "rgb(1,2,3",
            "calc((1px)",
            "'unterminated",
            "'escaped\\'",
            "red/*",
            "red!important",
            "red#59;stroke:blue",
            "'font#34;'",
            "'font&#34;'",
            "'fontﬂ°quot¶ß'",
            "'font¶ß'",
            "red\0",
        ] {
            assert!(!is_css_value(value), "{value}");
        }
        assert!(!is_css_value(&format!(
            "{}1px{}",
            "calc(".repeat(33),
            ")".repeat(33)
        )));
    }

    #[test]
    fn value_boundary_rejects_nested_resources_and_unclosed_or_extra_delimiters() {
        for value in [
            "rgb(1 2 3))",
            "calc(1px + url(x))",
            "rgb(1 2 3)/*",
            "red\\",
            "red]",
            "red}",
            "rgb(1 2 3)/* closed */",
        ] {
            assert!(!is_css_value(value), "{value}");
        }
        assert!(is_css_value(r#""A \"Quoted\" Font", serif"#));
        assert!(is_css_value("rgb(1\r\n2\t3)"));
    }

    #[test]
    fn source_strings_follow_mermaid_markup_filtering_without_shifting_arrays() {
        let mut config = serde_json::json!({
            "gitGraph": {"mainBranchName": "left<br>right"},
            "custom": {
                "greater": "a>b",
                "data": "url(data:image/svg+xml;base64,AAAA)",
                "caseSensitive": "URL(DATA:image/png;base64,AAAA)",
                "literal": "left\\nright",
                "array": ["<br>", "retained", {"nested": "a>b"}]
            }
        });
        filter(&mut config, &OperationControl::new()).unwrap();
        assert_eq!(config["gitGraph"], serde_json::json!({}));
        assert_eq!(
            config["custom"],
            serde_json::json!({
                "caseSensitive": "URL(DATA:image/png;base64,AAAA)",
                "literal": "left\\nright",
                "array": [null, "retained", {}]
            })
        );
    }

    #[test]
    fn nested_arrays_cannot_bypass_value_admission_or_shift_positions() {
        let mut config = serde_json::json!({
            "sequence": { "actorFontFamily": ["red;stroke:blue", "Inter"] },
            "themeVariables": { "nested": [["url(x)", "#123456"]] }
        });
        filter(&mut config, &OperationControl::new()).unwrap();
        assert_eq!(
            config["sequence"]["actorFontFamily"],
            serde_json::json!([null, "Inter"])
        );
        assert_eq!(
            config["themeVariables"]["nested"],
            serde_json::json!([[null, "#123456"]])
        );
    }

    #[test]
    fn site_presentation_checks_keep_section_and_report_array_indices() {
        let mut config = json!({
            "sankey": [[{
                "linkColor": "rgb(1 2 3 / 50%)",
                "nodeColors": {"Intake.Node": "currentColor"}
            }]],
            "treeView": [{"filenameIcons": {"WidgetFontFamily": "fa:bell"}}]
        });
        validate_untrusted_site_config(&config).unwrap();

        for (pointer, invalid, expected) in [
            (
                "/sankey/0/0/linkColor",
                json!(false),
                "site_config.sankey[0][0].linkColor",
            ),
            (
                "/sankey/0/0/linkColor",
                json!("rgb(1 2"),
                "site_config.sankey[0][0].linkColor",
            ),
            (
                "/sankey/0/0/nodeColors/Intake.Node",
                json!(["navy"]),
                "site_config.sankey[0][0].nodeColors.Intake.Node",
            ),
            (
                "/sankey/0/0/nodeColors/Intake.Node",
                json!("hsl(120"),
                "site_config.sankey[0][0].nodeColors.Intake.Node",
            ),
        ] {
            let mut invalid_config = config.clone();
            *invalid_config.pointer_mut(pointer).unwrap() = invalid;
            let error = validate_untrusted_site_config(&invalid_config).unwrap_err();
            assert!(
                matches!(error, UntrustedSiteConfigError::PresentationValue { path }
                if path == expected)
            );
        }

        config["sankey"][0][0]["nodeColors"] = json!([null, "navy"]);
        validate_untrusted_site_config(&config).unwrap();
    }
}
