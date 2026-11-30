use crate::mermaid_style::css_token_has_explicit_end;
use crate::resources::{RenderResourcePolicy, ResourceLimitId};
use crate::{Error, Result};
use cssparser::{
    AtRuleParser, BasicParseErrorKind, CowRcStr, Delimiter, ParseError, ParseErrorKind, Parser,
    ParserState, QualifiedRuleParser, StyleSheetParser, Token,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use svgtypes::{Length, LengthUnit, NumberListParser};

use super::terminal::{
    ReferenceDependencyGraph, ReferencePlanningError,
    summarize_svg_reference_dependencies_with_checkpoints,
};
use super::{SvgValidation, is_css_value_attribute, is_svg_idref_attribute};
use crate::svg_safety::{
    CssValidationError, is_safe_data_image_url, matches_active_svg_element,
    matches_external_image_function, validate_resvg_css_declaration_list_with_checkpoints,
    validate_resvg_css_stylesheet_with_checkpoints,
};
use crate::svg_scan::checkpoint_loop;
use crate::svg_xml::SVG_NAMESPACE;
use crate::svg_xml::inline_projection::InlineXml;
use std::cell::{Cell, RefCell};

const STATIC_VALIDATION_PASS: &str = "validate-static-inline-svg";
const XHTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
const CSS_NESTING_HARD_LIMIT: u8 = 64;
const FORBIDDEN_NESTED_CSS_RULE: &str =
    "rendered SVG contains a nested CSS rule in a declaration list";
const FORBIDDEN_CSS_BINDING: &str =
    "rendered SVG contains a forbidden CSS -moz-binding declaration";
const ROOT_DIMENSION_HARD_LIMIT_PX: f64 = 1_000_000.0;
const SVG_BYTES_PER_ROOT_PIXEL: usize = 16;

// Built-in raster assets allowed in browser-inline documents.
const C4_PERSON_IMG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAADAAAAAwCAIAAADYYG7QAAACD0lEQVR4Xu2YoU4EMRCGT+4j8Ai8AhaH4QHgAUjQuFMECUgMIUgwJAgMhgQsAYUiJCiQIBBY+EITsjfTdme6V24v4c8vyGbb+ZjOtN0bNcvjQXmkH83WvYBWto6PLm6v7p7uH1/w2fXD+PBycX1Pv2l3IdDm/vn7x+dXQiAubRzoURa7gRZWd0iGRIiJbOnhnfYBQZNJjNbuyY2eJG8fkDE3bbG4ep6MHUAsgYxmE3nVs6VsBWJSGccsOlFPmLIViMzLOB7pCVO2AtHJMohH7Fh6zqitQK7m0rJvAVYgGcEpe//PLdDz65sM4pF9N7ICcXDKIB5Nv6j7tD0NoSdM2QrU9Gg0ewE1LqBhHR3BBdvj2vapnidjHxD/q6vd7Pvhr31AwcY8eXMTXAKECZZJFXuEq27aLgQK5uLMohCenGGuGewOxSjBvYBqeG6B+Nqiblggdjnc+ZXDy+FNFpFzw76O3UBAROuXh6FoiAcf5g9eTvUgzy0nWg6I8cXHRUpg5bOVBCo+KDpFajOf23GgPme7RSQ+lacIENUgJ6gg1k6HjgOlqnLqip4tEuhv0hNEMXUD0clyXE3p6pZA0S2nnvTlXwLJEZWlb7cTQH1+USgTN4VhAenm/wea1OCAOmqo6fE1WCb9WSKBah+rbUWPWAmE2Rvk0ApiB45eOyNAzU8xcTvj8KvkKEoOaIYeHNA3ZuygAvFMUO0AAAAASUVORK5CYII=";
const C4_EXTERNAL_PERSON_IMG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAADAAAAAwCAIAAADYYG7QAAAB6ElEQVR4Xu2YLY+EMBCG9+dWr0aj0Wg0Go1Go0+j8Xdv2uTCvv1gpt0ebHKPuhDaeW4605Z9mJvx4AdXUyTUdd08z+u6flmWZRnHsWkafk9DptAwDPu+f0eAYtu2PEaGWuj5fCIZrBAC2eLBAnRCsEkkxmeaJp7iDJ2QMDdHsLg8SxKFEJaAo8lAXnmuOFIhTMpxxKATebo4UiFknuNo4OniSIXQyRxEA3YsnjGCVEjVXD7yLUAqxBGUyPv/Y4W2beMgGuS7kVQIBycH0fD+oi5pezQETxdHKmQKGk1eQEYldK+jw5GxPfZ9z7Mk0Qnhf1W1m3w//EUn5BDmSZsbR44QQLBEqrBHqOrmSKaQAxdnLArCrxZcM7A7ZKs4ioRq8LFC+NpC3WCBJsvpVw5edm9iEXFuyNfxXAgSwfrFQ1c0iNda8AdejvUgnktOtJQQxmcfFzGglc5WVCj7oDgFqU18boeFSs52CUh8LE8BIVQDT1ABrB0HtgSEYlX5doJnCwv9TXocKCaKbnwhdDKPq4lf3SwU3HLq4V/+WYhHVMa/3b4IlfyikAduCkcBc7mQ3/z/Qq/cTuikhkzB12Ae/mcJC9U+Vo8Ej1gWAtgbeGgFsAMHr50BIWOLCbezvhpBFUdY6EJuJ/QDW0XoMX60zZ0AAAAASUVORK5CYII=";

impl SvgValidation<'_> {
    /// Validates a finished SVG for Merman's known-host static-inline policy.
    pub fn validate_static_inline(self, svg: &str) -> Result<()> {
        self.checkpoint()?;
        self.preflight_svg_byte_count(svg.len())?;
        self.validate_xml(svg)?;
        validate(svg, ForeignObjectPolicy::Reject, CssStage::Final, self)
    }

    /// Validates SVG before Merman's browser-inline compatibility transforms.
    pub fn validate_static_inline_admission(self, svg: &str) -> Result<()> {
        self.checkpoint()?;
        self.preflight_svg_byte_count(svg.len())?;
        self.validate_xml(svg)?;
        validate(
            svg,
            ForeignObjectPolicy::AllowSafeXhtml,
            CssStage::Admission,
            self,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ForeignObjectPolicy {
    Reject,
    AllowSafeXhtml,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CssStage {
    Admission,
    Final,
}

fn validate(
    svg: &str,
    foreign_objects: ForeignObjectPolicy,
    css_stage: CssStage,
    execution: SvgValidation<'_>,
) -> Result<()> {
    let limits = execution.resource_policy();
    let mut checkpoint = || execution.checkpoint();
    checkpoint()?;
    let document = InlineXml::read(svg, true).map_err(|error| {
        static_validation_error(format!("rendered SVG is not valid XML: {error}"))
    })?;
    checkpoint()?;
    let root = document.root();
    if !root.name().eq_ignore_ascii_case("svg") {
        return Err(static_validation_error(
            "rendered document root is not <svg>",
        ));
    }
    let root_id = root.attribute(None, "id");
    let root_dimension_limit = root_dimension_limit(limits);
    let step_elements = if css_stage == CssStage::Admission && svg.contains("edge-step-") {
        crate::step_animation::validate(&document, &mut checkpoint)?
    } else {
        HashSet::new()
    };

    let mut ids = BTreeSet::new();
    let mut inside_foreign_objects = vec![false; document.len()];
    for (iteration, node) in document.elements().enumerate() {
        checkpoint_loop(iteration, &mut checkpoint)?;
        let inherited = node
            .parent()
            .is_some_and(|parent| inside_foreign_objects[parent.index()]);
        inside_foreign_objects[node.index()] = inherited
            || (node.name().eq_ignore_ascii_case("foreignObject")
                && node
                    .namespace()
                    .is_none_or(|namespace| namespace == SVG_NAMESPACE));
        if let Some(id) = node.attribute(None, "id") {
            if id.is_empty() {
                return Err(static_validation_error("rendered SVG contains an empty id"));
            }
            if !ids.insert(id.to_string()) {
                return Err(static_validation_error(format!(
                    "rendered SVG contains duplicate id {id:?}"
                )));
            }
        }
    }

    let mut attribute_iteration = 0usize;
    for (node_iteration, node) in document.elements().enumerate() {
        checkpoint_loop(node_iteration, &mut checkpoint)?;
        let element = node.name();
        let namespace = node.namespace();
        let inside_foreign_object = inside_foreign_objects[node.index()];
        let safe_xhtml = foreign_objects == ForeignObjectPolicy::AllowSafeXhtml
            && namespace == Some(XHTML_NAMESPACE)
            && inside_foreign_object;
        if !safe_xhtml
            && let Some(namespace) = namespace
            && namespace != SVG_NAMESPACE
        {
            return Err(static_validation_error(format!(
                "rendered SVG contains non-SVG element <{element}> in namespace {namespace:?}"
            )));
        }
        let allowed_foreign_object = foreign_objects == ForeignObjectPolicy::AllowSafeXhtml
            && element.eq_ignore_ascii_case("foreignObject")
            && namespace.is_none_or(|namespace| namespace == SVG_NAMESPACE);
        if element.eq_ignore_ascii_case("base")
            || (matches_active_svg_element(element)
                && !allowed_foreign_object
                && !step_elements.contains(&node.index()))
            || (inside_foreign_object && is_forbidden_xhtml_element(element))
        {
            return Err(static_validation_error(format!(
                "rendered SVG contains forbidden <{element}> content"
            )));
        }
        if safe_xhtml {
            if !is_allowed_static_xhtml_element(element) {
                return Err(static_validation_error(format!(
                    "rendered SVG contains forbidden XHTML element <{element}>"
                )));
            }
        } else if !is_allowed_static_svg_element(element) && !step_elements.contains(&node.index())
        {
            return Err(static_validation_error(format!(
                "rendered SVG contains unsupported SVG element <{element}>"
            )));
        }

        for attribute in node.attributes() {
            checkpoint_loop(attribute_iteration, &mut checkpoint)?;
            attribute_iteration = attribute_iteration.saturating_add(1);
            let name = attribute.name;
            let value = attribute.value;
            if node.index() == root.index() && attribute.namespace.is_none() {
                if matches!(name.to_ascii_lowercase().as_str(), "width" | "height") {
                    validate_root_layout_value_with_checkpoint(
                        || validate_root_dimension(name, value, root_dimension_limit),
                        &mut checkpoint,
                    )?;
                } else if name.eq_ignore_ascii_case("viewBox") {
                    validate_root_layout_value_with_checkpoint(
                        || validate_root_view_box(value, root_dimension_limit),
                        &mut checkpoint,
                    )?;
                }
            }
            if name.eq_ignore_ascii_case("base") {
                return Err(static_validation_error(format!(
                    "rendered SVG contains forbidden base attribute {name:?}"
                )));
            }
            if is_event_attribute(name) {
                return Err(static_validation_error(format!(
                    "rendered SVG contains event attribute {name:?}"
                )));
            }
            if is_forbidden_embedding_attribute(name)
                || (inside_foreign_object
                    && is_forbidden_xhtml_attribute(name)
                    && !((safe_xhtml || namespace == Some(SVG_NAMESPACE))
                        && element.eq_ignore_ascii_case("a")
                        && name.eq_ignore_ascii_case("href")))
            {
                return Err(static_validation_error(format!(
                    "rendered SVG contains forbidden embedding attribute {name:?}"
                )));
            }
            if name.eq_ignore_ascii_case("href") {
                if let Some(namespace) = attribute.namespace
                    && namespace != XLINK_NAMESPACE
                {
                    return Err(static_validation_error(format!(
                        "rendered SVG contains href in unsupported namespace {namespace:?}"
                    )));
                }
                validate_href(element, value, &ids, execution)?;
            }
            if is_svg_idref_attribute(name) {
                validate_idrefs(name, value, &ids, execution)?;
            }
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "src" | "data" | "poster"
            ) && !value.trim().is_empty()
            {
                return Err(static_validation_error(format!(
                    "rendered SVG contains external resource attribute {name:?}"
                )));
            }
            if is_css_value_attribute(name) {
                let style_attribute = name.eq_ignore_ascii_case("style");
                let kind = if style_attribute {
                    CssInputKind::Declarations
                } else {
                    CssInputKind::Value
                };
                validate_css(value, &ids, kind, execution)?;
                if node.index() == root.index() && style_attribute {
                    validate_root_layout_declaration_text(value, root_dimension_limit, execution)?;
                }
                if css_stage == CssStage::Final && style_attribute {
                    validate_resvg_css_declaration_list_with_checkpoints(value, &mut checkpoint)
                        .map_err(|error| {
                            map_controlled_css_error(error, |message| {
                                format!(
                                    "rendered SVG contains non-static CSS declarations: {message}"
                                )
                            })
                        })?;
                }
            }
        }

        if element.eq_ignore_ascii_case("style") {
            if node.child_elements().next().is_some() {
                return Err(static_validation_error(
                    "a <style> element contains nested XML elements",
                ));
            }
            let mut css = String::new();
            for (child_iteration, text) in node.style_children().enumerate() {
                checkpoint_loop(child_iteration, &mut checkpoint)?;
                if let Some(text) = text {
                    checkpoint()?;
                    css.push_str(text);
                    checkpoint()?;
                }
            }
            validate_css(&css, &ids, CssInputKind::Stylesheet, execution)?;
            let root_id = root_id.ok_or_else(|| {
                static_validation_error("rendered SVG with embedded CSS must have a root id")
            })?;
            validate_stylesheet_scope(
                &css,
                root_id,
                css_stage == CssStage::Admission,
                root_dimension_limit,
                execution,
            )?;
            if css_stage == CssStage::Final {
                validate_resvg_css_stylesheet_with_checkpoints(&css, &mut checkpoint).map_err(
                    |error| {
                        map_controlled_css_error(error, |message| {
                            format!("rendered SVG contains non-static CSS: {message}")
                        })
                    },
                )?;
            }
        }
    }
    validate_browser_reference_expansion(&document, execution)?;
    checkpoint()
}

fn validate_browser_reference_expansion(
    document: &InlineXml<'_>,
    execution: SvgValidation<'_>,
) -> Result<()> {
    let mut checkpoint = || execution.checkpoint();
    checkpoint()?;
    let mut elements = Vec::new();
    for (iteration, node) in document.elements().enumerate() {
        checkpoint_loop(iteration, &mut checkpoint)?;
        elements.push(node);
    }
    checkpoint()?;
    let mut ids = HashMap::new();
    let mut dependencies = vec![Vec::new(); elements.len()];

    for (index, node) in elements.iter().copied().enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        if let Some(id) = node.attribute(None, "id") {
            ids.insert(id, index);
        }
        if let Some(parent) = node.parent() {
            dependencies[parent.index()].push((index, 1));
        }
    }

    for (index, node) in elements.iter().copied().enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        if !node.name().eq_ignore_ascii_case("use")
            || node
                .namespace()
                .is_some_and(|namespace| namespace != SVG_NAMESPACE)
        {
            continue;
        }
        let href = node
            .attribute(None, "href")
            .or_else(|| node.attribute(Some(XLINK_NAMESPACE), "href"));
        let Some(target) = href.and_then(|value| value.trim().strip_prefix('#')) else {
            continue;
        };
        if let Some(&target_index) = ids.get(target) {
            dependencies[index].push((target_index, 1));
        }
    }

    let graph =
        ReferenceDependencyGraph::with_checkpoints(dependencies, elements.len(), &mut checkpoint)?;
    let summary =
        match summarize_svg_reference_dependencies_with_checkpoints(&graph, &mut checkpoint) {
            Ok(plan) => plan,
            Err(ReferencePlanningError::Invalid(error)) => {
                return Err(static_validation_error(error));
            }
            Err(ReferencePlanningError::Checkpoint(error)) => return Err(error),
        };
    checkpoint()?;
    execution
        .resource_policy()
        .check_svg_element_count(summary.elements)
        .map_err(|error| execution.terminate_resource_error(error))?;
    checkpoint()
}

fn is_event_attribute(name: &str) -> bool {
    name.get(..2)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("on"))
}

