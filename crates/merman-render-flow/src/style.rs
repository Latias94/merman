pub mod compiled;
mod edge_plan;
pub mod node;

pub use edge_plan::{FlowchartEdgeAnimationResolution, FlowchartEdgeStylePlan};

use indexmap::{IndexMap, map::Entry};
use merman_render_core::{
    mermaid_style::{
        self, HtmlTextGeometryDeclarations, HtmlTextProperty, InvalidCssLength,
        ParsedStyleDeclaration,
    },
    text::{self, TextMetrics, TextStyle},
};
use rustc_hash::FxBuildHasher;
use std::borrow::Cow;
use std::hash::Hash;

pub(crate) fn bind_swimlane_edge_path_sources(
    styles: &FlowchartEdgeStylePlan,
    key: crate::projection::FlowchartEdgeKey,
    compatibility: &crate::theme::FlowchartCompatibilityBinding,
    work: &merman_render_core::resources::OperationWorkMeter,
) -> merman_render_core::Result<()> {
    if !compatibility.html_labels && compatibility.look.is_hand_drawn() {
        return Ok(());
    }
    styles.bind_path_sources_for(key, compatibility.html_labels, true, false, work)
}

#[cfg(feature = "layout-shoal")]
#[doc(hidden)]
pub struct FlowchartFitWidthNodeStrokes<'a> {
    definitions: &'a IndexMap<String, Vec<String>>,
    assigned: compiled::FlowchartNodeClassStyles<'a>,
    structural: node::stroke::NodeStrokeClassStyles<'a>,
    compatibility: &'a crate::theme::FlowchartCompatibilityBinding,
}

#[cfg(feature = "layout-shoal")]
impl<'a> FlowchartFitWidthNodeStrokes<'a> {
    pub fn new(
        definitions: &'a IndexMap<String, Vec<String>>,
        compatibility: &'a crate::theme::FlowchartCompatibilityBinding,
    ) -> Self {
        Self {
            definitions,
            assigned: compiled::FlowchartNodeClassStyles::new(definitions),
            structural: node::stroke::NodeStrokeClassStyles::new(definitions),
            compatibility,
        }
    }

    pub fn authored_pen(
        &mut self,
        node: &merman_model::families::flowchart::FlowNode,
        shape: crate::shapes::FlowchartShape,
        mut charge: impl FnMut(usize) -> merman_render_core::Result<()>,
    ) -> merman_render_core::Result<Option<kurbo::Stroke>> {
        if self.definitions.is_empty() && node.styles.is_empty() {
            return Ok(None);
        }
        let include_default = node.layout_shape.as_deref() != Some("collapsedGroup");
        let classes = flowchart_effective_node_class_names(self.definitions, &node.classes)
            .filter(|class| include_default || *class != "default");
        let assigned = classes
            .filter_map(|class| self.definitions.get(class))
            .flatten();
        for style in assigned.chain(&node.styles) {
            charge(style.len().div_ceil(16).max(1))?;
        }
        let local = self
            .assigned
            .compile(&node.classes, &node.styles, include_default);
        self.structural
            .shoal_pen(node, shape, &local, self.compatibility, charge)
    }
}

pub(crate) fn first_label_rect_style<'a>(
    defaults: &'a [String],
    edge: &'a [String],
) -> Option<&'a String> {
    defaults.first().or_else(|| edge.first())
}

fn parse_style_decl(s: &str) -> Option<(&str, &str, bool)> {
    let parsed = mermaid_style::parse_style_declaration(s)?;
    Some((parsed.property_source(), parsed.value(), parsed.important()))
}

