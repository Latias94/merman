use merman_model::families::class::{ClassDiagram, ClassMember, ClassNode};
use merman_model::text::{GenericTypesPlan, is_ecmascript_whitespace};
use merman_render_core::mermaid_style::{
    CssCascadedValue, CssDeclarationWinner, parse_style_declaration,
    visit_parsed_style_declarations,
};
use rustc_hash::FxHashMap;

/// Keeps generated type delimiters distinct from authored Markdown and HTML.
pub(super) fn class_generic_member_source(
    member: &ClassMember,
    angles: [&str; 2],
) -> Option<String> {
    fn signature(member: &ClassMember, mut append: impl FnMut(&mut String, &str)) -> String {
        let mut text = member.visibility.clone();
        append(&mut text, &member.id);
        if member.member_type == "method" {
            text.push('(');
            append(
                &mut text,
                member.parameters.trim_matches(is_ecmascript_whitespace),
            );
            text.push(')');
            if !member.return_type.is_empty() {
                text.push_str(" : ");
                append(&mut text, &member.return_type);
            }
        }
        text
    }

    if ![&member.id, &member.parameters, &member.return_type]
        .into_iter()
        .any(|part| part.contains('~'))
    {
        return None;
    }
    let mut closed = false;
    let canonical = signature(member, |text, part| {
        let plan = GenericTypesPlan::new(part);
        closed |= plan.has_closed_groups();
        plan.visit(|fragment| text.push_str(fragment));
    });
    if !closed {
        return None;
    }
    let trim = |text: String| text.trim_matches(is_ecmascript_whitespace).to_owned();
    let canonical = trim(canonical);
    // Typed callers may supply independent display text. Also recognize signatures saved
    // before the parser began retaining closed nested types.
    let display = member.display_text.trim_matches(is_ecmascript_whitespace);
    if canonical != display
        && trim(signature(member, |text, part| {
            GenericTypesPlan::visit_legacy(part, |fragment| text.push_str(fragment));
        })) != display
    {
        return None;
    }
    if angles == ["<", ">"] {
        return Some(canonical);
    }
    Some(trim(signature(member, |text, part| {
        GenericTypesPlan::new(part).visit_with_angles(angles, |fragment| text.push_str(fragment));
    })))
}

/// Source styles prepared once for each class. The renderer borrows shared defaults as needed.
#[derive(Debug)]
pub struct ClassNodeVisualPlan {
    nodes: FxHashMap<String, ClassNodeVisualBinding>,
}

impl ClassNodeVisualPlan {
    pub fn resolve(
        model: &ClassDiagram,
        work: &merman_render_core::resources::OperationWorkMeter,
    ) -> merman_render_core::Result<Self> {
        Self::resolve_with_css_cascade(model, work, false)
    }

    pub(super) fn resolve_with_css_cascade(
        model: &ClassDiagram,
        work: &merman_render_core::resources::OperationWorkMeter,
        css_cascade: bool,
    ) -> merman_render_core::Result<Self> {
        let mut nodes =
            FxHashMap::with_capacity_and_hasher(model.classes().len(), Default::default());
        for (id, node) in model.classes() {
            work.checkpoint(merman_model::OperationPhase::Layout)?;
            nodes.insert(
                id.to_owned(),
                ClassNodeVisualBinding::lower(node.node, css_cascade),
            );
        }
        Ok(Self { nodes })
    }

    pub(crate) fn node(&self, id: &str) -> &ClassNodeVisualBinding {
        self.nodes
            .get(id)
            .expect("prepared Class node visual binding")
    }

    #[doc(hidden)]
    #[cfg(feature = "layout-shoal")]
    pub fn node_stroke_outset(&self, id: &str, default_width: f64) -> f64 {
        use merman_render_core::mermaid_style::parse_css_absolute_length_px;

        let Some(binding) = self.nodes.get(id) else {
            // Notes and interface occurrences use their own paint and shapes.
            return 0.5;
        };
        binding
            .stroke_width_override
            .as_deref()
            .and_then(parse_css_absolute_length_px)
            .filter(|width| width.is_finite() && *width >= 0.0)
            .unwrap_or(default_width)
            / 2.0
    }
}