fn is_allowed_static_svg_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "a" | "circle"
            | "clippath"
            | "defs"
            | "desc"
            | "ellipse"
            | "feblend"
            | "fecolormatrix"
            | "fecomponenttransfer"
            | "fecomposite"
            | "feconvolvematrix"
            | "fediffuselighting"
            | "fedisplacementmap"
            | "fedistantlight"
            | "fedropshadow"
            | "feflood"
            | "fefunca"
            | "fefuncb"
            | "fefuncg"
            | "fefuncr"
            | "fegaussianblur"
            | "feimage"
            | "femerge"
            | "femergenode"
            | "femorphology"
            | "feoffset"
            | "fepointlight"
            | "fespecularlighting"
            | "fespotlight"
            | "fetile"
            | "feturbulence"
            | "filter"
            | "foreignobject"
            | "g"
            | "image"
            | "line"
            | "lineargradient"
            | "marker"
            | "mask"
            | "metadata"
            | "path"
            | "pattern"
            | "polygon"
            | "polyline"
            | "radialgradient"
            | "rect"
            | "stop"
            | "style"
            | "svg"
            | "switch"
            | "symbol"
            | "text"
            | "textpath"
            | "title"
            | "tspan"
            | "use"
            | "view"
    )
}

fn is_allowed_static_xhtml_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "a" | "abbr"
            | "b"
            | "bdi"
            | "bdo"
            | "blockquote"
            | "br"
            | "center"
            | "cite"
            | "code"
            | "dd"
            | "del"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "font"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "hr"
            | "i"
            | "ins"
            | "kbd"
            | "li"
            | "mark"
            | "menu"
            | "ol"
            | "p"
            | "pre"
            | "q"
            | "rp"
            | "rt"
            | "ruby"
            | "s"
            | "samp"
            | "small"
            | "span"
            | "strike"
            | "strong"
            | "sub"
            | "sup"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "tt"
            | "u"
            | "ul"
            | "var"
            | "wbr"
    )
}