pub fn flowchart_split_mermaid_style_decls(s: &str) -> impl Iterator<Item = &str> {
    fn looks_like_key_start(s: &str) -> bool {
        let s = s.trim_start();
        let Some((k, _)) = s.split_once(':') else {
            return false;
        };
        let k = k.trim();
        !k.is_empty()
            && k.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    }

    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        if ch != ',' {
            continue;
        }
        if looks_like_key_start(&s[i + 1..]) {
            let p = s[start..i].trim();
            if !p.is_empty() {
                parts.push(p);
            }
            start = i + 1;
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts.into_iter()
}

pub fn flowchart_is_source_spelled_label_style_key(key: &str) -> bool {
    matches!(
        key.trim(),
        "color"
            | "font-size"
            | "font-family"
            | "font-weight"
            | "font-style"
            | "text-decoration"
            | "text-align"
            | "text-transform"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "text-shadow"
            | "text-overflow"
            | "white-space"
            | "word-wrap"
            | "word-break"
            | "overflow-wrap"
            | "hyphens"
    )
}

#[derive(Debug)]
pub struct FlowchartTextStyleResolution<'a> {
    pub style: Cow<'a, TextStyle>,
    pub terminal_foreground: Option<FlowchartTerminalForeground>,
    pub html_geometry: HtmlTextGeometryDeclarations,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowchartTerminalForegroundProvenance {
    ThemeNode,
    ThemeTitle,
    AssignedClass,
    InlineStyle,
    #[cfg(any(test, feature = "diagram-swimlane"))]
    EdgeLabelStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowchartTerminalForeground {
    value: String,
    provenance: FlowchartTerminalForegroundProvenance,
    important: bool,
}

impl FlowchartTerminalForeground {
    pub fn new(value: &str, provenance: FlowchartTerminalForegroundProvenance) -> Self {
        Self {
            value: value.trim().to_string(),
            provenance,
            important: false,
        }
    }

    fn observe(
        target: &mut Option<Self>,
        value: &str,
        provenance: FlowchartTerminalForegroundProvenance,
        important: bool,
    ) {
        if target
            .as_ref()
            .is_some_and(|current| current.important && !important)
        {
            return;
        }
        *target = Some(Self {
            value: value.trim().to_string(),
            provenance,
            important,
        });
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub const fn provenance(&self) -> FlowchartTerminalForegroundProvenance {
        self.provenance
    }
}

impl AsRef<TextStyle> for FlowchartTextStyleResolution<'_> {
    fn as_ref(&self) -> &TextStyle {
        self.style.as_ref()
    }
}

impl<'a> FlowchartTextStyleResolution<'a> {
    pub fn borrowed(style: &'a TextStyle) -> Self {
        Self {
            style: Cow::Borrowed(style),
            terminal_foreground: None,
            html_geometry: HtmlTextGeometryDeclarations::default(),
        }
    }

    pub fn terminal_foreground(&self) -> Option<&FlowchartTerminalForeground> {
        self.terminal_foreground.as_ref()
    }
}

impl std::ops::Deref for FlowchartTextStyleResolution<'_> {
    type Target = TextStyle;

    fn deref(&self) -> &Self::Target {
        self.style.as_ref()
    }
}

struct FlowchartTextStyleResolver<'a, 's> {
    resolution: FlowchartTextStyleResolution<'a>,
    base: &'a TextStyle,
    typography: [Option<(&'s str, bool)>; 4],
    html_geometry: [Option<(&'s str, bool)>; 4],
}

impl<'a, 's> FlowchartTextStyleResolver<'a, 's> {
    fn new(base: &'a TextStyle) -> Self {
        Self {
            resolution: FlowchartTextStyleResolution::borrowed(base),
            base,
            typography: Default::default(),
            html_geometry: Default::default(),
        }
    }

    fn observe(
        &mut self,
        key: &str,
        value: &'s str,
        provenance: FlowchartTerminalForegroundProvenance,
        important: bool,
    ) {
        if !flowchart_is_source_spelled_label_style_key(key) {
            return;
        }
        let index = match key {
            "font-family" => Some(0),
            "font-size" => Some(1),
            "font-weight" => Some(2),
            "font-style" => Some(3),
            _ => None,
        };
        if let Some(index) = index
            && self.typography[index]
                .as_ref()
                .is_none_or(|(_, previous)| important || !previous)
        {
            // compileStyles replaces a declaration before the browser validates its value.
            self.typography[index] = Some((value, important));
        }
        if let Some(property) = HtmlTextProperty::named(key) {
            let winner = &mut self.html_geometry[property as usize];
            if winner.is_none_or(|(_, previous)| important || !previous) {
                *winner = Some((value, important));
            }
        }
        if key.trim() == "color" {
            FlowchartTerminalForeground::observe(
                &mut self.resolution.terminal_foreground,
                value,
                provenance,
                important,
            );
        }
    }

    fn finish(mut self) -> FlowchartTextStyleResolution<'a> {
        let mut cascade = mermaid_style::TextStyleCascade::new(
            self.base,
            mermaid_style::CssFontSizeContext::uniform(self.base.font_size),
        );
        for (property, winner) in ["font-family", "font-size", "font-weight", "font-style"]
            .into_iter()
            .zip(self.typography.iter())
        {
            if let Some((value, important)) = winner {
                cascade.observe(property, value, *important);
            }
        }
        self.resolution.style = cascade.finish();
        for (property, winner) in HtmlTextProperty::ALL.into_iter().zip(self.html_geometry) {
            if let Some((value, _)) = winner {
                self.resolution.html_geometry.set(property, value);
            }
        }
        self.resolution
    }
}

/// Keep the first position of each authored spelling while replacing its winning value.
/// SVG emission and layout must agree on the order seen by the CSS cascade.
pub fn flowchart_insert_style_by_spelling<K: Eq + Hash, V>(
    declarations: &mut IndexMap<K, V, FxBuildHasher>,
    spelling: K,
    declaration: V,
    is_important: impl Fn(&V) -> bool,
) {
    match declarations.entry(spelling) {
        Entry::Vacant(entry) => {
            entry.insert(declaration);
        }
        Entry::Occupied(mut entry) => {
            if style_priority_can_replace(is_important(entry.get()), || is_important(&declaration))
            {
                entry.insert(declaration);
            }
        }
    }
}

fn style_priority_can_replace(
    previous_important: bool,
    incoming_important: impl FnOnce() -> bool,
) -> bool {
    !previous_important || incoming_important()
}

fn flowchart_style_declarations<'b, 's>(
    class_defs: &'s IndexMap<String, Vec<String>>,
    class_names: impl IntoIterator<Item = &'b str>,
    inline_styles: &'s [String],
) -> impl Iterator<
    Item = (
        ParsedStyleDeclaration<'s>,
        FlowchartTerminalForegroundProvenance,
    ),
> {
    let assigned = class_names
        .into_iter()
        .filter_map(move |class| class_defs.get(class))
        .flatten()
        .map(|declaration| {
            (
                declaration,
                FlowchartTerminalForegroundProvenance::AssignedClass,
            )
        });
    let inline = inline_styles.iter().map(|declaration| {
        (
            declaration,
            FlowchartTerminalForegroundProvenance::InlineStyle,
        )
    });
    assigned.chain(inline).flat_map(|(group, provenance)| {
        flowchart_split_mermaid_style_decls(group).filter_map(move |raw| {
            mermaid_style::parse_style_declaration(raw).map(|declaration| (declaration, provenance))
        })
    })
}

fn flowchart_text_style_resolver_for_class_names<'a, 'b, 's>(
    base: &'a TextStyle,
    class_defs: &'s IndexMap<String, Vec<String>>,
    class_names: impl IntoIterator<Item = &'b str>,
    inline_styles: &'s [String],
) -> FlowchartTextStyleResolver<'a, 's> {
    let mut resolver = FlowchartTextStyleResolver::new(base);
    for (declaration, provenance) in
        flowchart_style_declarations(class_defs, class_names, inline_styles)
    {
        resolver.observe(
            declaration.property_source(),
            declaration.value(),
            provenance,
            declaration.important(),
        );
    }
    resolver
}

#[derive(Default)]
pub struct FlowchartRectangleCssSize {
    pub size: [Option<f64>; 2],
    important: [bool; 2],
}

impl FlowchartRectangleCssSize {
    pub fn observe(
        &mut self,
        property: &str,
        important: bool,
        length: impl FnOnce() -> Result<Option<f64>, InvalidCssLength>,
    ) {
        if let Some(index) = rectangle_dimension_index(property)
            && (important || !self.important[index])
            && let Ok(length) = length()
        {
            self.size[index] = length;
            self.important[index] = important;
        }
    }

    pub fn has_important(&self, property: &str) -> bool {
        rectangle_dimension_index(property).is_some_and(|index| self.important[index])
    }
}

fn rectangle_dimension_index(property: &str) -> Option<usize> {
    match property {
        "width" => Some(0),
        "height" => Some(1),
        _ => None,
    }
}

#[derive(Default)]
struct RectangleStyleDeclarations<'a>(IndexMap<&'a str, ParsedStyleDeclaration<'a>, FxBuildHasher>);

impl<'a> RectangleStyleDeclarations<'a> {
    fn observe(&mut self, declaration: ParsedStyleDeclaration<'a>) {
        flowchart_insert_style_by_spelling(
            &mut self.0,
            declaration.property_source(),
            declaration,
            ParsedStyleDeclaration::important,
        );
    }

    fn finish(self) -> [Option<f64>; 2] {
        let mut dimensions = FlowchartRectangleCssSize::default();
        for declaration in self.0.into_values() {
            dimensions.observe(declaration.property(), declaration.important(), || {
                declaration.svg_rect_length_px()
            });
        }
        dimensions.size
    }
}

#[cfg(feature = "layout-dagre")]
pub fn flowchart_subgraph_css_size(
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    inline_styles: &[String],
) -> [Option<f64>; 2] {
    let mut dimensions = RectangleStyleDeclarations::default();
    for (declaration, _) in flowchart_style_declarations(
        class_defs,
        classes.iter().map(String::as_str),
        inline_styles,
    ) {
        if matches!(declaration.property(), "width" | "height") {
            dimensions.observe(declaration);
        }
    }
    dimensions.finish()
}

pub fn flowchart_node_layout_style<'a>(
    base: &'a TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    inline_styles: &[String],
) -> (FlowchartTextStyleResolution<'a>, [Option<f64>; 2]) {
    flowchart_node_layout_style_with_observer(base, class_defs, classes, inline_styles, |_| {})
}

pub(crate) fn flowchart_node_layout_style_with_observer<'a>(
    base: &'a TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    inline_styles: &[String],
    mut observe: impl FnMut(&ParsedStyleDeclaration<'_>),
) -> (FlowchartTextStyleResolution<'a>, [Option<f64>; 2]) {
    let classes = flowchart_effective_node_class_names(class_defs, classes);
    if inline_styles.is_empty() && classes.clone().next().is_none() {
        return (FlowchartTextStyleResolution::borrowed(base), [None; 2]);
    }

    let mut resolver = FlowchartTextStyleResolver::new(base);
    let mut dimensions = RectangleStyleDeclarations::default();
    for (declaration, provenance) in
        flowchart_style_declarations(class_defs, classes, inline_styles)
    {
        observe(&declaration);
        if matches!(declaration.property(), "width" | "height") {
            dimensions.observe(declaration);
        } else {
            resolver.observe(
                declaration.property_source(),
                declaration.value(),
                provenance,
                declaration.important(),
            );
        }
    }

    (resolver.finish(), dimensions.finish())
}

const IMPLICIT_NODE_CLASSES: [&str; 2] = ["default", "node"];

pub fn flowchart_effective_node_class_names<'a>(
    class_defs: &'a IndexMap<String, Vec<String>>,
    classes: &'a [String],
) -> impl Iterator<Item = &'a str> + Clone {
    let [default, node] =
        IMPLICIT_NODE_CLASSES.map(|name| class_defs.contains_key(name).then_some(name));
    default
        .into_iter()
        .chain(node)
        .chain(classes.iter().map(String::as_str))
}