#[derive(Debug)]
pub(crate) struct ClassNodeVisualBinding {
    fill_override: Option<String>,
    stroke_override: Option<String>,
    stroke_width_override: Option<String>,
    stroke_dasharray_override: Option<String>,
    pub(crate) style: String,
    pub(crate) opacity_style: String,
    #[cfg(any(feature = "rough-svg", feature = "native-compact", test))]
    pub(crate) fill_opacity: Option<String>,
    pub(crate) rough_outline_style: String,
    pub(crate) svg_label_style: String,
}

impl ClassNodeVisualBinding {
    pub(crate) fn fill<'a>(&'a self, defaults: &'a super::ClassCssThemeBinding) -> &'a str {
        self.fill_override
            .as_deref()
            .unwrap_or(&defaults.node_default_fill)
    }

    pub(crate) fn stroke<'a>(&'a self, defaults: &'a super::ClassCssThemeBinding) -> &'a str {
        self.stroke_override
            .as_deref()
            .unwrap_or(&defaults.node_default_stroke)
    }

    pub(crate) fn stroke_width<'a>(&'a self, default: &'a str) -> &'a str {
        self.stroke_width_override.as_deref().unwrap_or(default)
    }

    pub(crate) fn has_fill_override(&self) -> bool {
        self.fill_override.is_some()
    }

    #[cfg(feature = "layout-shoal")]
    pub(crate) fn has_stroke_override(&self) -> bool {
        self.stroke_override.is_some()
    }

    pub(crate) fn guide_stroke<'a>(&'a self, guide: &'a str) -> &'a str {
        self.stroke_override.as_deref().unwrap_or(guide)
    }

    pub(crate) fn stroke_dasharray(&self) -> &str {
        self.stroke_dasharray_override.as_deref().unwrap_or("0 0")
    }

    fn lower(node: &ClassNode, css_cascade: bool) -> Self {
        let (source, color) = class_inline_styles(node, css_cascade);
        let mut rough_outline_style = String::new();
        visit_parsed_style_declarations(&source.style_attr, |declaration| {
            if declaration.property().starts_with("stroke") {
                push_declaration(
                    &mut rough_outline_style,
                    declaration.property_css(),
                    declaration.source_value(),
                );
            }
        });
        let svg_label_style = if css_cascade {
            svg_label_style(color)
        } else {
            source
                .svg_color
                .map_or_else(String::new, |color| format!("color:{color};fill:{color}"))
        };
        Self {
            fill_override: source.fill.map(str::to_owned),
            stroke_override: source.stroke.map(str::to_owned),
            stroke_width_override: source
                .stroke_width
                .map(|value| value.trim_end_matches("px").trim().to_owned()),
            stroke_dasharray_override: source.stroke_dasharray.map(str::to_owned),
            style: source.style_attr.trim().trim_end_matches(';').to_owned(),
            opacity_style: source.opacity_style,
            #[cfg(any(feature = "rough-svg", feature = "native-compact", test))]
            fill_opacity: source.fill_opacity.map(str::to_owned),
            rough_outline_style,
            svg_label_style,
        }
    }
}

fn push_declaration(css: &mut String, property: &str, value: &str) {
    if !css.is_empty() {
        css.push(';');
    }
    css.push_str(property);
    css.push(':');
    css.push_str(value);
}

fn push_winner(css: &mut String, property: &str, value: &str, winner: CssDeclarationWinner<'_>) {
    push_declaration(css, property, value);
    if winner.important() {
        css.push_str(" !important");
    }
}

fn svg_label_style(color: Option<CssDeclarationWinner<'_>>) -> String {
    let mut css = String::new();
    if let Some(color) = color {
        let (value, fill) = match color.value(true) {
            CssCascadedValue::Specified(value) => (value, value),
            CssCascadedValue::Initial => ("initial", "currentColor"),
            CssCascadedValue::Inherited => ("inherit", "currentColor"),
            CssCascadedValue::Unresolved if color.property_css().is_none() => {
                push_winner(&mut css, "all", color.raw_value(), color);
                return css;
            }
            CssCascadedValue::Unresolved => (color.raw_value(), "currentColor"),
        };
        push_winner(&mut css, "color", value, color);
        push_winner(&mut css, "fill", fill, color);
    }
    css
}