fn is_forbidden_xhtml_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "audio"
            | "button"
            | "canvas"
            | "embed"
            | "form"
            | "iframe"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "object"
            | "picture"
            | "script"
            | "select"
            | "source"
            | "style"
            | "textarea"
            | "track"
            | "video"
    )
}

fn is_forbidden_xhtml_attribute(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "action"
            | "attributionsrc"
            | "autofocus"
            | "contenteditable"
            | "download"
            | "formaction"
            | "href"
            | "ping"
            | "poster"
            | "src"
            | "tabindex"
            | "target"
    )
}

fn is_forbidden_embedding_attribute(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "attributionsrc" | "download" | "ping"
    )
}

fn validate_href(
    element: &str,
    value: &str,
    ids: &BTreeSet<String>,
    execution: SvgValidation<'_>,
) -> Result<()> {
    let mut checkpoint = || execution.checkpoint();
    checkpoint()?;
    let value = value.trim();
    if let Some(target) = value.strip_prefix('#') {
        return require_local_target(target, ids, "href").map_err(static_validation_error);
    }

    if matches!(element.to_ascii_lowercase().as_str(), "image" | "feimage")
        && value
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        checkpoint()?;
        let result = validate_inline_raster(value).map_err(static_validation_error);
        checkpoint()?;
        return result;
    }

    if !element.eq_ignore_ascii_case("a") {
        return Err(static_validation_error(format!(
            "rendered <{element}> references a non-local resource {value:?}"
        )));
    }

    let mut compact = String::with_capacity(value.len());
    for (iteration, character) in value.chars().enumerate() {
        checkpoint_loop(iteration, &mut checkpoint)?;
        if !character.is_ascii_control() && !character.is_ascii_whitespace() {
            compact.extend(character.to_lowercase());
        }
    }
    checkpoint()?;
    if compact.starts_with("javascript:")
        || compact.starts_with("vbscript:")
        || compact.starts_with("data:")
        || compact.starts_with("file:")
        || compact.starts_with("//")
    {
        return Err(static_validation_error(format!(
            "rendered SVG contains unsafe navigation href {value:?}"
        )));
    }
    Ok(())
}

fn validate_inline_raster(value: &str) -> std::result::Result<(), String> {
    if !is_safe_data_image_url(value) {
        return Err("rendered SVG contains an invalid inline raster data URL".to_string());
    }
    if matches!(value, C4_PERSON_IMG | C4_EXTERNAL_PERSON_IMG) {
        Ok(())
    } else {
        Err("rendered SVG contains an unrecognized inline raster asset".to_string())
    }
}

fn require_local_target(
    target: &str,
    ids: &BTreeSet<String>,
    context: &str,
) -> std::result::Result<(), String> {
    if target.is_empty() || !ids.contains(target) {
        return Err(format!(
            "rendered SVG {context} references missing local id {target:?}"
        ));
    }
    Ok(())
}

fn validate_idrefs(
    attribute: &str,
    value: &str,
    ids: &BTreeSet<String>,
    execution: SvgValidation<'_>,
) -> Result<()> {
    let mut checkpoint = || execution.checkpoint();
    checkpoint()?;
    let mut references = value.split_ascii_whitespace().peekable();
    if references.peek().is_none() {
        return Err(static_validation_error(format!(
            "rendered SVG contains an empty {attribute} reference"
        )));
    }
    for (iteration, reference) in references.enumerate() {
        checkpoint_loop(iteration, &mut checkpoint)?;
        require_local_target(reference, ids, attribute).map_err(static_validation_error)?;
    }
    checkpoint()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CssInputKind {
    Stylesheet,
    StylesheetBlock,
    Declarations,
    Value,
}

fn validate_css(
    css: &str,
    ids: &BTreeSet<String>,
    kind: CssInputKind,
    execution: SvgValidation<'_>,
) -> Result<()> {
    run_css_validation(execution, |control| {
        let mut parser = Parser::new(css);
        validate_css_parser(&mut parser, css, ids, kind, 0, control)
    })
}

fn validate_stylesheet_scope(
    css: &str,
    root_id: &str,
    allow_discardable_animation: bool,
    root_dimension_limit: f64,
    execution: SvgValidation<'_>,
) -> Result<()> {
    run_css_validation(execution, |control| {
        let mut input = Parser::new(css);
        validate_scoped_rule_list(
            &mut input,
            root_id,
            0,
            allow_discardable_animation,
            root_dimension_limit,
            control,
        )
        .map_err(|error| match error.kind {
            ParseErrorKind::Custom(message) => message,
            ParseErrorKind::Basic(error) => {
                format!("rendered SVG contains invalid scoped CSS: {error}")
            }
        })
    })
}

struct StaticCssControl<'a> {
    execution: SvgValidation<'a>,
    iterations: Cell<usize>,
    error: RefCell<Option<Error>>,
}

impl<'a> StaticCssControl<'a> {
    fn new(execution: SvgValidation<'a>) -> Self {
        Self {
            execution,
            iterations: Cell::new(0),
            error: RefCell::new(None),
        }
    }

    fn observe(&self) -> bool {
        if self.error.borrow().is_some() {
            return false;
        }
        let iteration = self.iterations.get();
        self.iterations.set(iteration.saturating_add(1));
        if iteration & 63 != 0 {
            return true;
        }
        match self.execution.checkpoint() {
            Ok(()) => true,
            Err(error) => {
                self.error.replace(Some(error));
                false
            }
        }
    }

    fn take_error(&self) -> Option<Error> {
        self.error.borrow_mut().take()
    }
}

fn run_css_validation<T>(
    execution: SvgValidation<'_>,
    validate: impl FnOnce(&StaticCssControl<'_>) -> std::result::Result<T, String>,
) -> Result<T> {
    execution.checkpoint()?;
    let control = StaticCssControl::new(execution);
    let result = validate(&control);
    if let Some(error) = control.take_error() {
        return Err(error);
    }
    execution.checkpoint()?;
    result.map_err(static_validation_error)
}

fn css_checkpoint(control: &StaticCssControl<'_>) -> std::result::Result<(), String> {
    control
        .observe()
        .then_some(())
        .ok_or_else(|| "static SVG CSS validation was interrupted".to_string())
}

fn css_parse_checkpoint(
    control: &StaticCssControl<'_>,
) -> std::result::Result<(), ParseError<String>> {
    css_checkpoint(control).map_err(ParseError::custom)
}

#[derive(Clone, Copy)]
enum ScopedAtRule {
    Group,
    DiscardableAnimation,
}

struct ScopedRuleParser<'root, 'control, 'execution> {
    root_id: &'root str,
    nesting: u8,
    allow_discardable_animation: bool,
    root_dimension_limit: f64,
    control: &'control StaticCssControl<'execution>,
}

impl<'i> AtRuleParser<'i> for ScopedRuleParser<'_, '_, '_> {
    type Prelude = ScopedAtRule;
    type AtRule = ();
    type Error = String;

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        consume_scoped_css_tokens::<false>(input, self.nesting, self.control)?;
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "container" | "document" | "layer" | "media" | "supports"
        ) {
            Ok(ScopedAtRule::Group)
        } else if self.allow_discardable_animation
            && matches!(
                name.to_ascii_lowercase().as_str(),
                "keyframes" | "-webkit-keyframes"
            )
        {
            Ok(ScopedAtRule::DiscardableAnimation)
        } else {
            Err(ParseError::custom(format!(
                "rendered SVG contains forbidden CSS @{name} rule"
            )))
        }
    }

    fn rule_without_block(
        &mut self,
        _prelude: Self::Prelude,
        _start: &ParserState,
    ) -> std::result::Result<Self::AtRule, ()> {
        Err(())
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::AtRule, ParseError<Self::Error>> {
        match prelude {
            ScopedAtRule::Group => validate_scoped_rule_list(
                input,
                self.root_id,
                self.nesting + 1,
                self.allow_discardable_animation,
                self.root_dimension_limit,
                self.control,
            ),
            ScopedAtRule::DiscardableAnimation => {
                consume_scoped_css_tokens::<false>(input, self.nesting + 1, self.control)
            }
        }
    }
}