pub fn flowchart_effective_text_style_for_node_classes<'a>(
    base: &'a TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    inline_styles: &[String],
) -> Cow<'a, TextStyle> {
    let effective_classes = flowchart_effective_node_class_names(class_defs, classes);
    if inline_styles.is_empty() && effective_classes.clone().next().is_none() {
        return Cow::Borrowed(base);
    }
    flowchart_text_style_resolver_for_class_names(
        base,
        class_defs,
        effective_classes,
        inline_styles,
    )
    .finish()
    .style
}

pub fn flowchart_effective_text_style_for_classes<'a>(
    base: &'a TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    inline_styles: &[String],
) -> std::borrow::Cow<'a, TextStyle> {
    flowchart_effective_text_style_for_classes_with_provenance(
        base,
        class_defs,
        classes,
        inline_styles,
    )
    .style
}

pub fn flowchart_effective_text_style_for_classes_with_provenance<'a>(
    base: &'a TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    inline_styles: &[String],
) -> FlowchartTextStyleResolution<'a> {
    if classes.is_empty() && inline_styles.is_empty() {
        return FlowchartTextStyleResolution::borrowed(base);
    }

    flowchart_text_style_resolver_for_class_names(
        base,
        class_defs,
        classes.iter().map(|class| class.as_str()),
        inline_styles,
    )
    .finish()
}

