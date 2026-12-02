use merman_model::{OperationPhase, families::railroad::RailroadDiagramModel};
use merman_render_core::{
    Error, Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg::{DiagramBounds, RootChrome, RootViewportContext, RootViewportSpec, RootedSvg},
    svg_css::{SvgId, escape_css_identifier},
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    text::TextMeasurer,
    xml::{escape_xml_display, is_xml_1_0_char},
};

use super::{
    PreparedRailroadRender, RailroadDiagramLayout, RailroadElementLayout, RailroadPathLayout,
    RailroadStyle, RailroadWork,
    layout::{
        RailroadOffset, RailroadRenderDefinition, RailroadRenderNode, check_finite,
        layout_render_definition, preflight_railroad_model, validate_style_geometry,
    },
};

/// Emits the complete Railroad SVG before shared canvas and terminal admission.
/// Builds rule definitions from the supplied model and uses the supplied layout for placement.
pub fn render_railroad_svg(
    layout: &RailroadDiagramLayout,
    model: &RailroadDiagramModel,
    style: &RailroadStyle,
    diagram_id: SvgId<'_>,
    root_viewport: &RootViewportContext<'_>,
    work_meter: &OperationWorkMeter,
    measurer: &dyn TextMeasurer,
) -> Result<RootedSvg> {
    render_svg(
        RailroadSvg {
            layout,
            style,
            acc_title: model.acc_title.as_deref(),
            acc_descr: model.acc_descr.as_deref(),
            definitions: Definitions::FromModel(model, measurer),
        },
        diagram_id,
        root_viewport,
        work_meter,
    )
}

/// Emits the paired artifact without visiting the semantic model or remeasuring text.
pub fn render_prepared_railroad_svg(
    prepared: &PreparedRailroadRender,
    diagram_id: SvgId<'_>,
    root_viewport: &RootViewportContext<'_>,
    work_meter: &OperationWorkMeter,
) -> Result<RootedSvg> {
    render_svg(
        RailroadSvg {
            layout: &prepared.layout,
            style: &prepared.style,
            acc_title: prepared.acc_title.as_deref(),
            acc_descr: prepared.acc_descr.as_deref(),
            definitions: Definitions::Prepared(&prepared.definitions),
        },
        diagram_id,
        root_viewport,
        work_meter,
    )
}

enum Definitions<'a> {
    FromModel(&'a RailroadDiagramModel, &'a dyn TextMeasurer),
    Prepared(&'a [RailroadRenderDefinition]),
}

struct RailroadSvg<'a> {
    layout: &'a RailroadDiagramLayout,
    style: &'a RailroadStyle,
    acc_title: Option<&'a str>,
    acc_descr: Option<&'a str>,
    definitions: Definitions<'a>,
}

fn render_svg(
    mut input: RailroadSvg<'_>,
    diagram_id: SvgId<'_>,
    root_viewport: &RootViewportContext<'_>,
    work_meter: &OperationWorkMeter,
) -> Result<RootedSvg> {
    let work = RailroadWork {
        meter: work_meter,
        measurer: match input.definitions {
            Definitions::FromModel(_, measurer) => Some(measurer),
            Definitions::Prepared(_) => None,
        },
        phase: OperationPhase::Emit,
    };
    if let Definitions::FromModel(model, _) = input.definitions {
        preflight_railroad_model(model, &work)?;
    } else {
        work.charge(0)?;
    }
    validate_style_geometry(input.style)?;
    let layout = input.layout;
    check_finite([layout.width, layout.height])?;
    input.acc_title = input.acc_title.filter(|value| !value.is_empty());
    input.acc_descr = input.acc_descr.filter(|value| !value.is_empty());
    let aria_labelledby = input.acc_title.map(|_| format!("chart-title-{diagram_id}"));
    let aria_describedby = input.acc_descr.map(|_| format!("chart-desc-{diagram_id}"));
    let root_bounds = DiagramBounds::from_view_box(0.0, 0.0, layout.width, layout.height);
    let root_spec = RootViewportSpec::mermaid(root_bounds, layout.use_max_width);
    let mut out = BoundedSvgOutput::new(work_meter);
    let mut root_chrome = RootChrome::new(diagram_id, &layout.diagram_type);
    root_chrome.class = Some("railroad-diagram");
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom.trailing_newline = false;
    let root_document = root_viewport.write_open(&mut out, root_spec, root_chrome)?;

    write_svg_contents(&mut out, &input, &work, diagram_id)?;
    out.push_str("</svg>\n");
    root_document.complete(out.finish()?)
}