impl<'i> QualifiedRuleParser<'i> for ScopedRuleParser<'_, '_, '_> {
    type Prelude = SelectorScope;
    type QualifiedRule = ();
    type Error = String;

    fn parse_prelude(
        &mut self,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        validate_selector_list_scope(input, self.root_id, self.nesting, self.control)
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::QualifiedRule, ParseError<Self::Error>> {
        input.parse_until_before(Delimiter::CurlyBracketBlock, |declarations| {
            if prelude.targets_root {
                validate_root_layout_declarations(
                    declarations,
                    self.nesting,
                    self.root_dimension_limit,
                    self.control,
                )
            } else {
                consume_scoped_css_tokens::<true>(declarations, self.nesting, self.control)
            }
        })?;
        if !input.is_exhausted() {
            return Err(ParseError::custom(FORBIDDEN_NESTED_CSS_RULE.to_string()));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct SelectorScope {
    targets_root: bool,
}

fn validate_scoped_rule_list(
    input: &mut Parser<'_>,
    root_id: &str,
    nesting: u8,
    allow_discardable_animation: bool,
    root_dimension_limit: f64,
    control: &StaticCssControl<'_>,
) -> std::result::Result<(), ParseError<String>> {
    css_parse_checkpoint(control)?;
    if nesting >= CSS_NESTING_HARD_LIMIT {
        return Err(ParseError::custom(
            "rendered SVG CSS exceeds the nesting limit".to_string(),
        ));
    }
    let mut parser = ScopedRuleParser {
        root_id,
        nesting,
        allow_discardable_animation,
        root_dimension_limit,
        control,
    };
    for rule in StyleSheetParser::new(input, &mut parser) {
        rule.map_err(|(error, _, _)| error)?;
    }
    Ok(())
}

fn validate_selector_list_scope(
    input: &mut Parser<'_>,
    root_id: &str,
    nesting: u8,
    control: &StaticCssControl<'_>,
) -> std::result::Result<SelectorScope, ParseError<String>> {
    let mut expects_root = true;
    let mut current_targets_root = false;
    let mut any_targets_root = false;
    let mut pending_descendant = false;
    let mut follows_combinator = false;
    loop {
        css_parse_checkpoint(control)?;
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                if !expects_root && !follows_combinator {
                    return Ok(SelectorScope {
                        targets_root: any_targets_root || current_targets_root,
                    });
                }
                return Err(ParseError::custom(
                    "rendered SVG CSS selector is empty or ends with a combinator".to_string(),
                ));
            }
            Err(error) => return Err(error.into()),
        };
        match token {
            Token::WhiteSpace(_) if !expects_root => pending_descendant = true,
            Token::WhiteSpace(_) | Token::Comment(_) => {}
            Token::Comma if !expects_root && !follows_combinator => {
                any_targets_root |= current_targets_root;
                expects_root = true;
                current_targets_root = false;
                pending_descendant = false;
            }
            Token::IDHash(id) if expects_root && id.as_ref() == root_id => {
                expects_root = false;
                current_targets_root = true;
                pending_descendant = false;
            }
            Token::Delim('|') => {
                return Err(ParseError::custom(
                    "rendered SVG CSS selector can escape the SVG root".to_string(),
                ));
            }
            Token::Delim(combinator @ ('+' | '~' | '>')) if !expects_root => {
                if follows_combinator {
                    return Err(ParseError::custom(
                        "rendered SVG CSS selector has consecutive combinators".to_string(),
                    ));
                }
                // Whitespace before an explicit combinator does not move its left operand.
                // Siblings of an established descendant share a parent inside the root.
                if current_targets_root && combinator != '>' {
                    return Err(ParseError::custom(
                        "rendered SVG CSS selector can escape the SVG root".to_string(),
                    ));
                }
                current_targets_root = false;
                pending_descendant = false;
                follows_combinator = true;
            }
            _ if expects_root => {
                return Err(ParseError::custom(format!(
                    "rendered SVG CSS selector must start with #{root_id}"
                )));
            }
            Token::Comma
            | Token::Semicolon
            | Token::AtKeyword(_)
            | Token::ParenthesisBlock
            | Token::CurlyBracketBlock
            | Token::CDO
            | Token::CDC => {
                return Err(ParseError::custom(
                    "rendered SVG contains an invalid CSS selector delimiter".to_string(),
                ));
            }
            _ => {
                if matches!(token, Token::Function(_) | Token::SquareBracketBlock) {
                    input.parse_nested_block(|nested| {
                        consume_scoped_css_tokens::<false>(nested, nesting + 1, control)
                    })?;
                }
                if pending_descendant {
                    current_targets_root = false;
                    pending_descendant = false;
                }
                follows_combinator = false;
            }
        }
    }
}

fn validate_root_layout_declaration_text(
    css: &str,
    root_dimension_limit: f64,
    execution: SvgValidation<'_>,
) -> Result<()> {
    run_css_validation(execution, |control| {
        let mut input = Parser::new(css);
        validate_root_layout_declarations(&mut input, 0, root_dimension_limit, control).map_err(
            |error| match error.kind {
                ParseErrorKind::Custom(message) => message,
                ParseErrorKind::Basic(error) => {
                    format!("rendered SVG contains invalid root CSS: {error}")
                }
            },
        )
    })
}

fn map_controlled_css_error(
    error: CssValidationError<Error>,
    describe: impl FnOnce(String) -> String,
) -> Error {
    match error {
        CssValidationError::Invalid(message) => static_validation_error(describe(message)),
        CssValidationError::Checkpoint(error) => error,
    }
}

fn validate_root_layout_declarations(
    input: &mut Parser<'_>,
    nesting: u8,
    root_dimension_limit: f64,
    control: &StaticCssControl<'_>,
) -> std::result::Result<(), ParseError<String>> {
    css_parse_checkpoint(control)?;
    if nesting >= CSS_NESTING_HARD_LIMIT {
        return Err(ParseError::custom(
            "rendered SVG CSS exceeds the nesting limit".to_string(),
        ));
    }
    while !input.is_exhausted() {
        css_parse_checkpoint(control)?;
        input.parse_until_after(cssparser::Delimiter::Semicolon, |declaration| {
            css_parse_checkpoint(control)?;
            let property = declaration.expect_ident_cloned()?;
            declaration.expect_colon()?;
            let normalized = property.to_ascii_lowercase();
            if is_root_size_property(&normalized) {
                let value_start = declaration.position();
                consume_scoped_css_tokens::<false>(declaration, nesting + 1, control)?;
                css_parse_checkpoint(control)?;
                let value = declaration.slice_from(value_start).trim().to_string();
                css_parse_checkpoint(control)?;
                validate_root_dimension(&property, &value, root_dimension_limit)
                    .map_err(ParseError::custom)?;
            } else if let Some(font_property) = usecase_root_font_property(&property) {
                validate_usecase_root_font_value(
                    declaration,
                    font_property,
                    root_dimension_limit,
                    control,
                )?;
            } else if is_allowed_root_presentation_property(&normalized) {
                consume_scoped_css_tokens::<false>(declaration, nesting + 1, control)?;
            } else {
                return Err(ParseError::custom(format!(
                    "rendered SVG root layout cannot set {property}"
                )));
            }
            Ok(())
        })?;
    }
    Ok(())
}

// The Usecase renderer emits only these six literal font variables on the root.
// Do not admit arbitrary custom properties or deferred values such as var()/url().
fn usecase_root_font_property(property: &str) -> Option<&'static str> {
    match property {
        "--mermaid-usecase-actor-font-size" | "--mermaid-usecase-font-size" => Some("font-size"),
        "--mermaid-usecase-actor-font-family" | "--mermaid-usecase-font-family" => {
            Some("font-family")
        }
        "--mermaid-usecase-actor-font-weight" | "--mermaid-usecase-font-weight" => {
            Some("font-weight")
        }
        _ => None,
    }
}

fn validate_usecase_root_font_value(
    input: &mut Parser<'_>,
    property: &str,
    size_limit: f64,
    control: &StaticCssControl<'_>,
) -> std::result::Result<(), ParseError<String>> {
    let invalid = || format!("rendered SVG root layout has invalid Usecase {property}");
    if property == "font-family" {
        let mut has_family = false;
        let mut quoted_family = false;
        while !input.is_exhausted() {
            css_parse_checkpoint(control)?;
            match input.next()? {
                Token::Ident(name)
                    if !quoted_family
                        && !["inherit", "initial", "unset", "revert", "revert-layer"]
                            .iter()
                            .any(|keyword| name.eq_ignore_ascii_case(keyword)) =>
                {
                    has_family = true;
                }
                Token::QuotedString(name) if !has_family && !name.is_empty() => {
                    has_family = true;
                    quoted_family = true;
                }
                Token::Comma if has_family => {
                    has_family = false;
                    quoted_family = false;
                }
                _ => return Err(ParseError::custom(invalid())),
            }
        }
        if !has_family {
            return Err(ParseError::custom(invalid()));
        }
    } else {
        css_parse_checkpoint(control)?;
        let valid = match (property, input.next()?) {
            ("font-size", Token::Dimension { value, unit, .. }) => {
                value.is_finite()
                    && *value >= 0.0
                    && f64::from(*value) <= size_limit
                    && unit.eq_ignore_ascii_case("px")
            }
            ("font-weight", Token::Number { value, .. }) => {
                value.is_finite() && (1.0..=1000.0).contains(value)
            }
            ("font-weight", Token::Ident(value)) => ["normal", "bold", "bolder", "lighter"]
                .iter()
                .any(|allowed| value.eq_ignore_ascii_case(allowed)),
            _ => false,
        };
        if !valid {
            return Err(ParseError::custom(invalid()));
        }
        input.expect_exhausted()?;
    }
    Ok(())
}