/// Mermaid first compiles edge classes and then applies the concatenated `linkStyle default`
/// and per-edge declarations. The resulting style is applied after SVG line wrapping, but it owns
/// the final text bbox used by the layout graph.
#[cfg(test)]
fn flowchart_effective_edge_label_text_style<'a>(
    base: &'a TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &'a [String],
    default_edge_styles: &[String],
    edge_styles: &[String],
) -> std::borrow::Cow<'a, TextStyle> {
    flowchart_effective_edge_label_text_style_with_provenance(
        base,
        class_defs,
        classes,
        default_edge_styles,
        edge_styles,
    )
    .style
}

#[cfg(test)]
fn flowchart_effective_edge_label_text_style_with_provenance<'a>(
    base: &'a TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    default_edge_styles: &[String],
    edge_styles: &[String],
) -> FlowchartTextStyleResolution<'a> {
    if classes.is_empty() && default_edge_styles.is_empty() && edge_styles.is_empty() {
        return FlowchartTextStyleResolution::borrowed(base);
    }

    let mut resolver = flowchart_text_style_resolver_for_class_names(
        base,
        class_defs,
        classes.iter().map(|class| class.as_str()),
        &[],
    );
    for declaration in default_edge_styles.iter().chain(edge_styles) {
        for declaration in flowchart_split_mermaid_style_decls(declaration) {
            let Some((key, value, important)) = parse_style_decl(declaration) else {
                continue;
            };
            resolver.observe(
                key,
                value,
                FlowchartTerminalForegroundProvenance::EdgeLabelStyle,
                important,
            );
        }
    }
    resolver.finish()
}

/// Mermaid's Swimlane adapter moves an edge label onto a fresh `labelRect` node and copies only
/// the first entry from the already-concatenated default/edge `labelStyle` array. Classes and later
/// style entries remain on the original edge and must not affect the label node's measurement.
#[cfg(any(test, feature = "diagram-swimlane"))]
pub fn flowchart_swimlane_label_rect_text_style<'a>(
    base: &'a TextStyle,
    default_edge_styles: &[String],
    edge_styles: &[String],
) -> std::borrow::Cow<'a, TextStyle> {
    flowchart_swimlane_label_rect_text_style_with_provenance(base, default_edge_styles, edge_styles)
        .style
}

#[cfg(any(test, feature = "diagram-swimlane"))]
fn flowchart_swimlane_label_rect_text_style_with_provenance<'a>(
    base: &'a TextStyle,
    default_edge_styles: &[String],
    edge_styles: &[String],
) -> FlowchartTextStyleResolution<'a> {
    let Some(first_style) = first_label_rect_style(default_edge_styles, edge_styles) else {
        return FlowchartTextStyleResolution::borrowed(base);
    };

    let mut resolver = FlowchartTextStyleResolver::new(base);
    for declaration in flowchart_split_mermaid_style_decls(first_style) {
        let Some((key, value, important)) = parse_style_decl(declaration) else {
            continue;
        };
        resolver.observe(
            key,
            value,
            FlowchartTerminalForegroundProvenance::EdgeLabelStyle,
            important,
        );
    }
    resolver.finish()
}

#[derive(Debug, Clone, Copy, Default)]
struct CssBoxEdges {
    top: f64,
    right: f64,
    bottom: f64,
    left: f64,
}

impl CssBoxEdges {
    fn set_shorthand(&mut self, values: &[f64]) {
        match values {
            [all] => {
                self.top = *all;
                self.right = *all;
                self.bottom = *all;
                self.left = *all;
            }
            [vertical, horizontal] => {
                self.top = *vertical;
                self.right = *horizontal;
                self.bottom = *vertical;
                self.left = *horizontal;
            }
            [top, horizontal, bottom] => {
                self.top = *top;
                self.right = *horizontal;
                self.bottom = *bottom;
                self.left = *horizontal;
            }
            [top, right, bottom, left] => {
                self.top = *top;
                self.right = *right;
                self.bottom = *bottom;
                self.left = *left;
            }
            _ => {}
        }
    }

    fn horizontal(self) -> f64 {
        self.left + self.right
    }