fn write_svg_contents(
    out: &mut impl SvgOutput,
    input: &RailroadSvg<'_>,
    work: &RailroadWork<'_>,
    diagram_id: SvgId<'_>,
) -> Result<()> {
    if let Some(title) = input.acc_title {
        let _ = write!(
            out,
            r#"<title id="chart-title-{diagram_id}">{}</title>"#,
            escape_xml_display(title)
        );
        out.checkpoint()?;
    }
    if let Some(descr) = input.acc_descr {
        let _ = write!(
            out,
            r#"<desc id="chart-desc-{diagram_id}">{}</desc>"#,
            escape_xml_display(descr)
        );
        out.checkpoint()?;
    }
    out.push_str("<style>");
    out.checkpoint()?;
    write_railroad_css(
        &mut XmlTextOutput::new(out),
        input.style,
        diagram_id.semantic_str(),
    )?;
    out.checkpoint()?;
    out.push_str("</style>");
    out.checkpoint()?;
    out.push_str("<g/>");
    out.checkpoint()?;

    for (rule_index, rule) in input.layout.rules.iter().enumerate() {
        work.charge(1)?;
        check_finite([
            rule.x,
            rule.y,
            rule.width,
            rule.height,
            rule.baseline_y,
            rule.name_width,
            rule.definition_x,
            rule.start_marker_x,
            rule.end_marker_x,
            rule.marker_radius,
        ])?;
        let rebuilt;
        let (name, definition) =
            match input.definitions {
                Definitions::FromModel(model, _) => {
                    let model_rule = model.rules.get(rule_index).ok_or_else(|| {
                        Error::InvalidModel {
                            message: format!(
                                "railroad layout contains rule {} without a matching semantic rule",
                                rule.name
                            ),
                        }
                    })?;
                    rebuilt = layout_render_definition(&model_rule.definition, input.style, work)?;
                    (&model_rule.name, &rebuilt)
                }
                Definitions::Prepared(definitions) => (&rule.name, &definitions[rule_index]),
            };
        let definition_y = rule.baseline_y - definition.up;
        let rule_offset = RailroadOffset::default().translated((rule.x, rule.y))?;
        let definition_offset = rule_offset.translated((rule.definition_x, definition_y))?;
        let _ = write!(
            out,
            r#"<g class="railroad-rule" transform="translate({}, {})">"#,
            fmt(rule.x),
            fmt(rule.y)
        );
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"<g transform="translate({}, {})">"#,
            fmt(rule.definition_x),
            fmt(definition_y)
        );
        out.checkpoint()?;
        push_render_node(
            out,
            &definition.node,
            definition_offset,
            input.style.terminal_radius,
            work,
        )?;
        out.push_str("</g>");
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"<g class="railroad-rule-name-group"><text class="railroad-rule-name" x="0" y="{}">{} =</text></g>"#,
            fmt(rule.baseline_y),
            escape_xml_display(name)
        );
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"<g class="railroad-start"><circle cx="{}" cy="{}" r="{}"></circle></g><g class="railroad-end"><circle cx="{}" cy="{}" r="{}"></circle></g>"#,
            fmt(rule.start_marker_x),
            fmt(rule.baseline_y),
            fmt(rule.marker_radius),
            fmt(rule.end_marker_x),
            fmt(rule.baseline_y),
            fmt(rule.marker_radius)
        );
        out.checkpoint()?;
        for path in rule.paths.iter().rev().take(2).rev() {
            work.charge(1)?;
            rule_offset.translated((path.x, path.y))?;
            push_path(out, path)?;
        }
        out.push_str("</g>");
        out.checkpoint()?;
    }
    Ok(())
}