pub(super) struct ClassInlineStyles<'a> {
    pub style_attr: String,
    svg_color: Option<&'a str>,
    pub fill: Option<&'a str>,
    pub stroke: Option<&'a str>,
    pub stroke_width: Option<&'a str>,
    pub stroke_dasharray: Option<&'a str>,
    pub opacity_style: String,
    pub fill_opacity: Option<&'a str>,
}

impl<'a> ClassInlineStyles<'a> {
    pub(super) fn math_foreground(&self) -> Option<&'a str> {
        let color = self.svg_color?;
        let source = format!("color:{color}");
        let declaration = parse_style_declaration(&source);
        match declaration
            .as_ref()
            .and_then(|declaration| declaration.analysis().single_ident())
        {
            Some("initial") => Some("black"),
            // Rollbacks use the surrounding label ink in the renderer-owned color context.
            Some("inherit" | "unset" | "currentcolor" | "revert" | "revert-layer") => None,
            _ => Some(color),
        }
    }
}

pub(super) fn class_apply_inline_styles(
    node: &ClassNode,
    css_cascade: bool,
) -> ClassInlineStyles<'_> {
    class_inline_styles(node, css_cascade).0
}

fn class_inline_styles(
    node: &ClassNode,
    css_cascade: bool,
) -> (ClassInlineStyles<'_>, Option<CssDeclarationWinner<'_>>) {
    const PROPERTIES: [(&str, &str); 7] = [
        ("fill", "black"),
        ("stroke", "none"),
        ("stroke-width", "1"),
        ("stroke-dasharray", "none"),
        ("fill-opacity", "1"),
        ("stroke-opacity", "1"),
        ("color", "initial"),
    ];
    let mut style = ClassInlineStyles {
        style_attr: String::new(),
        svg_color: None,
        fill: None,
        stroke: None,
        stroke_width: None,
        stroke_dasharray: None,
        opacity_style: String::new(),
        fill_opacity: None,
    };
    let mut winners = [None; PROPERTIES.len()];
    let mut opacity = None;

    for raw in &node.styles {
        let Some(parsed) = parse_style_declaration(raw) else {
            continue;
        };
        if css_cascade {
            for ((property, _), winner) in PROPERTIES.into_iter().zip(&mut winners) {
                CssDeclarationWinner::observe(winner, property, &parsed);
            }
            CssDeclarationWinner::observe(&mut opacity, "opacity", &parsed);
        }
        if parsed.property() == "opacity" {
            if !css_cascade {
                push_declaration(&mut style.opacity_style, "opacity", parsed.source_value());
            }
            continue;
        }
        if css_cascade
            && parsed.property() == "all"
            && matches!(
                parsed.analysis().single_ident(),
                Some("initial" | "unset" | "inherit")
            )
        {
            // Reset the paint projected onto separate shapes without resetting their geometry.
            continue;
        }
        push_declaration(
            &mut style.style_attr,
            parsed.property_css(),
            parsed.source_value(),
        );
        if !css_cascade {
            match parsed.property() {
                "color" if style.svg_color.is_none() => style.svg_color = Some(parsed.value()),
                "fill" => style.fill = Some(parsed.value()),
                "stroke" => style.stroke = Some(parsed.value()),
                "stroke-width" => style.stroke_width = Some(parsed.value()),
                "stroke-dasharray" => style.stroke_dasharray = Some(parsed.value()),
                "fill-opacity" => style.fill_opacity = Some(parsed.value()),
                _ => {}
            }
        }
    }

    if !css_cascade {
        return (style, None);
    }
    let values = std::array::from_fn::<_, { PROPERTIES.len() }, _>(|index| {
        let winner = winners[index]?;
        let (property, initial) = PROPERTIES[index];
        let value = projected_value(winner, initial, true)?;
        if winner.property_css().is_none() {
            push_winner(&mut style.style_attr, property, value, winner);
        }
        Some(value)
    });
    [
        style.fill,
        style.stroke,
        style.stroke_width,
        style.stroke_dasharray,
        style.fill_opacity,
        _,
        style.svg_color,
    ] = values;
    if let Some(opacity) = opacity {
        let value = projected_value(opacity, "1", false).unwrap_or("inherit");
        // A winning reset to the default needs no declaration on the group.
        if value != "1" || opacity.important() {
            push_winner(&mut style.opacity_style, "opacity", value, opacity);
        }
    }
    (style, winners[6])
}