    fn vertical(self) -> f64 {
        self.top + self.bottom
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum HtmlSpanDisplay {
    #[default]
    Inline,
    InlineBlock,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct HtmlSpanBoxStyle {
    display: HtmlSpanDisplay,
    margin: CssBoxEdges,
    padding: CssBoxEdges,
    border_width: CssBoxEdges,
    border_visible: [bool; 4],
    line_height: f64,
}

impl HtmlSpanBoxStyle {
    fn new(font_size: f64) -> Self {
        Self {
            display: HtmlSpanDisplay::Inline,
            margin: CssBoxEdges::default(),
            padding: CssBoxEdges::default(),
            // CSS initializes border width to `medium`, but a `none` border style makes its
            // used width zero until a declaration enables it.
            border_width: CssBoxEdges {
                top: 3.0,
                right: 3.0,
                bottom: 3.0,
                left: 3.0,
            },
            border_visible: [false; 4],
            line_height: font_size.max(1.0) * 1.5,
        }
    }

    fn visible_border_width(self) -> CssBoxEdges {
        CssBoxEdges {
            top: if self.border_visible[0] {
                self.border_width.top
            } else {
                0.0
            },
            right: if self.border_visible[1] {
                self.border_width.right
            } else {
                0.0
            },
            bottom: if self.border_visible[2] {
                self.border_width.bottom
            } else {
                0.0
            },
            left: if self.border_visible[3] {
                self.border_width.left
            } else {
                0.0
            },
        }
    }
}

fn css_box_length_px(raw: &str, font_size: f64, allow_negative: bool) -> Option<f64> {
    let raw = raw.trim().trim_end_matches("!important").trim();
    if raw.eq_ignore_ascii_case("auto") {
        return Some(0.0);
    }
    let lower = raw.to_ascii_lowercase();
    let value = if let Some(value) = lower.strip_suffix("px") {
        value.trim().parse::<f64>().ok()?
    } else if let Some(value) = lower.strip_suffix("rem") {
        value.trim().parse::<f64>().ok()? * font_size
    } else if let Some(value) = lower.strip_suffix("em") {
        value.trim().parse::<f64>().ok()? * font_size
    } else if lower == "0" || lower == "+0" || lower == "-0" {
        0.0
    } else {
        return None;
    };
    if !value.is_finite() || (!allow_negative && value < 0.0) {
        return None;
    }
    Some(value)
}

fn css_box_shorthand_px(raw: &str, font_size: f64, allow_negative: bool) -> Option<Vec<f64>> {
    let values = raw
        .split_ascii_whitespace()
        .map(|value| css_box_length_px(value, font_size, allow_negative))
        .collect::<Option<Vec<_>>>()?;
    (1..=4).contains(&values.len()).then_some(values)
}

fn css_border_width_px(raw: &str, font_size: f64) -> Option<f64> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => css_box_length_px(raw, font_size, false),
    }
}

fn css_border_style_visible(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" | "hidden" => Some(false),
        "dotted" | "dashed" | "solid" | "double" | "groove" | "ridge" | "inset" | "outset" => {
            Some(true)
        }
        _ => None,
    }
}

fn css_border_shorthand(raw: &str, font_size: f64) -> (f64, bool) {
    let mut width = 3.0;
    let mut visible = false;
    for token in raw.split_ascii_whitespace() {
        if let Some(value) = css_border_width_px(token, font_size) {
            width = value;
        }
        if let Some(value) = css_border_style_visible(token) {
            visible = value;
        }
    }
    (width, visible)
}

fn set_border_width_side(edges: &mut CssBoxEdges, side: usize, width: f64) {
    match side {
        0 => edges.top = width,
        1 => edges.right = width,
        2 => edges.bottom = width,
        3 => edges.left = width,
        _ => unreachable!("CSS box side index"),
    }
}