fn is_allowed_root_presentation_property(property: &str) -> bool {
    matches!(
        property,
        "background-color"
            | "color"
            | "cursor"
            | "direction"
            | "fill"
            | "fill-opacity"
            | "fill-rule"
            | "font"
            | "font-family"
            | "font-size"
            | "font-stretch"
            | "font-style"
            | "font-variant"
            | "font-weight"
            | "letter-spacing"
            | "opacity"
            | "paint-order"
            | "pointer-events"
            | "shape-rendering"
            | "stroke"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stroke-miterlimit"
            | "stroke-opacity"
            | "stroke-width"
            | "text-anchor"
            | "text-decoration"
            | "text-rendering"
            | "text-transform"
            | "unicode-bidi"
            | "visibility"
            | "white-space"
            | "word-spacing"
    )
}

fn is_root_size_property(property: &str) -> bool {
    matches!(
        property,
        "width"
            | "height"
            | "min-width"
            | "min-height"
            | "max-width"
            | "max-height"
            | "inline-size"
            | "block-size"
            | "min-inline-size"
            | "min-block-size"
            | "max-inline-size"
            | "max-block-size"
    )
}

fn root_dimension_limit(limits: &RenderResourcePolicy) -> f64 {
    limits
        .value(ResourceLimitId::MaxSvgBytes)
        .map(|bytes| bytes / SVG_BYTES_PER_ROOT_PIXEL)
        .unwrap_or(ROOT_DIMENSION_HARD_LIMIT_PX as usize)
        .clamp(1, ROOT_DIMENSION_HARD_LIMIT_PX as usize) as f64
}

fn validate_root_layout_value_with_checkpoint(
    validate: impl FnOnce() -> std::result::Result<(), String>,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    checkpoint()?;
    let result = validate();
    checkpoint()?;
    result.map_err(static_validation_error)
}

fn validate_root_dimension(
    property: &str,
    value: &str,
    limit: f64,
) -> std::result::Result<(), String> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("auto") {
        return Ok(());
    }
    let length = value
        .parse::<Length>()
        .map_err(|_| format!("rendered SVG root layout has invalid {property} value {value:?}"))?;
    if !length.number.is_finite() || length.number <= 0.0 {
        return Err(format!(
            "rendered SVG root layout requires positive finite {property}"
        ));
    }
    match length.unit {
        LengthUnit::None | LengthUnit::Px if length.number <= limit => Ok(()),
        LengthUnit::Percent if length.number <= 100.0 => Ok(()),
        LengthUnit::None | LengthUnit::Px | LengthUnit::Percent => Err(format!(
            "rendered SVG root layout {property} exceeds its bounded size"
        )),
        _ => Err(format!(
            "rendered SVG root layout has unsupported {property} unit"
        )),
    }
}

fn validate_root_view_box(value: &str, limit: f64) -> std::result::Result<(), String> {
    let mut values = NumberListParser::from(value);
    let mut parsed = [0.0; 4];
    for slot in &mut parsed {
        *slot = values
            .next()
            .ok_or_else(|| "rendered SVG root layout has an invalid viewBox".to_string())?
            .map_err(|_| "rendered SVG root layout has an invalid viewBox".to_string())?;
    }
    if values.next().is_some()
        || parsed.iter().any(|value| !value.is_finite())
        || parsed[2] <= 0.0
        || parsed[3] <= 0.0
        || parsed[0].abs() > limit
        || parsed[1].abs() > limit
        || parsed[2] > limit
        || parsed[3] > limit
    {
        return Err("rendered SVG root layout has an unbounded viewBox".to_string());
    }
    Ok(())
}

fn consume_scoped_css_tokens<const QUALIFIED_RULE: bool>(
    input: &mut Parser<'_>,
    nesting: u8,
    control: &StaticCssControl<'_>,
) -> std::result::Result<(), ParseError<String>> {
    css_parse_checkpoint(control)?;
    if nesting >= CSS_NESTING_HARD_LIMIT {
        return Err(ParseError::custom(
            "rendered SVG CSS exceeds the nesting limit".to_string(),
        ));
    }
    let mut declaration_start = true;
    loop {
        css_parse_checkpoint(control)?;
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) => continue,
            Token::Semicolon if QUALIFIED_RULE => {
                declaration_start = true;
                continue;
            }
            Token::AtKeyword(_) if QUALIFIED_RULE && declaration_start => {
                return Err(ParseError::custom(FORBIDDEN_NESTED_CSS_RULE.to_string()));
            }
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock => {
                input.parse_nested_block(|nested| {
                    consume_scoped_css_tokens::<false>(nested, nesting + 1, control)
                })?;
            }
            _ => {}
        }
        declaration_start = false;
    }
}

fn is_css_binding_declaration(name: &str, input: &mut Parser<'_>) -> bool {
    name.eq_ignore_ascii_case("-moz-binding") && input.try_parse(Parser::expect_colon).is_ok()
}

fn validate_css_parser(
    input: &mut Parser<'_>,
    source: &str,
    ids: &BTreeSet<String>,
    kind: CssInputKind,
    nesting: u8,
    control: &StaticCssControl<'_>,
) -> std::result::Result<(), String> {
    css_checkpoint(control)?;
    if nesting >= CSS_NESTING_HARD_LIMIT {
        return Err("rendered SVG CSS exceeds the nesting limit".to_string());
    }
    let stylesheet = matches!(
        kind,
        CssInputKind::Stylesheet | CssInputKind::StylesheetBlock
    );
    let checks_declarations = matches!(
        kind,
        CssInputKind::Declarations | CssInputKind::StylesheetBlock
    );
    let nested_kind = if stylesheet {
        CssInputKind::Stylesheet
    } else {
        CssInputKind::Value
    };
    let mut declaration_start = checks_declarations;
    loop {
        css_checkpoint(control)?;
        let token_start = input.position();
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(format!("rendered SVG contains invalid CSS: {error:?}")),
        };
        if !css_token_has_explicit_end(&token, input.slice_from(token_start)) {
            return Err("rendered SVG contains an unclosed CSS token".to_string());
        }
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) => continue,
            Token::Semicolon => {
                declaration_start = checks_declarations;
                continue;
            }
            Token::Ident(name) if declaration_start && is_css_binding_declaration(&name, input) => {
                return Err(FORBIDDEN_CSS_BINDING.to_string());
            }
            Token::AtKeyword(name)
                if stylesheet
                    && (name.eq_ignore_ascii_case("import")
                        || name.eq_ignore_ascii_case("charset")) =>
            {
                return Err(format!("rendered SVG contains a forbidden CSS @{name}"));
            }
            Token::UnquotedUrl(value) => validate_css_url(&value, ids, !stylesheet)?,
            Token::Function(name) => {
                if matches_external_image_function(&name) {
                    return Err(format!(
                        "rendered SVG contains a forbidden CSS {name} function"
                    ));
                }
                let is_url = name.eq_ignore_ascii_case("url");
                input
                    .parse_nested_block(|nested| {
                        if is_url {
                            validate_quoted_css_url(nested, ids, !stylesheet, control)
                        } else {
                            validate_css_parser(
                                nested,
                                source,
                                ids,
                                nested_kind,
                                nesting + 1,
                                control,
                            )
                        }
                        .map_err(ParseError::<String>::custom)?;
                        validate_css_block_end(nested, source, b')')
                    })
                    .map_err(|error| nested_css_error(error, "function"))?;
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                let block_kind = if stylesheet && matches!(token, Token::CurlyBracketBlock) {
                    CssInputKind::StylesheetBlock
                } else {
                    nested_kind
                };
                let close = match token {
                    Token::ParenthesisBlock => b')',
                    Token::SquareBracketBlock => b']',
                    _ => b'}',
                };
                input
                    .parse_nested_block(|nested| {
                        validate_css_parser(nested, source, ids, block_kind, nesting + 1, control)
                            .map_err(ParseError::<String>::custom)?;
                        validate_css_block_end(nested, source, close)
                    })
                    .map_err(|error| nested_css_error(error, "block"))?;
            }
            token if token.is_parse_error() => {
                return Err("rendered SVG contains an invalid CSS token".to_string());
            }
            _ => {}
        }
        declaration_start = false;
    }
}

fn validate_css_block_end(
    input: &Parser<'_>,
    source: &str,
    close: u8,
) -> std::result::Result<(), ParseError<String>> {
    if source.as_bytes().get(input.position().byte_index()) == Some(&close) {
        return Ok(());
    }
    Err(ParseError::custom(
        "rendered SVG contains an unclosed CSS block or function".to_string(),
    ))
}

fn nested_css_error(error: ParseError<String>, context: &str) -> String {
    match error.kind {
        ParseErrorKind::Custom(message) => message,
        ParseErrorKind::Basic(error) => {
            format!("rendered SVG contains an invalid CSS {context}: {error}")
        }
    }
}