fn push_render_node(
    out: &mut impl SvgOutput,
    node: &RailroadRenderNode,
    offset: RailroadOffset,
    terminal_radius: f64,
    work: &RailroadWork<'_>,
) -> Result<()> {
    let mut stack = vec![(std::slice::from_ref(node).iter(), offset)];
    while let Some((children, offset)) = stack.last_mut() {
        let Some(node) = children.next() else {
            stack.pop();
            if !stack.is_empty() {
                out.push_str("</g>");
                out.checkpoint()?;
            }
            continue;
        };
        work.charge(1)?;
        match node {
            RailroadRenderNode::Group {
                class,
                transform,
                children,
            } => {
                let offset = offset.translated(transform.unwrap_or_default())?;
                let _ = write!(out, r#"<g class="{}""#, SvgAttribute(class));
                push_optional_transform(out, *transform);
                out.push('>');
                out.checkpoint()?;
                stack.push((children.iter(), offset));
            }
            RailroadRenderNode::Element { layout, transform } => {
                offset.translated(transform.unwrap_or_default())?;
                push_element(out, layout, *transform, terminal_radius)?;
            }
            RailroadRenderNode::Path(path) => {
                offset.translated((path.x, path.y))?;
                push_path(out, path)?;
            }
        }
    }
    Ok(())
}

fn push_optional_transform(out: &mut impl SvgOutput, transform: Option<(f64, f64)>) {
    if let Some((x, y)) = transform {
        let _ = write!(out, r#" transform="translate({}, {})""#, fmt(x), fmt(y));
    }
}

fn push_path(out: &mut impl SvgOutput, path: &RailroadPathLayout) -> Result<()> {
    out.push_str(r#"<path class="railroad-line""#);
    if path.x != 0.0 || path.y != 0.0 {
        let _ = write!(
            out,
            r#" transform="translate({}, {})""#,
            fmt(path.x),
            fmt(path.y)
        );
    }
    let _ = write!(out, r#" d="{}"></path>"#, SvgAttribute(&path.d));
    out.checkpoint()
}

fn push_element(
    out: &mut impl SvgOutput,
    element: &RailroadElementLayout,
    transform: Option<(f64, f64)>,
    terminal_radius: f64,
) -> Result<()> {
    let class = match element.kind.as_str() {
        "terminal" => "railroad-terminal",
        "nonterminal" => "railroad-nonterminal",
        "special" => "railroad-special",
        "repeat-count" => "railroad-special railroad-repeat-count",
        _ => "railroad-group",
    };
    let _ = write!(out, r#"<g class="{}""#, class);
    push_optional_transform(out, transform);
    out.push('>');
    match element.kind.as_str() {
        "terminal" => {
            let _ = write!(
                out,
                r#"<rect x="0" y="0" width="{}" height="{}" rx="{radius}" ry="{radius}"></rect>"#,
                fmt(element.width),
                fmt(element.height),
                radius = fmt(terminal_radius),
            );
        }
        "repeat-count" => {}
        _ => {
            let _ = write!(
                out,
                r#"<rect x="0" y="0" width="{}" height="{}"></rect>"#,
                fmt(element.width),
                fmt(element.height)
            );
        }
    }
    let _ = write!(
        out,
        r#"<text x="{}" y="{}">{}</text></g>"#,
        fmt(element.text_x),
        fmt(element.text_y),
        escape_xml_display(&element.label)
    );
    out.checkpoint()
}

fn write_railroad_css_scope(out: &mut impl SvgOutput, diagram_id_css: &str) -> Result<()> {
    out.push('#');
    out.push_str(diagram_id_css);
    out.checkpoint()
}

fn write_railroad_css(
    out: &mut impl SvgOutput,
    style: &RailroadStyle,
    diagram_id: &str,
) -> Result<()> {
    let diagram_id_css = escape_css_identifier(diagram_id);
    let font_size_css = fmt(style.font_size).to_string();
    let title_weight = style.rule_name_weight().map(|weight| weight.to_string());

    let _ = write!(
        out,
        "#{diagram_id_css}.railroad-diagram{{font-family:{};font-size:{}px;}}",
        style.font_family, font_size_css
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-terminal rect{{fill:{};stroke:{};stroke-width:{}px;}}",
        style.terminal_fill,
        style.terminal_stroke,
        fmt(style.stroke_width)
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-terminal text{{fill:{};font-family:{};font-size:{}px;text-anchor:middle;dominant-baseline:middle;}}",
        style.terminal_text_color,
        style.terminal_font_family(),
        font_size_css
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-nonterminal rect{{fill:{};stroke:{};stroke-width:{}px;}}",
        style.non_terminal_fill,
        style.non_terminal_stroke,
        fmt(style.stroke_width)
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-nonterminal text{{fill:{};font-family:{};font-size:{}px;text-anchor:middle;dominant-baseline:middle;}}",
        style.non_terminal_text_color, style.font_family, font_size_css
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-line{{stroke:{};stroke-width:{}px;fill:none;}}",
        style.line_color,
        fmt(style.connector_width.unwrap_or(style.stroke_width))
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    out.push_str(" .railroad-start circle,");
    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(out, " .railroad-end circle{{fill:{};}}", style.marker_fill);
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-comment ellipse{{fill:{};stroke:{};stroke-width:{}px;}}",
        style.comment_fill,
        style.comment_stroke,
        fmt(style.stroke_width)
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-comment text{{fill:{};font-style:italic;font-family:{};font-size:{}px;text-anchor:middle;dominant-baseline:middle;}}",
        style.comment_text_color, style.font_family, font_size_css
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-special rect{{fill:{};stroke:{};stroke-width:{}px;stroke-dasharray:5,3;}}",
        style.special_fill,
        style.special_stroke,
        fmt(style.stroke_width)
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-special text{{fill:{};font-family:{};font-size:{}px;text-anchor:middle;dominant-baseline:middle;}}",
        style.non_terminal_text_color, style.font_family, font_size_css
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    let _ = write!(
        out,
        " .railroad-rule-name{{font-weight:{};fill:{};font-family:{};font-size:{}px;}}",
        title_weight.as_deref().unwrap_or("bold"),
        style.rule_name_color,
        style.rule_name_font_family(),
        font_size_css
    );
    out.checkpoint()?;

    write_railroad_css_scope(out, &diagram_id_css)?;
    out.push_str(" .railroad-group{}");
    out.checkpoint()?;

    // Observe cancellation here even when the writes did not reach the sink's work interval.
    out.observe_operation()
}

struct SvgAttribute<'a>(&'a str);

impl std::fmt::Display for SvgAttribute<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut start = 0;
        for (index, ch) in self.0.char_indices() {
            let replacement = match ch {
                '\n' => "&#10;",
                '\r' => "&#13;",
                '\t' => "&#9;",
                '&' => "&amp;",
                '<' => "&lt;",
                '"' => "&quot;",
                '\'' => "&#39;",
                _ if !is_xml_1_0_char(ch) => "",
                _ => continue,
            };
            if start < index {
                formatter.write_str(&self.0[start..index])?;
            }
            formatter.write_str(replacement)?;
            start = index + ch.len_utf8();
        }
        if start < self.0.len() {
            formatter.write_str(&self.0[start..])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use merman_model::{
        MAX_DIAGRAM_NESTING_DEPTH, MermaidConfig, OperationControl, SourceSpan,
        families::railroad::{RailroadAstNode, RailroadRepeatBound, RailroadRuleModel},
        family::DiagramFamilyId,
        presentation::PresentationConfig,
        resources::InputResourcePolicy,
    };
    use merman_render_core::{
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::{TextMetrics, TextStyle},
    };

    use super::*;
    use crate::railroad::{
        prepare_railroad_diagram, prepare_railroad_diagram_with_work_meter,
        prepare_railroad_render_with_work_meter, style::railroad_style,
    };

    #[derive(Default)]
    struct RailroadBBoxMeasurer {
        calls: RefCell<Vec<(&'static str, String)>>,
    }

    impl TextMeasurer for RailroadBBoxMeasurer {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            panic!("Railroad must request the raw SVG bbox probes");
        }

        fn measure_svg_raw_text_bbox_width_px(&self, text: &str, _style: &TextStyle) -> f64 {
            self.calls.borrow_mut().push(("width", text.to_owned()));
            match text {
                "other" => 31.25,
                "? anything ?" => 62.75,
                _ => 40.0,
            }
        }

        fn measure_svg_raw_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
            self.calls.borrow_mut().push(("height", text.to_owned()));
            style.font_size * 1.1
        }
    }

    fn terminal(value: &str) -> RailroadAstNode {
        RailroadAstNode::Terminal {
            value: value.to_owned(),
            span: SourceSpan::new(0, 0),
            selection: SourceSpan::new(0, 0),
        }
    }

    fn model_with_definition(definition: RailroadAstNode) -> RailroadDiagramModel {
        RailroadDiagramModel {
            acc_title: None,
            acc_descr: None,
            title: None,
            rules: vec![RailroadRuleModel {
                name: "expr".to_owned(),
                definition,
            }],
        }
    }

    fn mixed_definition(depth: usize) -> RailroadAstNode {
        let span = SourceSpan::new(0, 0);
        (0..depth).fold(terminal("base"), |inner, level| match level % 5 {
            0 => RailroadAstNode::Optional {
                element: Box::new(inner),
                span,
            },
            1 => RailroadAstNode::Choice {
                alternatives: vec![terminal("other"), inner],
                span,
            },
            2 | 3 => RailroadAstNode::Repetition {
                element: Box::new(inner),
                min: if level % 5 == 2 {
                    RailroadRepeatBound::ONE
                } else {
                    RailroadRepeatBound::ZERO
                },
                max: RailroadRepeatBound::INFINITY,
                separator: None,
                span,
            },
            _ => RailroadAstNode::Sequence {
                elements: vec![terminal("tail"), inner],
                span,
            },
        })
    }

    #[test]
    fn railroad_nested_svg_matches_prepared_layout_baseline() {
        use sha2::{Digest, Sha256};

        let model = model_with_definition(mixed_definition(125));
        let config = PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(serde_json::json!({
                "themeVariables": { "fontSize": 20 },
                "railroad": { "arcRadius": 6.25, "verticalSeparation": 0.125 }
            })),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        let measurer = RailroadBBoxMeasurer::default();
        let (layout, style) =
            prepare_railroad_diagram(&model, "railroad", &config, None, &measurer).unwrap();
        let id = SvgId::new("railroad-nested").unwrap();
        let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let svg =
            render_railroad_svg(&layout, &model, &style, id, &viewport, &meter, &measurer).unwrap();
        assert_eq!(
            (
                format!("{:02x?}", Sha256::digest(svg.as_str()).as_slice()),
                format!("{:02x?}", Sha256::digest(serde_json::to_vec(&layout).unwrap()).as_slice()),
            ),
            (
                "[32, c5, 55, 66, a4, 90, 21, 1e, b9, f4, d8, b9, c9, 3c, 52, 1b, 4f, fb, 54, 8a, 68, 8a, 37, e4, a8, 96, dc, dd, 98, 9a, b4, 53]".to_owned(),
                "[e9, ad, 8f, a3, 6a, 6b, 1d, a9, e6, 2a, 48, e8, 25, 3a, 8a, 45, d3, de, b5, fb, bf, c6, e3, 99, 4d, 3e, 8c, af, d6, e6, 82, eb]".to_owned(),
            )
        );
    }

    fn optional_chain(depth: usize, inner: RailroadAstNode) -> RailroadAstNode {
        (0..depth).fold(inner, |inner, _| RailroadAstNode::Optional {
            element: Box::new(inner),
            span: SourceSpan::new(0, 0),
        })
    }

    #[test]
    fn railroad_layout_remains_constructible_with_a_struct_literal() {
        let layout = RailroadDiagramLayout {
            bounds: None,
            diagram_type: "railroad".to_owned(),
            width: 200.0,
            height: 100.0,
            use_max_width: true,
            rules: Vec::new(),
        };
        let encoded = serde_json::to_value(layout).unwrap();
        assert_eq!(encoded.as_object().unwrap().len(), 6);
    }

    #[test]
    fn railroad_standalone_render_uses_current_model_and_paired_render_reuses_measurement() {
        let mut model = model_with_definition(terminal("A"));
        let measurer = RailroadBBoxMeasurer::default();
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let prepared = prepare_railroad_render_with_work_meter(
            &model,
            "railroad",
            &PresentationConfig::empty_object(),
            None,
            &measurer,
            &meter,
        )
        .unwrap();
        assert_eq!(measurer.calls.take().len(), 4);
        model.rules[0].definition = terminal("B");
        let id = SvgId::new("current-model").unwrap();
        let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id);
        let paired_svg = render_prepared_railroad_svg(&prepared, id, &viewport, &meter).unwrap();
        assert!(measurer.calls.borrow().is_empty());
        let standalone_svg = render_railroad_svg(
            prepared.layout(),
            &model,
            prepared.style(),
            id,
            &viewport,
            &meter,
            &measurer,
        )
        .unwrap();
        assert!(paired_svg.as_str().contains(">A</text>"));
        assert!(standalone_svg.as_str().contains(">B</text>"));
        assert!(!standalone_svg.as_str().contains(">A</text>"));
        assert_eq!(
            measurer.calls.into_inner(),
            [("width", "B".into()), ("height", "B".into())]
        );
    }

    #[test]
    fn railroad_rejects_non_finite_geometry_in_preparation_and_standalone_svg() {
        let model = model_with_definition(terminal("A"));
        let measurer = RailroadBBoxMeasurer::default();
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let config = PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(serde_json::json!({"railroad": {"padding": 1e308}})),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        assert!(matches!(
            prepare_railroad_diagram(&model, "railroad", &config, None, &measurer),
            Err(Error::InvalidModel { .. })
        ));
        assert!(matches!(
            prepare_railroad_render_with_work_meter(
                &model, "railroad", &config, None, &measurer, &meter
            ),
            Err(Error::InvalidModel { .. })
        ));

        let (mut layout, style) = prepare_railroad_diagram(
            &model,
            "railroad",
            &PresentationConfig::empty_object(),
            None,
            &measurer,
        )
        .unwrap();
        let id = SvgId::new("finite").unwrap();
        let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id);
        let oversized_style = railroad_style(config.as_value());
        assert!(matches!(
            render_railroad_svg(
                &layout,
                &model,
                &oversized_style,
                id,
                &viewport,
                &meter,
                &measurer
            ),
            Err(Error::InvalidModel { .. })
        ));
        layout.width = f64::INFINITY;
        assert!(matches!(
            render_railroad_svg(&layout, &model, &style, id, &viewport, &meter, &measurer),
            Err(Error::InvalidModel { .. })
        ));
    }

    #[test]
    fn railroad_typed_entries_reject_overdepth_before_measurement() {
        let config = PresentationConfig::empty_object();
        let measurer = RailroadBBoxMeasurer::default();
        let (prepared, style) = prepare_railroad_diagram(
            &model_with_definition(terminal("valid")),
            "railroad",
            &config,
            None,
            &measurer,
        )
        .unwrap();
        measurer.calls.take();
        let id = SvgId::new("depth").unwrap();
        let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let separator = RailroadAstNode::Repetition {
            element: Box::new(terminal("item")),
            separator: Some(Box::new(optional_chain(500, terminal("separator")))),
            min: RailroadRepeatBound::ZERO,
            max: RailroadRepeatBound::INFINITY,
            span: SourceSpan::new(0, 0),
        };
        for definition in [
            optional_chain(MAX_DIAGRAM_NESTING_DEPTH + 1, terminal("leaf")),
            optional_chain(500, terminal("leaf")),
            mixed_definition(2000),
            optional_chain(5000, terminal("leaf")),
            separator,
        ] {
            let model = model_with_definition(definition);
            let default_result =
                prepare_railroad_diagram(&model, "railroad", &config, None, &measurer);
            let controlled_result = prepare_railroad_diagram_with_work_meter(
                &model, "railroad", &config, None, &measurer, &meter,
            );
            let prepared_svg =
                render_railroad_svg(&prepared, &model, &style, id, &viewport, &meter, &measurer);
            let paired = prepare_railroad_render_with_work_meter(
                &model, "railroad", &config, None, &measurer, &meter,
            );
            drop(model);
            for error in [
                default_result.err(),
                controlled_result.err(),
                prepared_svg.err(),
                paired.err(),
            ] {
                assert!(
                    matches!(error, Some(Error::InvalidModel { message }) if message.contains("expression depth"))
                );
            }
            assert!(measurer.calls.borrow().is_empty());
        }
    }

    #[test]
    fn railroad_nested_wide_layout_charges_linear_work() {
        let config = PresentationConfig::empty_object();
        let measurer = RailroadBBoxMeasurer::default();
        let width = 1200;
        let depth = MAX_DIAGRAM_NESTING_DEPTH - 1;
        let model = model_with_definition(optional_chain(
            depth,
            RailroadAstNode::Sequence {
                elements: (0..width).map(|_| terminal("leaf")).collect(),
                span: SourceSpan::new(0, 0),
            },
        ));
        let expected = 7 * width + 9 * depth + 4;
        for ceiling in [width, expected - 1, expected] {
            measurer.calls.take();
            let policy = RenderResourcePolicy::default()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, ceiling)
                .unwrap();
            let meter = OperationWorkMeter::new(policy);
            let result = prepare_railroad_render_with_work_meter(
                &model, "railroad", &config, None, &measurer, &meter,
            );
            if ceiling == expected {
                let prepared = result.unwrap();
                let layout = prepared.layout();
                assert_eq!(meter.used(), expected);
                assert_eq!(layout.rules[0].elements.len(), width);
                assert_eq!(layout.rules[0].paths.len(), width + 3 * depth + 1);
                assert_eq!(measurer.calls.take().len(), 2 * (width + 1));

                let id = SvgId::new("wide-nested").unwrap();
                let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id);
                let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
                let _ = render_prepared_railroad_svg(&prepared, id, &viewport, &meter).unwrap();
                assert_eq!(meter.used(), 2 * width + 4 * depth + 3);
                assert!(measurer.calls.borrow().is_empty());
            } else {
                assert!(
                    matches!(result, Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units")
                );
                if ceiling == width {
                    assert!(measurer.calls.borrow().is_empty());
                }
            }
        }
    }

    #[test]
    fn railroad_layout_observes_cancellation_between_nodes() {
        struct CancellingMeasurer<'a>(&'a OperationControl);

        impl TextMeasurer for CancellingMeasurer<'_> {
            fn measure(&self, text: &str, _: &TextStyle) -> TextMetrics {
                match text {
                    "expr =" => {}
                    "tail" => self.0.cancel(),
                    _ => panic!("another node was measured after cancellation"),
                }
                TextMetrics {
                    width: 10.0,
                    height: 10.0,
                    line_count: 1,
                }
            }
        }

        let model = model_with_definition(mixed_definition(125));
        let control = OperationControl::new();
        let meter =
            OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control.clone());
        let result = prepare_railroad_diagram_with_work_meter(
            &model,
            "railroad",
            &PresentationConfig::empty_object(),
            None,
            &CancellingMeasurer(&control),
            &meter,
        );
        assert!(
            matches!(result, Err(Error::Cancelled(error)) if error.phase == OperationPhase::Layout)
        );
    }

    #[test]
    fn railroad_variants_measure_raw_svg_bbox_once_when_prepared() {
        let span = SourceSpan::new(0, 0);
        let model = RailroadDiagramModel {
            acc_title: Some("Grammar & tokens".to_owned()),
            acc_descr: Some("Terms < expressions".to_owned()),
            title: None,
            rules: vec![RailroadRuleModel {
                name: "expr".to_owned(),
                definition: RailroadAstNode::Choice {
                    alternatives: vec![
                        RailroadAstNode::NonTerminal {
                            name: "other".to_owned(),
                            span,
                            selection: span,
                        },
                        RailroadAstNode::Special {
                            text: "anything".to_owned(),
                            span,
                            selection: span,
                        },
                    ],
                    span,
                },
            }],
        };
        let config = PresentationConfig::empty_object();
        let id = SvgId::new("railroad-bbox").unwrap();
        let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id);
        let definition_calls = [
            ("width", "other"),
            ("height", "other"),
            ("width", "? anything ?"),
            ("height", "? anything ?"),
        ];
        let mut layout_calls = vec![("width", "expr ="), ("height", "expr =")];
        layout_calls.extend(definition_calls);

        for diagram_type in ["railroad", "railroadEbnf", "railroadAbnf", "railroadPeg"] {
            let measurer = RailroadBBoxMeasurer::default();
            let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
            let prepared = prepare_railroad_render_with_work_meter(
                &model,
                diagram_type,
                &config,
                None,
                &measurer,
                &meter,
            )
            .unwrap();
            let layout = prepared.layout();
            let elements = &layout.rules[0].elements;
            let other = elements
                .iter()
                .find(|element| element.label == "other")
                .unwrap();
            let special = elements
                .iter()
                .find(|element| element.label == "? anything ?")
                .unwrap();
            assert_eq!(layout.diagram_type, diagram_type);
            assert_eq!(other.width, 31.25 + 20.0, "{diagram_type}");
            assert_eq!(special.width, 62.75 + 20.0, "{diagram_type}");
            assert_eq!(other.height, 14.0 * 1.1 + 20.0, "{diagram_type}");
            assert_eq!(special.height, other.height, "{diagram_type}");
            let calls = measurer.calls.take();
            assert_eq!(
                calls
                    .iter()
                    .map(|(op, text)| (*op, text.as_str()))
                    .collect::<Vec<_>>(),
                layout_calls
            );

            let meter =
                OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
            let svg = render_prepared_railroad_svg(&prepared, id, &viewport, &meter).unwrap();
            assert!(measurer.calls.take().is_empty());
            let restored = serde_json::from_value(serde_json::to_value(layout).unwrap()).unwrap();
            let rebuilt_svg = render_railroad_svg(
                &restored,
                &model,
                prepared.style(),
                id,
                &viewport,
                &meter,
                &measurer,
            )
            .unwrap();
            assert_eq!(svg.as_str(), rebuilt_svg.as_str());
            let calls = measurer.calls.into_inner();
            assert_eq!(
                calls
                    .iter()
                    .map(|(op, text)| (*op, text.as_str()))
                    .collect::<Vec<_>>(),
                definition_calls
            );
            assert!(svg.as_str().ends_with("</svg>\n"));
            let document = roxmltree::Document::parse(svg.as_str()).unwrap();
            let root = document.root_element();
            assert_eq!(root.attribute("aria-roledescription"), Some(diagram_type));
            assert_eq!(
                root.attribute("aria-labelledby"),
                Some("chart-title-railroad-bbox")
            );
            assert_eq!(
                root.attribute("aria-describedby"),
                Some("chart-desc-railroad-bbox")
            );
            let mut contents = root.children().filter(roxmltree::Node::is_element);
            assert_eq!(
                contents.next().and_then(|node| node.text()),
                Some("Grammar & tokens")
            );
            assert_eq!(
                contents.next().and_then(|node| node.text()),
                Some("Terms < expressions")
            );
        }
    }

    #[test]
    fn root_font_rule_matches_mermaid_namespacing() {
        let style = railroad_style(&serde_json::json!({}));
        let mut css = String::new();
        write_railroad_css(&mut css, &style, "railroad.fixture").expect("write Railroad CSS");

        assert!(css.starts_with("#railroad\\.fixture.railroad-diagram{"));
        assert!(!css.starts_with("#railroad\\.fixture .railroad-diagram{"));
    }

    #[test]
    fn railroad_writer_preserves_literal_font_entities_through_xml_text_output() {
        let mut style = railroad_style(&serde_json::json!({}));
        style.font_family = "\"A&amp;B\", monospace".to_owned();
        let mut serialized = String::from("<style>");
        write_railroad_css(&mut XmlTextOutput::new(&mut serialized), &style, "rr")
            .expect("write XML-encoded Railroad CSS");
        serialized.push_str("</style>");

        let document = roxmltree::Document::parse(&serialized).unwrap();
        let logical_css = document.root_element().text().unwrap();
        assert_eq!(
            logical_css
                .matches(&format!("font-family:{};", style.font_family))
                .count(),
            6
        );
        assert_eq!(serialized.matches("A&amp;amp;B").count(), 6);
    }
}