fn apply_html_span_box_decl(
    style: &mut HtmlSpanBoxStyle,
    property: &str,
    value: &str,
    font_size: f64,
) {
    let property = property.trim().to_ascii_lowercase();
    match property.as_str() {
        "display" => {
            style.display = match value.trim().to_ascii_lowercase().as_str() {
                "inline" => HtmlSpanDisplay::Inline,
                "inline-block" => HtmlSpanDisplay::InlineBlock,
                _ => HtmlSpanDisplay::Other,
            };
        }
        "margin" => {
            if let Some(values) = css_box_shorthand_px(value, font_size, true) {
                style.margin.set_shorthand(&values);
            }
        }
        "padding" => {
            if let Some(values) = css_box_shorthand_px(value, font_size, false) {
                style.padding.set_shorthand(&values);
            }
        }
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" | "padding-top"
        | "padding-right" | "padding-bottom" | "padding-left" => {
            let is_margin = property.starts_with("margin-");
            let allow_negative = is_margin;
            let Some(length) = css_box_length_px(value, font_size, allow_negative) else {
                return;
            };
            let edges = if is_margin {
                &mut style.margin
            } else {
                &mut style.padding
            };
            match property.rsplit('-').next() {
                Some("top") => edges.top = length,
                Some("right") => edges.right = length,
                Some("bottom") => edges.bottom = length,
                Some("left") => edges.left = length,
                _ => unreachable!("matched CSS box side"),
            }
        }
        "border" => {
            let (width, visible) = css_border_shorthand(value, font_size);
            style.border_width.set_shorthand(&[width]);
            style.border_visible.fill(visible);
        }
        "border-width" => {
            let values = value
                .split_ascii_whitespace()
                .map(|token| css_border_width_px(token, font_size))
                .collect::<Option<Vec<_>>>();
            if let Some(values) = values.filter(|values| (1..=4).contains(&values.len())) {
                style.border_width.set_shorthand(&values);
            }
        }
        "border-style" => {
            let values = value
                .split_ascii_whitespace()
                .map(css_border_style_visible)
                .collect::<Option<Vec<_>>>();
            if let Some(values) = values.filter(|values| (1..=4).contains(&values.len())) {
                let mut expanded = CssBoxEdges::default();
                expanded.set_shorthand(
                    &values
                        .iter()
                        .map(|visible| f64::from(*visible))
                        .collect::<Vec<_>>(),
                );
                style.border_visible = [
                    expanded.top != 0.0,
                    expanded.right != 0.0,
                    expanded.bottom != 0.0,
                    expanded.left != 0.0,
                ];
            }
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let side = match property.as_str() {
                "border-top" => 0,
                "border-right" => 1,
                "border-bottom" => 2,
                "border-left" => 3,
                _ => unreachable!("matched CSS border side"),
            };
            let (width, visible) = css_border_shorthand(value, font_size);
            set_border_width_side(&mut style.border_width, side, width);
            style.border_visible[side] = visible;
        }
        "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
            let Some(width) = css_border_width_px(value, font_size) else {
                return;
            };
            let side = match property.as_str() {
                "border-top-width" => 0,
                "border-right-width" => 1,
                "border-bottom-width" => 2,
                "border-left-width" => 3,
                _ => unreachable!("matched CSS border width side"),
            };
            set_border_width_side(&mut style.border_width, side, width);
        }
        "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
            let Some(visible) = css_border_style_visible(value) else {
                return;
            };
            let side = match property.as_str() {
                "border-top-style" => 0,
                "border-right-style" => 1,
                "border-bottom-style" => 2,
                "border-left-style" => 3,
                _ => unreachable!("matched CSS border style side"),
            };
            style.border_visible[side] = visible;
        }
        "line-height" => {
            let value = value.trim().trim_end_matches("!important").trim();
            let parsed = if let Some(percent) = value.strip_suffix('%') {
                percent
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .map(|percent| font_size * percent / 100.0)
            } else if let Ok(factor) = value.parse::<f64>() {
                Some(font_size * factor)
            } else {
                css_box_length_px(value, font_size, false)
            };
            if let Some(line_height) = parsed.filter(|line_height| *line_height > 0.0) {
                style.line_height = line_height;
            }
        }
        _ => {}
    }
}

fn flowchart_html_span_box_matches<'defs, 'class>(
    class_defs: &'defs IndexMap<String, Vec<String>>,
    classes: impl IntoIterator<Item = &'class str>,
) -> Vec<(usize, &'defs [String])> {
    // `createCssStyles()` emits one selector per class definition in definition order. All
    // selectors have equal specificity, so stylesheet order, rather than the order in a node's
    // `class` attribute, owns the cascade for the generated `<span>`.
    let mut matching = IMPLICIT_NODE_CLASSES
        .into_iter()
        .chain(classes)
        .filter_map(|class| class_defs.get_full(class))
        .map(|(index, _, declarations)| (index, declarations.as_slice()))
        .collect::<Vec<_>>();
    matching.sort_unstable_by_key(|(index, _)| *index);
    matching.dedup_by_key(|(index, _)| *index);
    matching
}

fn flowchart_html_span_box_style(
    matching: Vec<(usize, &[String])>,
    font_size: f64,
) -> HtmlSpanBoxStyle {
    let mut style = HtmlSpanBoxStyle::new(font_size);
    for (_, declarations) in matching {
        for declaration in declarations {
            for declaration in flowchart_split_mermaid_style_decls(declaration) {
                let Some((property, value, _important)) = parse_style_decl(declaration) else {
                    continue;
                };
                apply_html_span_box_decl(&mut style, property, value, font_size);
            }
        }
    }
    style
}

pub fn flowchart_apply_html_node_class_box_metrics(
    metrics: &mut TextMetrics,
    raw_label: &str,
    label_type: &str,
    text_style: &TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
) {
    if raw_label.is_empty() || class_defs.is_empty() {
        return;
    }
    let matching = flowchart_html_span_box_matches(class_defs, classes.iter().map(String::as_str));
    let box_style = flowchart_html_span_box_style(matching, text_style.font_size);
    apply_html_span_box_metrics(metrics, raw_label, label_type, box_style);
}

#[cfg(all(
    feature = "layout-swimlane",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
pub(crate) fn flowchart_apply_swimlane_html_node_class_box_metrics(
    metrics: &mut TextMetrics,
    (raw_label, label_type): (&str, &str),
    text_style: &TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    classes: &[String],
    dom: crate::class_style::FlowchartLabelDom<'_>,
    work: &merman_render_core::resources::OperationWorkMeter,
) -> merman_render_core::Result<()> {
    if raw_label.is_empty() || class_defs.is_empty() {
        return Ok(());
    }
    work.charge(raw_label.len())?;
    let shells = dom.classes();
    work.charge(shells.len().saturating_add(classes.len()))?;
    let matching = flowchart_html_span_box_matches(
        class_defs,
        shells
            .into_iter()
            .filter_map(|(class, depth)| (depth < 2).then_some(class))
            .chain(classes.iter().map(String::as_str)),
    );
    for (_, declarations) in &matching {
        for declaration in *declarations {
            work.charge(declaration.len())?;
        }
    }
    let box_style = flowchart_html_span_box_style(matching, text_style.font_size);
    apply_html_span_box_metrics(metrics, raw_label, label_type, box_style);
    Ok(())
}