fn validate_quoted_css_url(
    input: &mut Parser<'_>,
    ids: &BTreeSet<String>,
    require_target: bool,
    control: &StaticCssControl<'_>,
) -> std::result::Result<(), String> {
    let mut payload = None::<Token<'_>>;
    loop {
        css_checkpoint(control)?;
        let token_start = input.position();
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => break,
            Err(error) => {
                return Err(format!(
                    "rendered SVG contains an invalid CSS URL: {error:?}"
                ));
            }
        };
        if !css_token_has_explicit_end(&token, input.slice_from(token_start)) {
            return Err("rendered SVG contains an unclosed CSS URL token".to_string());
        }
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) => {}
            Token::BadUrl(_) | Token::BadString(_) => {
                return Err("rendered SVG contains an invalid CSS URL token".to_string());
            }
            token if payload.is_none() => payload = Some(token),
            _ => return Err("rendered SVG contains a malformed CSS URL".to_string()),
        }
    }

    match payload {
        Some(Token::QuotedString(value)) => validate_css_url(&value, ids, require_target),
        Some(Token::IDHash(value)) => validate_local_css_target(&value, ids, require_target),
        Some(_) => Err("rendered SVG contains a malformed CSS URL".to_string()),
        None => Err("rendered SVG contains an empty CSS URL".to_string()),
    }
}

fn validate_css_url(
    value: &str,
    ids: &BTreeSet<String>,
    require_target: bool,
) -> std::result::Result<(), String> {
    let Some(target) = value.trim().strip_prefix('#') else {
        return Err(format!(
            "rendered SVG contains a non-local CSS URL {value:?}"
        ));
    };
    validate_local_css_target(target, ids, require_target)
}

fn validate_local_css_target(
    target: &str,
    ids: &BTreeSet<String>,
    require_target: bool,
) -> std::result::Result<(), String> {
    if target.is_empty() {
        return Err("rendered SVG contains an empty local CSS URL".to_string());
    }
    if require_target {
        require_local_target(target, ids, "CSS URL")
    } else {
        Ok(())
    }
}