fn projected_value<'a>(
    winner: CssDeclarationWinner<'a>,
    initial: &'static str,
    inherits: bool,
) -> Option<&'a str> {
    match winner.value(inherits) {
        CssCascadedValue::Specified(value) => Some(value),
        CssCascadedValue::Initial => Some(initial),
        CssCascadedValue::Inherited => Some("inherit"),
        CssCascadedValue::Unresolved => winner.property_css().map(|_| winner.raw_value()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_model() -> ClassDiagram {
        let parsed = merman_core::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "classDiagram\nclass A\nclass B\n",
                merman_core::ParseOptions::default(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let merman_model::presentation::RenderSemanticModel::Class(model) = parsed.model() else {
            panic!("expected Class model");
        };
        model.clone()
    }

    #[test]
    fn long_shared_defaults_are_borrowed_without_node_payload_growth() {
        let model = fixture_model();
        for padding in [0, 1024, 4096] {
            let fill = format!("rgb({}1,2,3)", " ".repeat(padding));
            let stroke = format!("rgb({}4,5,6)", " ".repeat(padding));
            let config = crate::test_support::presentation_config(serde_json::json!({
                "themeVariables": {"mainBkg": fill, "nodeBorder": stroke}
            }));
            let typography = crate::class::ClassTextThemePlan::resolve(None, &config);
            let defaults = typography.css_binding();
            let meter = merman_render_core::resources::OperationWorkMeter::new(
                merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
            );
            let visual = ClassNodeVisualPlan::resolve(&model, &meter).unwrap();
            assert_eq!(defaults.node_default_fill, fill);
            assert_eq!(defaults.node_default_stroke, stroke);
            for binding in visual.nodes.values() {
                assert!(binding.fill_override.is_none());
                assert!(binding.stroke_override.is_none());
                assert!(binding.stroke_width_override.is_none());
                assert!(binding.stroke_dasharray_override.is_none());
                assert!(std::ptr::eq(
                    binding.fill(defaults),
                    defaults.node_default_fill.as_str(),
                ));
                assert!(std::ptr::eq(
                    binding.stroke(defaults),
                    defaults.node_default_stroke.as_str(),
                ));
            }
        }
    }

    #[test]
    fn explicit_source_values_equal_to_defaults_remain_owned() {
        let mut model = fixture_model().into_model();
        let config = merman_model::presentation::PresentationConfig::default();
        let typography = crate::class::ClassTextThemePlan::resolve(None, &config);
        let defaults = typography.css_binding();
        model.classes.get_mut("A").unwrap().styles = vec![
            format!("fill:{}", defaults.node_default_fill),
            format!("stroke:{}", defaults.node_default_stroke),
        ];
        let meter = merman_render_core::resources::OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let model = ClassDiagram::new(model, config.as_config());
        let visual = ClassNodeVisualPlan::resolve(&model, &meter).unwrap();
        let source = visual.node("A");
        let inherited = visual.node("B");
        assert_eq!(source.fill(defaults), inherited.fill(defaults));
        assert_eq!(source.stroke(defaults), inherited.stroke(defaults));
        assert_eq!(
            source.fill_override.as_deref(),
            Some(defaults.node_default_fill.as_str()),
        );
        assert_eq!(
            source.stroke_override.as_deref(),
            Some(defaults.node_default_stroke.as_str()),
        );
        assert!(inherited.fill_override.is_none());
        assert!(inherited.stroke_override.is_none());
    }

    #[test]
    fn visual_preparation_observes_cancellation() {
        let control = merman_model::OperationControl::new();
        let work = merman_render_core::resources::OperationWorkMeter::new_with_control(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        control.cancel();
        assert!(matches!(
            ClassNodeVisualPlan::resolve(&fixture_model(), &work),
            Err(merman_render_core::Error::Cancelled(_))
        ));
    }

    #[test]
    fn native_label_color_uses_later_declarations_at_equal_priority() {
        let mut node = fixture_model()
            .into_model()
            .classes
            .swap_remove("A")
            .unwrap();
        node.styles = ["color:red", "COLOR:blue", "color: !important"]
            .map(str::to_owned)
            .into();
        let classic = ClassNodeVisualBinding::lower(&node, false);
        let native = ClassNodeVisualBinding::lower(&node, true);
        assert_eq!(classic.svg_label_style, "color:red;fill:red");
        assert_eq!(native.svg_label_style, "color:blue;fill:blue");
        assert_eq!(
            class_apply_inline_styles(&node, true).svg_color,
            Some("blue")
        );

        node.styles = ["color:red !important", "all:initial", "color:blue"]
            .map(str::to_owned)
            .into();
        let native = ClassNodeVisualBinding::lower(&node, true);
        assert_eq!(
            native.svg_label_style,
            "color:red !important;fill:red !important"
        );
        assert_eq!(
            class_apply_inline_styles(&node, true).svg_color,
            Some("red")
        );
    }

    #[test]
    fn native_box_resets_keep_opacity_on_the_group_and_paint_on_the_shapes() {
        let mut node = fixture_model()
            .into_model()
            .classes
            .swap_remove("A")
            .unwrap();
        node.styles = [
            "fill:red !important",
            "stroke:blue",
            "opacity:.2",
            "fill-opacity:.5",
            "color:yellow",
            "all:initial !important",
            "stroke:green",
        ]
        .map(str::to_owned)
        .into();
        let native = ClassNodeVisualBinding::lower(&node, true);
        assert_eq!(native.fill_override.as_deref(), Some("black"));
        assert_eq!(native.stroke_override.as_deref(), Some("none"));
        assert_eq!(native.opacity_style, "opacity:1 !important");
        assert_eq!(native.fill_opacity.as_deref(), Some("1"));
        assert!(
            native
                .rough_outline_style
                .contains("stroke:none !important")
        );
        assert!(!native.style.contains(";opacity:"));
        assert_eq!(
            native.svg_label_style,
            "color:initial !important;fill:currentColor !important"
        );

        node.styles = ["fill:red", "opacity:.2", "all:unset", "color:blue"]
            .map(str::to_owned)
            .into();
        let native = ClassNodeVisualBinding::lower(&node, true);
        assert_eq!(native.fill_override.as_deref(), Some("inherit"));
        assert_eq!(native.stroke_override.as_deref(), Some("inherit"));
        assert_eq!(native.fill_opacity.as_deref(), Some("inherit"));
        assert!(native.opacity_style.is_empty());
        assert_eq!(native.svg_label_style, "color:blue;fill:blue");
    }

    #[test]
    fn authored_browser_tokens_remain_in_the_visual_binding() {
        let node: ClassNode = serde_json::from_value(serde_json::json!({
            "id": "A", "label": "A", "text": "A", "domId": "A",
            "styles": [
                "fill:var(--external) !important", "stroke-width:7px",
                "stroke-dasharray:4 2"
            ]
        }))
        .unwrap();
        let binding = ClassNodeVisualBinding::lower(&node, false);
        assert_eq!(binding.fill_override.as_deref(), Some("var(--external)"));
        assert_eq!(binding.stroke_width("1.3"), "7");
        assert_eq!(binding.stroke_dasharray(), "4 2");
        assert!(binding.style.contains("fill:var(--external) !important"));
    }
}