fn apply_html_span_box_metrics(
    metrics: &mut TextMetrics,
    raw_label: &str,
    label_type: &str,
    box_style: HtmlSpanBoxStyle,
) {
    let has_block_child = if label_type == "markdown" {
        text::mermaid_markdown_wants_paragraph_wrap(raw_label)
    } else {
        // Mermaid's `nonMarkdownToHTML()` wraps every non-empty label in `<p>...</p>`.
        true
    };
    let border = box_style.visible_border_width();
    let horizontal =
        box_style.margin.horizontal() + box_style.padding.horizontal() + border.horizontal();
    let vertical = box_style.margin.vertical() + box_style.padding.vertical() + border.vertical();

    match box_style.display {
        HtmlSpanDisplay::Inline if has_block_child && horizontal.abs() > f64::EPSILON => {
            // An inline span containing a block `<p>` is split into an inline fragment before the
            // block, the block itself, and a fragment after it. Horizontal box edges give both
            // otherwise-empty fragments inline advance, so each occupies one inherited line box.
            metrics.width = metrics.width.max(horizontal.abs());
            metrics.height += 2.0 * box_style.line_height;
            metrics.line_count += 2;
        }
        HtmlSpanDisplay::Inline => {
            metrics.width = (metrics.width + horizontal).max(0.0);
        }
        HtmlSpanDisplay::InlineBlock => {
            metrics.width = (metrics.width + horizontal).max(0.0);
            metrics.height = (metrics.height + vertical).max(0.0);
        }
        HtmlSpanDisplay::Other => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_class_box_styles_follow_stylesheet_order() {
        let class_defs = [
            ("third", "padding-left:4em"),
            ("node", "display:inline-block"),
            ("default", "padding:2px"),
            ("unrelated", "padding:89px"),
            ("second", "padding-left:1em"),
        ]
        .into_iter()
        .map(|(name, declaration)| (name.to_owned(), vec![declaration.to_owned()]))
        .collect();
        let classes = ["second", "third", "third", "unknown"].map(str::to_owned);
        let matching =
            flowchart_html_span_box_matches(&class_defs, classes.iter().map(String::as_str));
        let style = flowchart_html_span_box_style(matching, 10.0);

        assert_eq!(style.padding.left, 10.0);
        assert_eq!(style.padding.right, 2.0);
        assert!(matches!(style.display, HtmlSpanDisplay::InlineBlock));
    }

    #[test]
    fn text_style_resolution_uses_the_compiled_invalid_winner() {
        let base = TextStyle {
            font_size: 16.0,
            ..TextStyle::default()
        };
        for (source, expected) in [
            ("font-size:32px,font-size:invalid", 16.0),
            ("font-size:32px !important,font-size:invalid", 32.0),
            ("font-size:32px,font-size:invalid !important", 16.0),
        ] {
            let style = flowchart_effective_text_style_for_classes(
                &base,
                &IndexMap::new(),
                &[],
                &[source.to_owned()],
            )
            .into_owned();
            assert_eq!(style.font_size, expected, "{source}");
        }
    }

    #[test]
    fn swimlane_label_rect_uses_only_the_first_concatenated_edge_style() {
        let base = TextStyle::default();
        let default_styles = vec![
            "font-size:24px".to_string(),
            "font-weight:bold".to_string(),
            "font-size:20px".to_string(),
        ];
        let edge_styles = vec![
            "font-size:12px".to_string(),
            "font-style:italic".to_string(),
        ];

        let style = flowchart_swimlane_label_rect_text_style(&base, &default_styles, &edge_styles);

        assert_eq!(style.font_size, 24.0);
        assert_eq!(style.font_weight, None);
        assert_eq!(style.font_style, None);
    }

    #[test]
    fn swimlane_label_rect_falls_back_to_the_first_edge_style() {
        let base = TextStyle::default();
        let edge_styles = vec![
            "font-size:18px,font-style:italic".to_string(),
            "font-size:30px".to_string(),
        ];

        let style = flowchart_swimlane_label_rect_text_style(&base, &[], &edge_styles);

        assert_eq!(style.font_size, 18.0);
        assert_eq!(style.font_style.as_deref(), Some("italic"));
    }

    #[test]
    fn edge_label_text_style_applies_class_then_default_then_edge_declarations() {
        let base = TextStyle::default();
        let class_defs = IndexMap::from([(
            "accent".to_string(),
            vec!["font-size:18px,font-style:italic".to_string()],
        )]);
        let classes = vec!["accent".to_string()];
        let default_styles = vec!["font-size:24px,font-weight:bold".to_string()];
        let edge_styles = vec!["font-size:12px,font-style:normal".to_string()];

        let style = flowchart_effective_edge_label_text_style(
            &base,
            &class_defs,
            &classes,
            &default_styles,
            &edge_styles,
        );

        assert_eq!(style.font_size, 12.0);
        assert_eq!(style.font_weight.as_deref(), Some("700"));
        assert_eq!(style.font_style.as_deref(), Some("normal"));
    }

    #[test]
    fn terminal_foreground_tracks_class_inline_and_edge_label_winners() {
        let base = TextStyle::default();
        let class_defs =
            IndexMap::from([("accent".to_string(), vec!["color:#0f172a".to_string()])]);
        let classes = vec!["accent".to_string()];
        let inline = vec!["color:#f43f5e".to_string()];
        let node = flowchart_effective_text_style_for_classes_with_provenance(
            &base,
            &class_defs,
            &classes,
            &inline,
        );
        let node_foreground = node.terminal_foreground().expect("node color winner");
        assert_eq!(node_foreground.value(), "#f43f5e");
        assert_eq!(
            node_foreground.provenance(),
            FlowchartTerminalForegroundProvenance::InlineStyle
        );

        let edge = flowchart_effective_edge_label_text_style_with_provenance(
            &base,
            &class_defs,
            &classes,
            &["color:#2563eb".to_string()],
            &["color:#16a34a".to_string()],
        );
        let edge_foreground = edge.terminal_foreground().expect("edge color winner");
        assert_eq!(edge_foreground.value(), "#16a34a");
        assert_eq!(
            edge_foreground.provenance(),
            FlowchartTerminalForegroundProvenance::EdgeLabelStyle
        );

        let important_classes = IndexMap::from([(
            "important".to_string(),
            vec!["color:#7c3aed !important".to_string()],
        )]);
        let important = flowchart_effective_text_style_for_classes_with_provenance(
            &base,
            &important_classes,
            &["important".to_string()],
            &["color:#f97316".to_string()],
        );
        let important_foreground = important
            .terminal_foreground()
            .expect("important class color winner");
        assert_eq!(important_foreground.value(), "#7c3aed");
        assert_eq!(
            important_foreground.provenance(),
            FlowchartTerminalForegroundProvenance::AssignedClass
        );
    }

    #[test]
    fn text_style_resolution_keeps_important_typography_ahead_of_later_normal_declarations() {
        let base = TextStyle::default();
        let class_defs = IndexMap::from([(
            "strong".to_string(),
            vec!["font-size:30px !important,font-family:Excalifont !important".to_string()],
        )]);
        let resolution = flowchart_effective_text_style_for_classes_with_provenance(
            &base,
            &class_defs,
            &["strong".to_string()],
            &["font-size:10px,font-family:Arial".to_string()],
        );

        assert_eq!(resolution.font_size, 30.0);
        assert_eq!(resolution.font_family.as_deref(), Some("Excalifont"));
    }

    #[test]
    fn text_style_resolution_applies_source_size_when_family_matches_the_base() {
        let base = TextStyle {
            font_family: Some("Excalifont".to_string()),
            ..TextStyle::default()
        };
        let class_defs = IndexMap::from([(
            "accent".to_string(),
            vec!["font-family:Excalifont,font-size:18px".to_string()],
        )]);
        let classes = vec!["accent".to_string()];

        let resolution = flowchart_effective_text_style_for_classes_with_provenance(
            &base,
            &class_defs,
            &classes,
            &[],
        );

        assert_eq!(resolution.font_family.as_deref(), Some("Excalifont"));
        assert_eq!(resolution.font_size, 18.0);
    }

    #[test]
    fn text_style_resolution_uses_source_spelled_label_property_identity() {
        let base = TextStyle {
            font_size: 26.0,
            ..TextStyle::default()
        };
        let class_defs = IndexMap::from([(
            "accent".to_string(),
            vec!["FONT-SIZE:22px,Font-Family:Xiaolai SC".to_string()],
        )]);
        let classes = vec!["accent".to_string()];

        let resolution = flowchart_effective_text_style_for_classes_with_provenance(
            &base,
            &class_defs,
            &classes,
            &[],
        );

        assert_eq!(resolution.font_size, 26.0);
        assert_eq!(resolution.font_family, None);
    }

    #[test]
    fn text_style_resolution_uses_the_semantic_value_before_important() {
        let base = TextStyle::default();
        let class_defs = IndexMap::from([(
            "accent".to_string(),
            vec!["font-family:\"Xiaolai SC\" !important,font-weight:bolder !important".to_string()],
        )]);
        let classes = vec!["accent".to_string()];

        let resolution = flowchart_effective_text_style_for_classes_with_provenance(
            &base,
            &class_defs,
            &classes,
            &[],
        );

        assert_eq!(resolution.font_family.as_deref(), Some("\"Xiaolai SC\""));
        assert_eq!(resolution.font_weight.as_deref(), Some("700"));
    }

    #[test]
    fn text_style_resolution_resolves_winners_against_the_parent() {
        let base = TextStyle {
            font_weight: Some("700".to_owned()),
            ..TextStyle::default()
        };
        for (declarations, expected_size, expected_weight) in [
            ("font-size:2em,font-size:150%", 24.0, "700"),
            ("font-size:32px,font-size:inherit", 16.0, "700"),
            (
                "font-size:32px,font-size:unset !important,font-size:48px",
                16.0,
                "700",
            ),
            (
                "font-size:24px,font-size:invalid !important,font-size:30px",
                16.0,
                "700",
            ),
            ("font-weight:lighter,font-weight:lighter", 16.0, "400"),
            ("font-weight:900,font-weight:invalid", 16.0, "700"),
        ] {
            let style = flowchart_effective_text_style_for_classes(
                &base,
                &IndexMap::new(),
                &[],
                &[declarations.to_owned()],
            );
            assert_eq!(style.font_size, expected_size, "{declarations}");
            assert_eq!(
                style.font_weight.as_deref(),
                Some(expected_weight),
                "{declarations}"
            );
        }
    }
}