fn static_validation_error(message: impl Into<String>) -> Error {
    Error::SvgPostprocess {
        pass: STATIC_VALIDATION_PASS.to_string(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::{CancelReason, OperationControl, OperationPhase};

    fn validate_static_with_limits(svg: &str, limits: RenderResourcePolicy) -> Result<()> {
        let meter = crate::resources::OperationWorkMeter::new(limits);
        SvgValidation::new(&meter).validate_static_inline(svg)
    }

    fn validate_admission_with_limits(svg: &str, limits: RenderResourcePolicy) -> Result<()> {
        let meter = crate::resources::OperationWorkMeter::new(limits);
        SvgValidation::new(&meter).validate_static_inline_admission(svg)
    }

    fn validate(svg: &str) -> Result<()> {
        validate_static_with_limits(svg, RenderResourcePolicy::trusted_native())
    }

    #[test]
    fn static_stylesheets_reject_element_children() {
        let svg = "<svg id='root'><style>#root{color:red}<g/></style></svg>";
        let policy = RenderResourcePolicy::trusted_native();
        for result in [
            validate_static_with_limits(svg, policy),
            validate_admission_with_limits(svg, policy),
        ] {
            assert!(matches!(
                result,
                Err(Error::SvgPostprocess { pass, message })
                    if pass == STATIC_VALIDATION_PASS && message.contains("nested XML elements")
            ));
        }
    }

    #[test]
    fn static_css_control_preserves_cancellation_at_token_cadence() {
        let control = OperationControl::new();
        let meter = crate::resources::OperationWorkMeter::new_with_control(
            RenderResourcePolicy::trusted_native(),
            control.clone(),
        );
        let css_control = StaticCssControl::new(SvgValidation::new(&meter));

        assert!(css_control.observe());
        control.cancel();
        for _ in 1..64 {
            assert!(css_control.observe());
        }
        assert!(!css_control.observe());

        let Some(Error::Cancelled(cancelled)) = css_control.take_error() else {
            panic!("expected structured cancellation");
        };
        assert_eq!(cancelled.phase, OperationPhase::Postprocess);
        assert_eq!(cancelled.reason, CancelReason::Requested);
    }

    #[test]
    fn static_validation_admits_svg_bytes_before_parsing_xml() {
        let limits = RenderResourcePolicy::trusted_native()
            .with_limit(ResourceLimitId::MaxSvgBytes, 1)
            .unwrap();

        let error = validate_static_with_limits("<svg>", limits)
            .expect_err("the byte limit must reject before XML parsing");

        assert!(matches!(error, Error::ResourceLimitExceeded(_)));
    }

    #[test]
    fn raw_xml_and_element_limits_win_before_normalized_attribute_collisions() {
        let source = concat!(
            "<svg xmlns:p='urn:a' xmlns:q='urn:&#97;' p:id='first' q:id='second'>",
            "<missing:g/></svg>",
        );
        let policy = RenderResourcePolicy::trusted_native();
        let error = validate_admission_with_limits(source, policy).unwrap_err();
        assert!(matches!(
            error,
            Error::SvgPostprocess { pass, .. } if pass == crate::svg_xml::XML_VALIDATION_PASS
        ));

        let source = source.replace("<missing:g/>", "<g/>");
        let limits = policy
            .with_limit(ResourceLimitId::MaxSvgElements, 1)
            .unwrap();
        assert!(matches!(
            validate_admission_with_limits(&source, limits),
            Err(Error::ResourceLimitExceeded(_))
        ));
        assert!(matches!(
            validate_admission_with_limits(&source, policy),
            Err(Error::SvgPostprocess { pass, message })
                if pass == STATIC_VALIDATION_PASS && message.starts_with("rendered SVG is not valid XML:")
        ));
    }

    #[test]
    fn root_layout_parse_error_yields_to_sticky_cancellation() {
        let mut checkpoints = 0usize;
        let error = validate_root_layout_value_with_checkpoint(
            || validate_root_dimension("width", "not-a-length", 100.0),
            &mut || {
                checkpoints = checkpoints.saturating_add(1);
                if checkpoints == 2 {
                    Err(Error::Cancelled(merman_model::OperationCancelled {
                        phase: OperationPhase::Postprocess,
                        reason: CancelReason::Requested,
                    }))
                } else {
                    Ok(())
                }
            },
        )
        .expect_err("cancellation after parsing must win over the parse error");

        let Error::Cancelled(cancelled) = error else {
            panic!("expected structured cancellation");
        };
        assert_eq!(cancelled.phase, OperationPhase::Postprocess);
        assert_eq!(cancelled.reason, CancelReason::Requested);
    }

    #[test]
    fn accepts_rebased_static_svg_and_safe_navigation() {
        validate(
            r##"<svg id="root" aria-label="prose url(https://example.test/not-a-resource)"><defs><path id="shape"/><linearGradient id="paint"/></defs><style>#root #shape{fill:url(#paint)}#root .optional{fill:url(#unused-theme-paint)}</style><use href="#shape"/><a href="https://example.test/docs"><text>Docs</text></a></svg>"##,
        )
        .unwrap();
    }

    #[test]
    fn accepts_quoted_local_css_urls_with_whitespace_and_comments() {
        validate(
            r##"<svg><defs><linearGradient id="paint"/></defs><path style='fill:url( "#paint" /* trailing */ )'/></svg>"##,
        )
        .unwrap();
    }

    #[test]
    fn rejects_quoted_css_urls_with_multiple_payload_tokens() {
        let error = validate(
            r##"<svg><defs><linearGradient id="paint"/></defs><path style='fill:url("#paint" fallback)'/></svg>"##,
        )
        .expect_err("a CSS URL must contain exactly one payload token");

        assert!(error.to_string().contains("malformed CSS URL"), "{error}");
    }

    #[test]
    fn rejects_active_and_external_svg_content() {
        for (svg, expected) in [
            (r#"<svg><script/></svg>"#, "forbidden <script>"),
            (r#"<svg><g onclick="x"/></svg>"#, "event attribute"),
            (
                r#"<svg><image href="https://example.test/a.png"/></svg>"#,
                "non-local resource",
            ),
            (
                r#"<svg><linearGradient href="https://example.test/p.svg#g"/></svg>"#,
                "non-local resource",
            ),
            (
                r#"<svg xml:base="https://example.test/"><path/></svg>"#,
                "base attribute",
            ),
            (
                r#"<svg><style>@import url(https://example.test/a.css)</style></svg>"#,
                "@import",
            ),
            (
                r#"<svg><path style="fill:url(#missing)"/></svg>"#,
                "missing local id",
            ),
            (
                r#"<svg id="root" aria-controls="missing"><path/></svg>"#,
                "missing local id",
            ),
            (
                r#"<svg><style>.x{fill:u\72l(https://example.test/a.svg)}</style></svg>"#,
                "non-local CSS URL",
            ),
            (
                r#"<svg><path background="url(https://tracker.test/a.png)"/></svg>"#,
                "non-local CSS URL",
            ),
            (
                r#"<svg><path background-image="url(https://tracker.test/a.png)"/></svg>"#,
                "non-local CSS URL",
            ),
            (
                r#"<svg><style>@\69mport 'https://example.test/a.css';</style></svg>"#,
                "@import",
            ),
            (
                r#"<svg><foreignObject><div xmlns="http://www.w3.org/1999/xhtml">label</div></foreignObject></svg>"#,
                "forbidden <foreignObject>",
            ),
            (
                r#"<svg><animate attributeName="x"/></svg>"#,
                "forbidden <animate>",
            ),
            (
                r#"<svg><style>.x{background-image:im\61ge-set(\"https://example.test/x.png\" 1x)}</style></svg>"#,
                "image-set",
            ),
            (
                r#"<svg><image href="data:image/svg+xml;base64,PHN2Zy8+"/></svg>"#,
                "invalid inline raster",
            ),
            (
                r#"<svg><image href="data:image/jpeg;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB"/></svg>"#,
                "unrecognized inline raster",
            ),
            (
                r#"<svg><a href="https://example.test" ping="https://tracker.test"/></svg>"#,
                "embedding attribute",
            ),
            (
                r#"<svg><foreignObject><input xmlns="http://www.w3.org/1999/xhtml" autofocus="autofocus"/></foreignObject></svg>"#,
                "forbidden <foreignObject>",
            ),
        ] {
            let error = validate(svg).expect_err("unsafe SVG");
            assert!(error.to_string().contains(expected), "{expected}: {error}");
        }
    }

    #[test]
    fn admission_allows_safe_xhtml_and_svg_navigation_but_not_active_links() {
        for namespace in [XHTML_NAMESPACE, SVG_NAMESPACE] {
            for href in [
                "https://example.test/docs",
                "/docs",
                "mailto:docs@example.test",
            ] {
                let svg = format!(
                    r#"<svg><foreignObject><a xmlns="{namespace}" href="{href}">Docs</a></foreignObject></svg>"#
                );
                validate_admission_with_limits(&svg, RenderResourcePolicy::trusted_native())
                    .unwrap();
            }
            for attributes in [
                r#"href="javascript:alert(1)""#,
                r#"href="data:text/html,hello""#,
                r#"href="https://example.test" ping="https://tracker.test""#,
                r#"href="https://example.test" onclick="run()""#,
            ] {
                let svg = format!(
                    r#"<svg><foreignObject><a xmlns="{namespace}" {attributes}>Docs</a></foreignObject></svg>"#
                );
                assert!(
                    validate_admission_with_limits(&svg, RenderResourcePolicy::trusted_native())
                        .is_err(),
                    "{svg}"
                );
            }
        }
        for element in ["image", "use"] {
            let svg = format!(
                r#"<svg><foreignObject><{element} xmlns="{SVG_NAMESPACE}" href="https://tracker.test/asset" /></foreignObject></svg>"#
            );
            assert!(
                validate_admission_with_limits(&svg, RenderResourcePolicy::trusted_native())
                    .is_err(),
                "{svg}"
            );
        }
    }

    #[test]
    fn admission_rejects_interactive_foreign_object_content() {
        let error = validate_admission_with_limits(
            r#"<svg><foreignObject><input xmlns="http://www.w3.org/1999/xhtml" autofocus="autofocus"/></foreignObject></svg>"#,
            RenderResourcePolicy::trusted_native(),
        )
        .expect_err("interactive foreignObject content");

        assert!(error.to_string().contains("forbidden <input>"), "{error}");
    }

    #[test]
    fn rejects_html_foreign_content_breakout_elements_in_svg_namespace() {
        let validators: [fn(&str, RenderResourcePolicy) -> Result<()>; 2] =
            [validate_admission_with_limits, validate_static_with_limits];
        for element in ["meta", "div", "img", "input", "button", "p", "span"] {
            let svg = format!(r#"<svg xmlns="{SVG_NAMESPACE}"><{element}/></svg>"#);
            for validator in validators {
                let error = validator(&svg, RenderResourcePolicy::trusted_native())
                    .expect_err("HTML parser breakout element");
                assert!(
                    error
                        .to_string()
                        .contains(&format!("unsupported SVG element <{element}>")),
                    "{svg}: {error}"
                );
            }
        }
    }

    #[test]
    fn admission_allows_only_pinned_xhtml_below_foreign_object() {
        validate_admission_with_limits(
            r#"<svg><foreignObject><div xmlns="http://www.w3.org/1999/xhtml"><span>label</span></div></foreignObject></svg>"#,
            RenderResourcePolicy::trusted_native(),
        )
        .unwrap();

        let error = validate_admission_with_limits(
            r#"<svg><foreignObject><marquee xmlns="http://www.w3.org/1999/xhtml">label</marquee></foreignObject></svg>"#,
            RenderResourcePolicy::trusted_native(),
        )
        .expect_err("unapproved XHTML element");
        assert!(
            error
                .to_string()
                .contains("forbidden XHTML element <marquee>"),
            "{error}"
        );
    }

    #[test]
    fn admission_rejects_external_background_resource_attributes() {
        for attribute in ["background", "background-image"] {
            let svg =
                format!(r#"<svg><path {attribute}="url(https://tracker.test/a.png)"/></svg>"#);
            let error =
                validate_admission_with_limits(&svg, RenderResourcePolicy::trusted_native())
                    .expect_err("external background resource");

            assert!(error.to_string().contains("non-local CSS URL"), "{error}");
        }
    }

    #[test]
    fn scoped_qualified_rules_reject_nested_items_at_both_stages() {
        for selector in ["#root", "#root .label"] {
            for body in [
                "fill:red;.inner{opacity:.5}",
                "fill:red;/* comment */@unknown sample;",
                "fill:{red}",
            ] {
                let svg = format!(
                    r#"<svg id="root"><style>{selector}{{{body}}}</style><path class="label"/></svg>"#
                );
                for validate in [validate_admission_with_limits, validate_static_with_limits] {
                    assert!(
                        validate(&svg, RenderResourcePolicy::trusted_native()).is_err(),
                        "{selector} {{{body}}}"
                    );
                }
            }
        }
    }

    #[test]
    fn scoped_qualified_rules_preserve_inert_declarations_and_groups() {
        let svg = r#"<svg id="root"><style>
            @media all{#root{fill:red}#root .label{--sample:@note;content:"{ @note }";fill:rgb(1,2,3)}}
            </style><path class="label" style='--sample:-moz-binding;content:"image()"'/></svg>"#;
        for validate in [validate_admission_with_limits, validate_static_with_limits] {
            validate(svg, RenderResourcePolicy::trusted_native()).unwrap();
        }
    }

    #[test]
    fn static_css_checks_resource_functions_and_binding_declarations_at_both_stages() {
        for declaration in [
            r"--sample:Im\61ge()",
            "--sample:src()",
            "--sample:cross-fade()",
            "--sample:-webkit-cross-fade()",
            "--sample:element()",
            "--sample:-moz-element()",
            "--sample:paint()",
            "--sample:-webkit-canvas()",
            "--sample:expression()",
            r"-MoZ-\62 inding:none",
        ] {
            for svg in [
                format!(
                    r#"<svg id="root"><style>#root .label{{fill:red;{declaration}}}</style><path class="label"/></svg>"#
                ),
                format!(r#"<svg><path style="fill:red;{declaration}"/></svg>"#),
            ] {
                for validate in [validate_admission_with_limits, validate_static_with_limits] {
                    let error = validate(&svg, RenderResourcePolicy::trusted_native()).unwrap_err();
                    assert!(error.to_string().contains("forbidden CSS"), "{error}");
                }
            }
        }
    }

    #[test]
    fn admission_allows_animation_only_for_the_staticization_stage() {
        let svg = r#"<svg id="root"><style>@keyframes dash{to{opacity:0}}#root .edge{animation:dash 1s}</style><path class="edge"/></svg>"#;

        validate_admission_with_limits(svg, RenderResourcePolicy::trusted_native()).unwrap();
        let error = validate(svg).expect_err("final animated CSS");
        assert!(error.to_string().contains("forbidden CSS"), "{error}");
    }

    #[test]
    fn static_css_keeps_siblings_inside_the_root_at_both_stages() {
        for selector in [
            "#root .a + .b",
            "#root > .a ~ .b",
            "#root.note /* note */ .a + .b",
            "#root/* note */>g + g",
            r"#r\6f ot .a + .b, #root .a ~ .b",
            "#root .note:has(+ .label)",
        ] {
            let svg = format!(r#"<svg id="root"><style>{selector}{{fill:red}}</style><g/></svg>"#);
            for validate in [validate_admission_with_limits, validate_static_with_limits] {
                validate(&svg, RenderResourcePolicy::trusted_native()).unwrap();
            }
        }
    }

    #[test]
    fn static_css_rejects_unsupported_and_recovered_rules_at_both_stages() {
        for css in [
            "@scope (#root){#root .note{fill:red}}",
            r"@media all{@sco\70 e (#root){#root .note{fill:red}}}",
            "@notes local;",
            "#root /* note */ + .label{fill:red}",
            "#root.note ~ .label{fill:red}",
            "#root .note || .label{fill:red}",
            "#root .note > + .label{fill:red}",
            "#root .note +{fill:red}",
            "#root .note; #root .label{fill:red}",
            "#root .note:is(.label] ){fill:red}",
            "#root .note{fill:red;",
            "#root .note{content:'note",
            "#root .note{fill:red}/* note",
            "@media all{#root .note{fill:red}",
        ] {
            let svg = format!(r#"<svg id="root"><style>{css}</style><g/></svg>"#);
            for validate in [validate_admission_with_limits, validate_static_with_limits] {
                assert!(
                    validate(&svg, RenderResourcePolicy::trusted_native()).is_err(),
                    "{css}"
                );
            }
        }
    }

    #[test]
    fn rejects_css_that_can_affect_the_rustdoc_host() {
        for css in [
            "body{display:none}",
            "html{filter:blur(20px)}",
            "#root, body{display:none}",
            "#root + body{display:none}",
            "@font-face{font-family:host;src:url(#font)}",
        ] {
            let svg = format!(r#"<svg id="root"><style>{css}</style></svg>"#);
            let error = validate(&svg).expect_err("host-affecting CSS");
            assert!(
                error.to_string().contains("CSS selector")
                    || error.to_string().contains("forbidden CSS"),
                "{css}: {error}"
            );
        }

        validate(
            r#"<svg id="root"><style>@media (prefers-color-scheme: dark){#root{fill:black}#root .node{stroke:white}}</style><g class="node"/></svg>"#,
        )
        .unwrap();
    }

    #[test]
    fn rejects_layout_escape_css_that_can_target_the_svg_root() {
        let validators: [fn(&str, RenderResourcePolicy) -> Result<()>; 2] =
            [validate_admission_with_limits, validate_static_with_limits];
        for svg in [
            r#"<svg id="root" style="position:fixed;inset:0;z-index:2147483647;pointer-events:auto"/>"#,
            r#"<svg id="root"><style>#root{position:fixed!important;inset:0;z-index:2147483647}</style></svg>"#,
            r#"<svg id="root"><style>@media (min-width:1px){#root{width:100vw;height:100vh}}</style></svg>"#,
            r#"<svg id="root"><style>#root.diagram{margin:-100px;transform:scale(100)}</style></svg>"#,
            r#"<svg id="root" width="100vw" height="100vh" style="pointer-events:auto"/>"#,
            r#"<svg id="root" width="999999999" height="999999999"/>"#,
            r#"<svg id="root" viewBox="0 0 999999999 1"/>"#,
            r#"<svg id="root" style="width:999999999px;height:999999999px"/>"#,
            r#"<svg id="root"><style>#root{width:calc(100% + 999999999px);height:999999999px;pointer-events:auto}</style></svg>"#,
            r#"<svg id="root" style="width:100%;padding:999999999px"/>"#,
            r#"<svg id="root"><style>#root{border:999999999px solid;aspect-ratio:1/999999999}</style></svg>"#,
        ] {
            for validator in validators {
                let error = validator(svg, RenderResourcePolicy::trusted_native())
                    .expect_err("root layout escape");
                assert!(
                    error.to_string().contains("SVG root layout"),
                    "{svg}: {error}"
                );
            }
        }
    }

    #[test]
    fn allows_only_literal_usecase_font_variables_on_the_svg_root() {
        let validators: [fn(&str, RenderResourcePolicy) -> Result<()>; 2] =
            [validate_admission_with_limits, validate_static_with_limits];
        for declarations in [
            "--mermaid-usecase-actor-font-size:14px;--mermaid-usecase-font-size:12px;\
             --mermaid-usecase-actor-font-family:'Open Sans', sans-serif;\
             --mermaid-usecase-font-family:Arial, sans-serif;\
             --mermaid-usecase-actor-font-weight:normal;--mermaid-usecase-font-weight:700",
            "--mermaid-usecase-actor-font-size:0px;--mermaid-usecase-font-weight:bold",
            "--mermaid-usecase-font-family:'inherit', sans-serif",
        ] {
            for svg in [
                format!(r#"<svg id="root" style="{declarations}"/>"#),
                format!(r#"<svg id="root"><style>#root{{{declarations}}}</style></svg>"#),
            ] {
                for validator in validators {
                    validator(&svg, RenderResourcePolicy::trusted_native()).unwrap();
                }
            }
        }
    }

    #[test]
    fn rejects_dynamic_or_unbounded_usecase_root_font_variables() {
        let validators: [fn(&str, RenderResourcePolicy) -> Result<()>; 2] =
            [validate_admission_with_limits, validate_static_with_limits];
        for declaration in [
            "--mermaid-usecase-other:fixed",
            "--mermaid-usecase-font-size:var(--host-size)",
            "--mermaid-usecase-font-size:calc(100vw)",
            "--mermaid-usecase-font-size:10vw",
            "--mermaid-usecase-font-size:-1px",
            "--mermaid-usecase-font-size:999999999px",
            "--mermaid-usecase-font-size:12px!important",
            "--mermaid-usecase-font-family:url(https://tracker.test/font)",
            "--mermaid-usecase-font-family:var(--host-font)",
            "--mermaid-usecase-font-family:inherit",
            "--mermaid-usecase-font-family:InHeRiT",
            "--mermaid-usecase-font-family:initial",
            "--mermaid-usecase-font-family:unset",
            "--mermaid-usecase-font-family:revert",
            "--mermaid-usecase-font-family:revert-layer",
            r"--mermaid-usecase-font-family:\69nherit",
            "--mermaid-usecase-font-family:Arial,",
            "--mermaid-usecase-font-family:",
            "--mermaid-usecase-font-weight:var(--host-weight)",
            "--mermaid-usecase-font-weight:1001",
            "--mermaid-usecase-font-weight:normal bold",
            "--mermaid-usecase-font-weight:normal;position:fixed",
        ] {
            for svg in [
                format!(r#"<svg id="root" style="{declaration}"/>"#),
                format!(r#"<svg id="root"><style>#root{{{declaration}}}</style></svg>"#),
            ] {
                for validator in validators {
                    assert!(
                        validator(&svg, RenderResourcePolicy::trusted_native()).is_err(),
                        "accepted {svg}"
                    );
                }
            }
        }
    }

    #[test]
    fn allows_layout_css_scoped_to_svg_descendants() {
        validate(
            r#"<svg id="root"><style>#root .node{position:absolute;z-index:2;transform:matrix(1,0,0,1,2,3)}</style><g class="node"/></svg>"#,
        )
        .unwrap();
        validate(r#"<svg id="root" width="100%" viewBox="0 0 681 400" style="max-width:681px"/>"#)
            .unwrap();
    }

    #[test]
    fn browser_publication_uses_its_own_budget_instead_of_native_backend_tree_depth() {
        let depth = crate::resources::MAX_RESVG_TREE_DEPTH + 1;
        let svg = format!(
            "<svg>{}<path/>{}</svg>",
            "<g>".repeat(depth),
            "</g>".repeat(depth)
        );
        for validator in [validate_admission_with_limits, validate_static_with_limits] {
            validator(&svg, RenderResourcePolicy::trusted_native()).unwrap();
        }
    }

    #[test]
    fn rejects_recursive_or_amplified_browser_use_expansion() {
        let validators: [fn(&str, RenderResourcePolicy) -> Result<()>; 2] =
            [validate_admission_with_limits, validate_static_with_limits];
        for svg in [
            r##"<svg><g id="loop"><use href="#loop"/></g></svg>"##,
            r##"<svg><g id="left"><use href="#right"/></g><g id="right"><use href="#left"/></g></svg>"##,
            r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><path id="safe"/><g id="loop"><use xlink:href="#safe" href="#loop"/></g></svg>"##,
        ] {
            for validator in validators {
                let error = validator(svg, RenderResourcePolicy::trusted_native())
                    .expect_err("recursive browser use expansion");
                assert!(error.to_string().contains("cycle"), "{svg}: {error}");
            }
        }

        let mut amplified = String::from(r#"<svg><defs><g id="level-0"><path/></g>"#);
        for level in 1..=6 {
            amplified.push_str(&format!(
                r##"<g id="level-{level}"><use href="#level-{}"/><use href="#level-{}"/></g>"##,
                level - 1,
                level - 1
            ));
        }
        amplified.push_str(r##"</defs><use href="#level-6"/></svg>"##);
        let limits = RenderResourcePolicy::trusted_native()
            .with_limit(ResourceLimitId::MaxSvgElements, 64)
            .unwrap();
        for validator in validators {
            let error = validator(&amplified, limits).expect_err("amplified use expansion");
            assert!(error.to_string().contains("max_svg_elements"), "{error}");
        }

        for validator in validators {
            validator(
                r##"<svg><defs><path id="shared"/></defs><use href="#shared"/><use href="#shared"/></svg>"##,
                RenderResourcePolicy::trusted_native(),
            )
            .unwrap();
        }
    }
}
