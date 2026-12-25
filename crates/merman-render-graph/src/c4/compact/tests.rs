use euclid::default::Size2D;
use merman_model::{
    OperationControl,
    families::c4::{C4RelationOffset, C4Text},
    family::DiagramFamilyId,
    presentation::PresentationConfig,
    runtime::{OperationContext, RuntimePolicy},
};
use merman_render_core::{
    Error,
    paint_scene::{
        draw_list::{DrawFontStyle, DrawItem, DrawList, DrawPathCommand, DrawRole, DrawTextAnchor},
        write_svg,
    },
    resources::{RenderResourcePolicy, ResourceLimitId},
    root_svg::RootViewportContext,
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::{TextMetrics, TextStyle},
};
use merman_theme_contract::v2::{
    BuiltinPreset, EdgeStyle, FamilyTheme, MarkerStyle, ThemeCompiler,
};
use roxmltree::{Document, Node};
use serde_json::json;

use super::*;
use crate::c4::{C4Preparation, render_c4_diagram_svg_typed, test_config};

fn model(kind: &str) -> C4DiagramModel {
    let mut model: C4DiagramModel = serde_json::from_value(json!({
        "c4Type": kind,
        "title": " Architecture #amp; delivery ",
        "accTitle": "  C4 #amp; #quot;model#quot;\u{000b}\u{ffff}  ",
        "accDescr": " Deployment\r\nﬂ°lt¶ßteamﬂ°gt¶ß\u{0000}\u{fffe} ",
        "layout": {"c4ShapeInRow": 3, "c4BoundaryInRow": 2},
        "boundaries": [
            {"alias": "global"},
            {"alias": "outer", "parentBoundary": "global", "label": "Platform<br/>Operations",
             "type": "System", "descr": "Hosted services", "borderColor": "#645c45"},
            {"alias": "inner", "parentBoundary": "outer", "label": "Production", "nodeType": "node",
             "type": "Zone", "bgColor": "rgba(68, 85, 102, 0.25)"}
        ],
        "shapes": [
            {"alias": "human", "typeC4Shape": "person", "parentBoundary": "global",
             "label": "An  &lt;Operator&gt; #38; Team<br/><br/>On call", "descr": "Works #nbsp; remotely"},
            {"alias": "service", "typeC4Shape": "external_system", "parentBoundary": "outer",
             "label": "API", "bgColor": "#49728a", "borderColor": "#09273a", "fontColor": "#f4f3f1"},
            {"alias": "store", "typeC4Shape": "container_db", "parentBoundary": "inner",
             "label": "Store", "techn": "SQLite"},
            {"alias": "queue", "typeC4Shape": "component", "parentBoundary": "inner",
             "label": "Events", "sprite": "queue"},
            {"alias": "frame", "typeC4Shape": "component", "parentBoundary": "inner",
             "label": "Gateway", "shape": "component", "techn": "Rust"}
        ],
        "rels": [
            {"from": "human", "to": "service", "type": "rel", "label": "Uses  #lt;API#gt;<br/>second\trow",
             "lineColor": "#984332", "textColor": "navy", "offsetX": -21, "offsetY": "0x1a",
             "techn": " HTTPS<br/> TLS ", "descr": "Over #quot;TLS#quot;"},
            {"from": "service", "to": "store", "type": "birel", "label": "Reads #amp; writes"},
            {"from": "queue", "to": "frame", "type": "rel_b", "label": "One way"}
        ]
    })).unwrap();
    if kind == "C4Context" {
        model.shapes[2].type_c4_shape = C4Text::String("system_db".to_owned());
    }
    model
}

struct Fixture {
    model: C4DiagramModel,
    config: PresentationConfig,
    artifact: C4PreparedArtifact,
    operation: OperationContext,
    measurer: DeterministicTextMeasurer,
    canvas: Option<Color>,
    title: Option<&'static str>,
}

impl Fixture {
    fn new(model: C4DiagramModel, config: Value, native: Option<&FamilyTheme>) -> Self {
        let config = test_config(config);
        let measurer = DeterministicTextMeasurer::default();
        let artifact = C4Preparation {
            model: &model,
            config: &config,
            native_theme: native,
            measurer: &measurer,
            container: Size2D::new(770.0, 600.0),
            screen_available_width: None,
            work_meter: &meter(),
        }
        .prepare_grid()
        .unwrap();
        Self {
            model,
            config,
            artifact,
            measurer,
            operation: RuntimePolicy::deterministic().begin_operation().unwrap(),
            canvas: None,
            title: None,
        }
    }

    fn context<'a>(&'a self, work: &'a OperationWorkMeter) -> C4SvgContext<'a> {
        C4SvgContext::new(
            id(),
            RootViewportContext::new(DiagramFamilyId::C4, id())
                .with_canvas_padding(6.0)
                .with_fit_width(Some(345.0)),
            self.canvas,
            work,
            &self.operation,
        )
        .with_legacy_boundary_measurer(&self.measurer)
    }

    fn project<T>(
        &self,
        work: &OperationWorkMeter,
        visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
    ) -> Result<T> {
        crate::with_c4_compact_scene(
            &self.artifact,
            &self.model,
            self.config.as_value(),
            self.title,
            &self.context(work),
            true,
            visit,
        )
    }

    fn parity(&self) -> String {
        render_c4_diagram_svg_typed(
            &self.artifact,
            &self.model,
            self.config.as_value(),
            self.title,
            self.context(&meter()),
        )
        .unwrap()
        .into_string_for(DiagramFamilyId::C4)
        .unwrap()
    }

    fn outputs(&self) -> (DrawList, String) {
        let work = meter();
        self.project(&work, |scene| {
            let list = DrawList::from_paint_scene("c4", scene, Default::default(), &work)?;
            let svg = write_svg(scene, id(), &work)?;
            Ok((list, svg))
        })
        .unwrap()
    }
}

fn id() -> SvgId<'static> {
    SvgId::new("c4-check").unwrap()
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::interactive())
}

fn flat_theme() -> FamilyTheme {
    let mut theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap()
        .family("c4")
        .clone();
    theme.elevation = merman_theme_contract::v2::Elevation::Flat;
    theme
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
}

fn attr(node: Node<'_, '_>, name: &str) -> f64 {
    node.attribute(name).unwrap().parse().unwrap()
}

fn numbers(value: &str) -> Vec<f64> {
    value
        .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect()
}

fn offset(node: Node<'_, '_>) -> [f64; 2] {
    node.ancestors()
        .filter_map(|node| node.attribute("transform"))
        .fold([0.0; 2], |[x, y], at| {
            let xy = numbers(
                at.strip_prefix("translate(")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap(),
            );
            [x + xy[0], y + xy[1]]
        })
}

fn style<'a>(node: Node<'a, '_>, property: &str) -> Option<&'a str> {
    declaration(node.attribute("style")?, property)
}

fn declaration<'a>(css: &'a str, property: &str) -> Option<&'a str> {
    css.split(';')
        .filter_map(|decl| decl.split_once(':'))
        .find_map(|(key, value)| {
            (key.trim() == property).then(|| value.trim().trim_end_matches("!important").trim())
        })
}

fn property<'a>(node: Node<'a, '_>, property: &str) -> Option<&'a str> {
    node.ancestors()
        .find_map(|ancestor| style(ancestor, property).or_else(|| ancestor.attribute(property)))
}

fn color(node: Node<'_, '_>, key: &str) -> Option<[f64; 4]> {
    let paint = property(node, key)?;
    if paint == "none" {
        return None;
    }
    let color = merman_model::css_color::parse(paint).unwrap().rgba;
    let opacity = match key {
        "fill" => "fill-opacity",
        "stroke" => "stroke-opacity",
        _ => unreachable!(),
    };
    let opacity = property(node, opacity).map_or(1.0, |value| value.parse::<f64>().unwrap());
    Some([color.red, color.green, color.blue, color.alpha * opacity])
}

fn compare_color(a: Option<[f64; 4]>, b: Option<[f64; 4]>) {
    assert_eq!(a.is_some(), b.is_some());
    if let Some((a, b)) = a.zip(b) {
        for (a, b) in a.into_iter().zip(b) {
            close(a, b);
        }
    }
}

fn geometry<'a, 'input>(doc: &'a Document<'input>) -> impl Iterator<Item = Node<'a, 'input>> {
    doc.descendants().filter(|node| {
        !node.ancestors().any(|n| n.has_tag_name("defs"))
            && match node.tag_name().name() {
                "rect" => {
                    node.attribute("width").is_some()
                        && node.attribute("data-scene-role") != Some("canvas")
                }
                "circle" | "line" | "path" | "polygon" => true,
                _ => false,
            }
    })
}

fn stylesheet<'a>(doc: &'a Document<'_>, selector: &str) -> &'a str {
    let css = doc
        .descendants()
        .find(|n| n.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    css.split_once(selector)
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0
}

fn compare_paths(parity: &str, compact: &str, [x, y]: [f64; 2]) {
    use kurbo::PathEl;
    let source = kurbo::BezPath::from_svg(parity).unwrap();
    let projected = kurbo::BezPath::from_svg(compact).unwrap();
    assert_eq!(source.elements().len(), projected.elements().len());
    let points = |segment| match segment {
        PathEl::MoveTo(point) | PathEl::LineTo(point) => vec![point],
        PathEl::QuadTo(control, point) => vec![control, point],
        PathEl::CurveTo(first, second, point) => vec![first, second, point],
        PathEl::ClosePath => vec![],
    };
    for (a, b) in source.iter().zip(projected.iter()) {
        assert_eq!(std::mem::discriminant(&a), std::mem::discriminant(&b));
        for (left, right) in points(a).into_iter().zip(points(b)) {
            close(right.x, left.x + x);
            close(right.y, left.y + y);
        }
    }
}

fn compare_geometry(parity: &Document<'_>, compact: &Document<'_>, shape_width: f64) {
    let source: Vec<_> = geometry(parity).collect();
    let projected: Vec<_> = geometry(compact).collect();
    assert_eq!(source.len(), projected.len());
    for (a, b) in source.into_iter().zip(projected) {
        let tag = a.tag_name().name();
        assert_eq!(
            b.tag_name().name(),
            if tag == "line" { "path" } else { tag }
        );
        let [x, y] = offset(a);
        compare_color(color(a, "fill"), color(b, "fill"));
        compare_color(color(a, "stroke"), color(b, "stroke"));
        if color(a, "stroke").is_some() {
            let stroke_width = property(a, "stroke-width")
                .map(|width| width.parse().unwrap())
                .unwrap_or_else(|| if tag == "polygon" { 1.0 } else { shape_width });
            close(
                property(b, "stroke-width").unwrap_or("1").parse().unwrap(),
                stroke_width,
            );
        }
        assert_eq!(
            property(a, "stroke-dasharray").map(numbers),
            property(b, "stroke-dasharray").map(numbers)
        );
        match tag {
            "rect" => {
                for (key, shift) in [("x", x), ("y", y), ("width", 0.0), ("height", 0.0)] {
                    close(attr(b, key), attr(a, key) + shift);
                }
                let radius = style(a, "rx").map_or_else(
                    || attr(a, "rx"),
                    |r| r.strip_suffix("px").unwrap().parse().unwrap(),
                );
                close(attr(b, "rx"), radius);
            }
            "circle" => {
                for (key, shift) in [("cx", x), ("cy", y), ("r", 0.0)] {
                    close(attr(b, key), attr(a, key) + shift);
                }
            }
            "polygon" => {
                let points = numbers(a.attribute("points").unwrap());
                let compact_points = numbers(b.attribute("points").unwrap());
                assert_eq!(points.len(), compact_points.len());
                for (i, (a, b)) in points.into_iter().zip(compact_points).enumerate() {
                    close(b, a + [x, y][i % 2]);
                }
            }
            "path" | "line" => {
                let a = if tag == "line" {
                    format!(
                        "M{} {} L{} {}",
                        attr(a, "x1"),
                        attr(a, "y1"),
                        attr(a, "x2"),
                        attr(a, "y2")
                    )
                } else {
                    a.attribute("d").unwrap().to_owned()
                };
                compare_paths(&a, b.attribute("d").unwrap(), [x, y]);
            }
            _ => unreachable!(),
        }
    }
}

fn marker<'a, 'input>(node: Node<'a, 'input>, key: &str) -> Option<Node<'a, 'input>> {
    let id = node
        .attribute(key)?
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    node.document()
        .descendants()
        .find(|n| n.has_tag_name("marker") && n.attribute("id") == Some(id))
}

fn compare_markers(parity: &Document<'_>, compact: &Document<'_>) {
    let root_ink = declaration(stylesheet(parity, "#c4-check{"), "fill").unwrap();
    let a = geometry(parity)
        .filter(|n| n.attribute("marker-end").is_some() || n.attribute("marker-start").is_some());
    let b = geometry(compact)
        .filter(|n| n.attribute("marker-end").is_some() || n.attribute("marker-start").is_some());
    let [a, b] = [a.collect::<Vec<_>>(), b.collect::<Vec<_>>()];
    assert_eq!(a.len(), b.len());
    for (a, b) in a.into_iter().zip(b) {
        for key in ["marker-start", "marker-end"] {
            let markers = [marker(a, key), marker(b, key)];
            assert_eq!(markers[0].is_some(), markers[1].is_some());
            let [Some(a), Some(b)] = markers else {
                continue;
            };
            for key in ["markerUnits", "orient", "viewBox", "overflow"] {
                assert_eq!(a.attribute(key), b.attribute(key));
            }
            for key in ["refX", "refY", "markerWidth", "markerHeight"] {
                close(attr(a, key), attr(b, key));
            }
            let [a, b] = [a, b].map(|marker| marker.first_element_child().unwrap());
            let a_fill = color(a, "fill").or_else(|| {
                a.attribute("fill").is_none().then(|| {
                    let color = merman_model::css_color::parse(root_ink).unwrap().rgba;
                    [color.red, color.green, color.blue, color.alpha]
                })
            });
            compare_color(a_fill, color(b, "fill"));
            compare_color(color(a, "stroke"), color(b, "stroke"));
            close(
                b.attribute("stroke-width").unwrap_or("1").parse().unwrap(),
                a.attribute("stroke-width").unwrap_or("1").parse().unwrap(),
            );
            for key in ["stroke-linecap", "stroke-linejoin"] {
                assert_eq!(a.attribute(key), b.attribute(key));
            }
            // Preserve command case and coordinate boundaries so relative vs absolute path
            // commands (e.g. `l` vs `L`) can never compare equal.
            let tokens = |node: Node<'_, '_>| {
                let d = node.attribute("d").unwrap();
                let mut out = Vec::new();
                let mut num = String::new();
                for ch in d.chars() {
                    if ch.is_ascii_alphabetic() {
                        if !num.is_empty() {
                            out.push(format!("{:.4}", num.parse::<f64>().unwrap()));
                            num.clear();
                        }
                        // In SVG path data only `z`/`Z` (closepath) are semantically identical;
                        // all other commands keep case so relative (`l`) vs absolute (`L`) never match.
                        let cmd = if ch == 'z' { 'Z' } else { ch };
                        out.push(cmd.to_string());
                    } else if ch.is_ascii_whitespace() || ch == ',' {
                        if !num.is_empty() {
                            out.push(format!("{:.4}", num.parse::<f64>().unwrap()));
                            num.clear();
                        }
                    } else {
                        if ch == '-' && !num.is_empty() {
                            out.push(format!("{:.4}", num.parse::<f64>().unwrap()));
                            num.clear();
                        }
                        num.push(ch);
                    }
                }
                if !num.is_empty() {
                    out.push(format!("{:.4}", num.parse::<f64>().unwrap()));
                }
                out
            };
            assert_eq!(tokens(a), tokens(b));
        }
    }
}

struct SvgRow<'a> {
    text: String,
    at: [f64; 2],
    width: Option<f64>,
    size: f64,
    weight: u16,
    family: &'a str,
    fill: Option<[f64; 4]>,
    italic: bool,
    middle: bool,
    mathematical: bool,
}

fn svg_text_rows<'a>(doc: &'a Document<'_>) -> Vec<SvgRow<'a>> {
    let root = stylesheet(doc, "#c4-check{");
    let root_family = declaration(root, "font-family").unwrap();
    let px = |value: &str| {
        value
            .strip_suffix("px")
            .unwrap_or(value)
            .parse::<f64>()
            .unwrap()
    };
    let root_size = px(declaration(root, "font-size").unwrap());
    let mut rows = Vec::new();
    for text in doc.descendants().filter(|n| n.has_tag_name("text")) {
        let [x, y] = offset(text);
        let mut size = style(text, "font-size").map_or(root_size, px);
        let mut weight = style(text, "font-weight").unwrap_or("normal");
        let mut family = style(text, "font-family").unwrap_or(root_family);
        if let Some(node) = text
            .ancestors()
            .find(|n| n.attribute("class").unwrap_or("").contains("node c4-shape"))
        {
            let kind = node
                .attribute("class")
                .unwrap()
                .split_ascii_whitespace()
                .nth(2)
                .unwrap();
            let rule = stylesheet(doc, &format!("#c4-check .c4-shape.{kind} .label{{"));
            family = declaration(rule, "font-family").unwrap_or(root_family);
            size = declaration(rule, "font-size").map_or(root_size, |value| {
                value.strip_suffix('%').map_or_else(
                    || px(value),
                    |percent| percent.parse::<f64>().unwrap() / 100.0 * root_size,
                )
            });
            weight = declaration(rule, "font-weight").unwrap_or("normal");
            for section in text.ancestors().filter_map(|n| n.attribute("class")) {
                match section {
                    "c4-name" => weight = "bold",
                    "c4-type" => size *= 0.75,
                    "c4-descr" => size *= 0.82,
                    _ => {}
                }
            }
        }
        let spans: Vec<_> = text
            .children()
            .filter(|n| n.has_tag_name("tspan"))
            .collect();
        let value = |node: Node<'_, '_>, key, default| {
            node.attribute(key).map_or(default, |value| {
                value.strip_suffix("em").map_or_else(
                    || value.parse().unwrap(),
                    |em| em.parse::<f64>().unwrap() * size,
                )
            })
        };
        let base_x = value(text, "x", 0.0);
        let base_y = value(text, "y", 0.0);
        for row in if spans.is_empty() { vec![text] } else { spans } {
            let content = row
                .descendants()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect::<String>();
            // roxmltree exposes DOM text before the SVG whitespace processing model.
            let text_content = content
                .split([' ', '\t', '\n', '\r'])
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if text_content.is_empty() {
                continue;
            }
            let middle = row
                .attribute("text-anchor")
                .or_else(|| text.attribute("text-anchor"))
                .or_else(|| style(text, "text-anchor"))
                == Some("middle");
            rows.push(SvgRow {
                text: text_content,
                at: [
                    x + value(row, "x", base_x),
                    y + value(row, "y", base_y) + value(row, "dy", 0.0),
                ],
                width: row
                    .attribute("textLength")
                    .or_else(|| text.attribute("textLength"))
                    .map(|s| s.parse().unwrap()),
                size,
                weight: resolve_css_font_weight(weight, 400).unwrap(),
                family,
                fill: color(text, "fill").or_else(|| {
                    let color = merman_model::css_color::parse(declaration(root, "fill").unwrap())
                        .unwrap()
                        .rgba;
                    Some([color.red, color.green, color.blue, color.alpha])
                }),
                italic: text.attribute("font-style") == Some("italic"),
                middle,
                mathematical: row.attribute("alignment-baseline") == Some("mathematical"),
            });
        }
    }
    rows
}

fn compare_text(parity: &Document<'_>, draw: &DrawList) {
    let rows = svg_text_rows(parity);
    let projected = draw
        .groups()
        .iter()
        .flat_map(|group| group.items.iter())
        .filter_map(|item| match item {
            DrawItem::Text(t) => Some((&t.text, t.position, t.dy, t.anchor, &t.style, None)),
            DrawItem::TextRuns(t) => {
                let [row] = t.runs.as_slice() else {
                    panic!("C4 fits each SVG row independently")
                };
                Some((
                    &row.text,
                    row.position,
                    row.dy,
                    t.anchor,
                    &t.style,
                    t.text_length,
                ))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(projected.len(), rows.len());
    for ((text, [x, y], dy, anchor, style, width), row) in projected.into_iter().zip(rows) {
        assert_eq!(*text, row.text);
        close(x, row.at[0]);
        // The legacy tspan uses the mathematical baseline at the parent y plus dy.
        // DeterministicTextMeasurer uses the shared default font ascent for this DOM seat.
        let baseline_shift = if row.mathematical {
            row.size * 0.944_444_444_4 / 2.0
        } else {
            0.0
        };
        close(y + dy, row.at[1] + baseline_shift);
        assert_eq!(
            anchor,
            if row.middle {
                DrawTextAnchor::Middle
            } else {
                DrawTextAnchor::Start
            }
        );
        close(style.size, row.size);
        assert_eq!(style.weight.unwrap_or(400), row.weight);
        assert_eq!(style.style == DrawFontStyle::Italic, row.italic);
        let families = parse_css_font_stack(row.family).unwrap();
        let families = families
            .resolved_families()
            .map(|(name, generic)| {
                let kind = if generic.is_some() {
                    "generic"
                } else {
                    "named"
                };
                json!({"kind": kind, "name": name})
            })
            .collect::<Vec<_>>();
        assert_eq!(
            serde_json::to_value(&style.families).unwrap(),
            json!(families)
        );
        let rgba = style.fill;
        compare_color(
            Some([rgba.red, rgba.green, rgba.blue, rgba.alpha]),
            row.fill,
        );
        assert_eq!(width.is_some(), row.width.is_some());
        if let Some((width, expected)) = width.zip(row.width) {
            close(width, expected);
        }
    }
}

fn compare_viewport(parity: &Document<'_>, compact: &Document<'_>) {
    let [a, b] =
        [parity, compact].map(|doc| numbers(doc.root_element().attribute("viewBox").unwrap()));
    for (a, b) in a.into_iter().zip(b) {
        close(a, b);
    }
}

#[test]
fn classic_c4_variants_preserve_geometry_text_paint_and_nested_painter_order() {
    for kind in ["C4Context", "C4Container", "C4Component"] {
        let mut model = model(kind);
        model.boundaries[1].bg_color = Some("#ece5d4".into());
        let fixture = Fixture::new(
            model,
            json!({
                "themeVariables": {"textColor": "#241d19", "fontSize": "18px"},
                "c4": {
                    "wrap": false, "personFontFamily": "'Courier New', monospace",
                    "personFontSize": "110%", "personFontWeight": 600,
                    "boundaryFontSize": 15, "messageFontWeight": "bold", "useMaxWidth": false
                }
            }),
            None,
        );
        let parity = fixture.parity();
        let (draw, compact) = fixture.outputs();
        let a = Document::parse(&parity).unwrap();
        let b = Document::parse(&compact).unwrap();
        compare_viewport(&a, &b);
        compare_geometry(&a, &b, 2.0);
        compare_markers(&a, &b);
        compare_text(&a, &draw);
        let order: Vec<_> = draw
            .groups()
            .iter()
            .map(|group| (group.role, group.id.as_deref()))
            .collect();
        use DrawRole::{Annotation, Cluster, Edge, Node};
        assert_eq!(
            order,
            [
                (Node, Some("human")),
                (Cluster, Some("outer")),
                (Node, Some("service")),
                (Cluster, Some("inner")),
                (Node, Some("store")),
                (Node, Some("queue")),
                (Node, Some("frame")),
                (Cluster, Some("inner")),
                (Cluster, Some("outer")),
                (Edge, Some("c4-rel-0")),
                (Edge, Some("c4-rel-1")),
                (Edge, Some("c4-rel-2")),
                (Annotation, Some("title")),
            ]
        );
        let arcs: Vec<_> = draw.groups()[4..=5]
            .iter()
            .map(|group| {
                let DrawItem::Path(path) = &group.items[0] else {
                    panic!("expected a cylinder path")
                };
                path.commands
                    .iter()
                    .filter_map(|cmd| match cmd {
                        DrawPathCommand::ArcTo {
                            clockwise,
                            large_arc: false,
                            ..
                        } => Some(*clockwise),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(arcs, [vec![false, false, false], vec![true, true, false]]);
        assert_eq!(
            DrawList::from_json(&serde_json::to_string(&draw).unwrap()).unwrap(),
            draw
        );
        assert_eq!(
            a.root_element().attribute("width"),
            b.root_element().attribute("width")
        );
    }
}

#[test]
fn native_palette_markers_title_widths_and_tooltips_match_parity() {
    for (edge, marker) in [
        (EdgeStyle::Straight, MarkerStyle::Classic),
        (EdgeStyle::Curved, MarkerStyle::Open),
        (EdgeStyle::Orthogonal, MarkerStyle::Stealth),
    ] {
        let mut theme = flat_theme();
        theme.form.edge_style = edge;
        theme.form.marker_style = marker;
        theme.node_ordinal_palette = true;
        let mut fixture = Fixture::new(
            model("C4Container"),
            json!({"c4": {"wrap": false}}),
            Some(&theme),
        );
        fixture.title =
            Some(" Frontmatter #amp; a very long title that wraps inside its viewport ");
        fixture.canvas = Some(Color::TRANSPARENT);
        let parity = fixture.parity();
        let (draw, compact) = fixture.outputs();
        let a = Document::parse(&parity).unwrap();
        let b = Document::parse(&compact).unwrap();
        compare_viewport(&a, &b);
        compare_geometry(&a, &b, theme.form.stroke_width);
        compare_markers(&a, &b);
        compare_text(&a, &draw);
        let description = a
            .descendants()
            .find(|n| n.has_tag_name("g") && n.attribute("class") == Some("c4-relation"))
            .unwrap()
            .first_element_child()
            .unwrap()
            .text()
            .unwrap();
        let info = draw
            .groups()
            .iter()
            .find_map(|group| group.interaction.as_ref())
            .unwrap();
        assert_eq!(info.tooltip.as_deref(), Some(description));
        assert_eq!(info.href, None);
        let title = draw.groups().last().unwrap();
        assert!(title.items.len() > 1);
        assert!(
            title
                .items
                .iter()
                .all(|item| matches!(item, DrawItem::TextRuns(row) if row.text_length.is_some()))
        );
        assert!(
            a.descendants()
                .any(|n| n.attribute("class") == Some("c4-boundary-title-background"))
        );
    }
}

#[test]
fn accessible_metadata_decodes_mermaid_entities_and_removes_invalid_xml_scalars() {
    let fixture = Fixture::new(model("C4Context"), json!({}), None);
    let parity = fixture.parity();
    let (_, compact) = fixture.outputs();
    let a = Document::parse(&parity).unwrap();
    let b = Document::parse(&compact).unwrap();
    for (tag, expected) in [
        ("title", "C4 & \"model\""),
        ("desc", " Deployment\n<team> "),
    ] {
        let get = |doc: &Document<'_>| {
            doc.root_element()
                .children()
                .find(|n| n.has_tag_name(tag))
                .unwrap()
                .text()
                .unwrap()
                .to_owned()
        };
        assert_eq!(get(&a), expected);
        assert_eq!(get(&b), expected);
    }
}

#[test]
fn unified_labels_decode_mermaid_entities_per_inner_span() {
    let mut source = model("C4Context");
    source.shapes[0].label = C4Text::String("&amp;nbsp;  #quot;Call#quot;".to_owned());
    let fixture = Fixture::new(source, json!({"c4": {"wrap": false}}), None);
    let parity = fixture.parity();
    let (draw, _) = fixture.outputs();
    compare_text(&Document::parse(&parity).unwrap(), &draw);
    assert!(
        matches!(&draw.groups()[0].items[2], DrawItem::Text(row) if row.text == "&nbsp; \"Call\"")
    );
}

fn reject(fixture: &Fixture, reason: &'static str) {
    assert!(
        matches!(fixture.project(&meter(), |_| panic!("admission must precede visit")),
            Err::<(), _>(Error::UnsupportedSvgOutputProfile { profile: SvgOutputProfile::NativeCompact, reason: actual })
            if actual == reason
        )
    );
}

#[cfg(not(feature = "rough-svg"))]
#[test]
fn hand_drawn_requires_rough_svg() {
    let fixture = Fixture::new(model("C4Context"), json!({"look":"handDrawn"}), None);
    let work = meter();
    let result = render_c4_diagram_svg_typed(
        &fixture.artifact,
        &fixture.model,
        fixture.config.as_value(),
        fixture.title,
        fixture.context(&work),
    );
    assert!(
        matches!(result,Err(Error::MissingCapability{capability:merman_render_core::RenderCapability::RoughSvg,diagram_type}) if diagram_type == "c4")
    );
}

#[test]
fn unsupported_css_look_and_typography_fail_before_visit() {
    for (config, reason) in [
        #[cfg(feature = "rough-svg")]
        (json!({"look": "handDrawn"}), "C4 non-classic look"),
        (json!({"look": "neo"}), "C4 non-classic look"),
        (
            json!({"themeCSS": ".c4-shape{fill:tomato}"}),
            "C4 authored theme CSS",
        ),
        (
            json!({"c4": {"personFontSize": "1.2rem"}}),
            "C4 host-dependent element font size",
        ),
        (
            json!({"c4": {"messageFontSize": "2rem"}}),
            "C4 host-dependent font size",
        ),
        (
            json!({"themeVariables": {"fontSize": "125%"}}),
            "C4 host-dependent root font size",
        ),
        (json!({"fontSize": "125%"}), "C4 host-dependent font size"),
        (
            json!({"c4": {"relationship_line_color": "var(--relation)"}}),
            "unresolved family paint",
        ),
        (
            json!({"c4": {"personFontFamily": "var(--font)"}}),
            "unresolved family font stack",
        ),
    ] {
        reject(&Fixture::new(model("C4Context"), config, None), reason);
    }
    let fixture = Fixture::new(
        model("C4Context"),
        json!({"themeCSS": "{ /* ERROR: Unbalanced CSS */ }"}),
        None,
    );
    fixture.project(&meter(), |_| Ok(())).unwrap();
}

#[test]
fn images_navigation_nonfinite_coordinates_and_unprojected_elevation_fail_closed() {
    let mut source = model("C4Component");
    source.shapes[0].sprite = Some(json!("https://example.test/person.svg"));
    reject(
        &Fixture::new(source, json!({}), None),
        "C4 external sprite image",
    );
    let mut source = model("C4Component");
    source.boundaries[1].sprite = Some(json!("database"));
    reject(&Fixture::new(source, json!({}), None), "C4 image layout");
    let mut source = model("C4Component");
    source.rels[0].link = Some(json!("https://example.test/docs"));
    reject(&Fixture::new(source, json!({}), None), "C4 navigation link");
    let mut source = model("C4Component");
    source.rels[0].offset_x = Some(C4RelationOffset::String("invalid".into()));
    reject(
        &Fixture::new(source, json!({}), None),
        "C4 non-finite geometry",
    );
    let mut fixture = Fixture::new(model("C4Component"), json!({}), None);
    fixture.artifact.layout_mut_for_test().shapes[0].x = f64::NAN;
    reject(&fixture, "C4 non-finite geometry");
    let mut theme = flat_theme();
    theme.elevation = merman_theme_contract::v2::Elevation::Glow {
        color: Color::rgb(10, 20, 30),
        blur: 4.0,
        opacity: 0.5,
    };
    reject(
        &Fixture::new(model("C4Context"), json!({}), Some(&theme)),
        "C4 Theme v2 elevation",
    );
}

#[cfg(feature = "layout-shoal")]
fn shoal_model() -> C4DiagramModel {
    serde_json::from_value(json!({
        "c4Type": "C4Context",
        "title": " Shoal C4 #amp; Architecture ",
        "boundaries": [
            {"alias": "global"},
            {"alias": "zone", "parentBoundary": "global", "label": "Core Zone", "type": "System"}
        ],
        "shapes": [
            {"alias": "user", "typeC4Shape": "person", "parentBoundary": "global", "label": "User"},
            {"alias": "api", "typeC4Shape": "external_system", "parentBoundary": "zone", "label": "API"},
            {"alias": "db", "typeC4Shape": "system_db", "parentBoundary": "zone", "label": "DB"}
        ],
        "rels": [
            {
                "from": "user", "to": "api", "type": "rel",
                "label": "Uses<br/>API", "techn": "HTTPS<br/>JSON",
                "lineColor": "#984332", "textColor": "navy",
                "descr": "Calls #quot;API#quot;"
            },
            {"from": "api", "to": "db", "type": "birel", "label": "Reads #amp; writes"},
            {"from": "db", "to": "user", "type": "rel_b", "label": "Notifies"}
        ]
    }))
    .unwrap()
}

#[cfg(feature = "layout-shoal")]
fn shoal_fixture(
    model: C4DiagramModel,
    config: Value,
    native: Option<&FamilyTheme>,
    adjust: impl FnOnce(&mut crate::c4::C4DiagramLayout),
) -> Fixture {
    let config = test_config(config);
    let measurer = DeterministicTextMeasurer::default();
    let grid_work = meter();
    let mut base = C4Preparation {
        model: &model,
        config: &config,
        native_theme: native,
        measurer: &measurer,
        container: Size2D::new(770.0, 600.0),
        screen_available_width: None,
        work_meter: &grid_work,
    }
    .prepare_grid()
    .unwrap()
    .layout()
    .clone();
    adjust(&mut base);
    let (artifact, ()) = C4Preparation {
        model: &model,
        config: &config,
        native_theme: native,
        measurer: &measurer,
        container: Size2D::new(770.0, 600.0),
        screen_available_width: None,
        work_meter: &meter(),
    }
    .prepare_canonical(|_, _, _| Ok((base, ())))
    .unwrap();
    Fixture {
        model,
        config,
        artifact,
        measurer,
        operation: RuntimePolicy::deterministic().begin_operation().unwrap(),
        canvas: None,
        title: None,
    }
}

#[cfg(feature = "layout-shoal")]
fn shoal_context<'a>(
    fixture: &'a Fixture,
    work: &'a OperationWorkMeter,
    routes: &'a crate::c4::C4RoutedGeometry,
    shafts: Option<&'a [crate::c4::C4PaintedShaft]>,
    viewport_padding: Option<[f64; 2]>,
) -> C4SvgContext<'a> {
    let routed = match shafts {
        Some(shafts) => crate::c4::C4ShoalSvgRoutes::new(routes, shafts),
        None => crate::c4::C4ShoalSvgRoutes::from(routes),
    }
    .with_viewport_padding(viewport_padding);
    fixture.context(work).with_shoal(routed, &fixture.measurer)
}

#[cfg(feature = "layout-shoal")]
fn shoal_outputs(
    fixture: &Fixture,
    routes: &crate::c4::C4RoutedGeometry,
    shafts: Option<&[crate::c4::C4PaintedShaft]>,
    viewport_padding: Option<[f64; 2]>,
) -> (String, DrawList, String) {
    let parity_work = meter();
    let parity = render_c4_diagram_svg_typed(
        &fixture.artifact,
        &fixture.model,
        fixture.config.as_value(),
        fixture.title,
        shoal_context(fixture, &parity_work, routes, shafts, viewport_padding),
    )
    .unwrap()
    .into_string_for(DiagramFamilyId::C4)
    .unwrap();
    let work = meter();
    let context = shoal_context(fixture, &work, routes, shafts, viewport_padding);
    let (draw, compact) = with_c4_compact_scene(
        &fixture.artifact,
        &fixture.model,
        fixture.config.as_value(),
        fixture.title,
        &context,
        true,
        |scene| {
            let list = DrawList::from_paint_scene("c4", scene, Default::default(), &work)?;
            let svg = write_svg(scene, id(), &work)?;
            Ok((list, svg))
        },
    )
    .unwrap();
    assert_eq!(
        DrawList::from_json(&serde_json::to_string(&draw).unwrap()).unwrap(),
        draw
    );
    (parity, draw, compact)
}

#[cfg(feature = "layout-shoal")]
fn routed_relation(
    id: &str,
    path: &str,
    label_origin: Option<[f64; 2]>,
    label_reference: Option<C4TextBlockLayout>,
    shaft_cutout: Option<Rect>,
) -> crate::c4::C4RoutedRelation {
    crate::c4::C4RoutedRelation {
        id: id.to_owned(),
        path: path.to_owned(),
        points: Vec::new(),
        label_origin: label_origin.map(|[x, y]| merman_render_core::LayoutPoint { x, y }),
        label_reference: label_reference.map(Box::new),
        shaft_cutout,
    }
}

#[cfg(feature = "layout-shoal")]
fn shoal_clear_routes() -> crate::c4::C4RoutedGeometry {
    crate::c4::C4RoutedGeometry {
        boundary_titles: vec![
            None,
            Some(crate::c4::C4RoutedBoundaryTitle {
                bounds: Rect::new(160.0, 12.0, 260.0, 36.0),
                struck: false,
            }),
        ],
        relations: vec![
            routed_relation(
                "c4-rel-0",
                "M20 80 L120 80 L120 140",
                Some([70.0, 50.0]),
                Some(C4TextBlockLayout {
                    text: "Ref 1".to_owned(),
                    y: -22.0,
                    width: 40.0,
                    height: 12.0,
                    line_count: 1,
                    render_plan: None,
                }),
                Some(Rect::new(40.0, 20.0, 100.0, 72.0)),
            ),
            routed_relation(
                "c4-rel-1",
                "M200 100 Q260 40 320 100 C360 140 400 140 440 100",
                Some([320.0, 20.0]),
                None,
                Some(Rect::new(270.0, 8.0, 370.0, 32.0)),
            ),
            routed_relation("c4-rel-2", "M440 200 L200 200", None, None, None),
        ],
    }
}

#[cfg(feature = "layout-shoal")]
fn adjust_shoal_layout(layout: &mut crate::c4::C4DiagramLayout) {
    layout.bounds = Some(merman_render_core::Bounds {
        min_x: -20.0,
        min_y: -15.0,
        max_x: 520.0,
        max_y: 360.0,
    });
    layout.rels[0].label.y = -6.0;
    layout.rels[0].techn.as_mut().unwrap().y = 14.0;
    layout.rels[1].label.y = 0.0;
}

#[cfg(feature = "layout-shoal")]
#[test]
fn classic_shoal_routes_labels_titles_and_dark_theme_match_parity() {
    use kurbo::Shape as _;

    let routes = shoal_clear_routes();
    let shafts: Vec<_> = routes
        .relations
        .iter()
        .map(|route| {
            let bez = BezPath::from_svg(&route.path).unwrap();
            crate::c4::C4PaintedShaft {
                bounds: bez.bounding_box(),
                segments: bez.segments().map(crate::c4::C4ShaftSegment::new).collect(),
                markers: [None; 2],
            }
        })
        .collect();
    for config in [
        json!({"c4": {"wrap": false}}),
        json!({
            "theme": "dark",
            "themeVariables": {"lineColor": "#94a3b8", "textColor": "#e2e8f0"},
            "c4": {"wrap": false}
        }),
    ] {
        let mut fixture = shoal_fixture(shoal_model(), config, None, adjust_shoal_layout);
        fixture.title = Some(" Shoal C4 #amp; Architecture ");
        let (parity, draw, compact) = shoal_outputs(&fixture, &routes, None, Some([18.0, 22.0]));
        assert!(draw.viewport().canvas.is_none());
        let a = Document::parse(&parity).unwrap();
        let b = Document::parse(&compact).unwrap();
        compare_viewport(&a, &b);
        compare_geometry(&a, &b, 2.0);
        compare_markers(&a, &b);
        compare_text(&a, &draw);
        let api = draw
            .groups()
            .iter()
            .find(|group| group.id.as_deref() == Some("api"))
            .unwrap();
        assert!(matches!(
            &api.items[0],
            DrawItem::Rect { paint, .. } if paint.stroke.is_some_and(|s| s.dash == Some([4.0, 3.0]))
        ));
        let rel0 = draw
            .groups()
            .iter()
            .find(|group| group.id.as_deref() == Some("c4-rel-0"))
            .unwrap();
        assert_eq!(
            rel0.interaction
                .as_ref()
                .and_then(|info| info.tooltip.as_deref()),
            Some("Calls \"API\"")
        );
        let (_, recorded_draw, recorded_compact) =
            shoal_outputs(&fixture, &routes, Some(&shafts), Some([18.0, 22.0]));
        assert_eq!(recorded_draw, draw);
        assert_eq!(recorded_compact, compact);
    }

    let mut rounded = shoal_clear_routes();
    rounded.relations[2].path = "M440 200 L300 200 A10 10 0 0 1 290 210 L290 260".to_owned();
    let fixture = shoal_fixture(
        shoal_model(),
        json!({"c4": {"wrap": false}}),
        None,
        adjust_shoal_layout,
    );
    let (_, draw, compact) = shoal_outputs(&fixture, &rounded, None, None);
    assert!(Document::parse(&compact).is_ok());
    let rel2 = draw
        .groups()
        .iter()
        .find(|group| group.id.as_deref() == Some("c4-rel-2"))
        .unwrap();
    assert!(matches!(
        &rel2.items[0],
        DrawItem::Path(path) if path.commands.iter().any(|cmd| matches!(cmd, DrawPathCommand::CubicTo { .. }))
    ));
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_caption_and_struck_title_cutouts_project_to_windowed_paths() {
    use kurbo::Shape as _;

    let fixture = shoal_fixture(
        shoal_model(),
        json!({"c4": {"wrap": false}}),
        None,
        adjust_shoal_layout,
    );
    let routes = crate::c4::C4RoutedGeometry {
        boundary_titles: vec![
            None,
            Some(crate::c4::C4RoutedBoundaryTitle {
                bounds: Rect::new(92.0, 190.0, 120.0, 210.0),
                struck: true,
            }),
        ],
        relations: vec![
            routed_relation(
                "c4-rel-0",
                "M0 100 L200 100",
                Some([100.0, 100.0]),
                None,
                Some(Rect::new(70.0, 90.0, 130.0, 110.0)),
            ),
            routed_relation("c4-rel-1", "M0 200 L100 200", None, None, None),
            routed_relation("c4-rel-2", "M0 300 L200 300", None, None, None),
        ],
    };
    let (parity, draw, compact) = shoal_outputs(&fixture, &routes, None, Some([16.0, 16.0]));
    let a = Document::parse(&parity).unwrap();
    let b = Document::parse(&compact).unwrap();
    compare_viewport(&a, &b);
    compare_text(&a, &draw);
    let group = |name| {
        draw.groups()
            .iter()
            .find(|group| group.id.as_deref() == Some(name))
            .unwrap()
    };
    let DrawItem::WindowedPath { window: w0, .. } = &group("c4-rel-0").items[0] else {
        panic!("expected windowed shaft for c4-rel-0");
    };
    assert_eq!(w0.cutouts.len(), 1);
    assert!(!w0.separate_markers);
    let DrawItem::WindowedPath { window: w1, .. } = &group("c4-rel-1").items[0] else {
        panic!("expected windowed shaft for c4-rel-1");
    };
    assert_eq!(w1.cutouts.len(), 1);
    assert!(w1.separate_markers);
    assert!(matches!(group("c4-rel-2").items[0], DrawItem::Path(_)));
    let clip_path = b
        .descendants()
        .find(|node| {
            node.has_tag_name("clipPath")
                && node
                    .first_element_child()
                    .and_then(|child| child.attribute("d"))
                    .is_some_and(|d| {
                        let region = BezPath::from_svg(d).unwrap();
                        region.winding((100.0, 100.0).into()) % 2 == 0
                            && region.winding((20.0, 100.0).into()) % 2 != 0
                    })
        })
        .expect("expected evenodd cutout clipPath for c4-rel-0");
    assert_eq!(
        clip_path
            .first_element_child()
            .unwrap()
            .attribute("clip-rule"),
        Some("evenodd")
    );
    assert!(b.descendants().any(|node| {
        node.has_tag_name("path")
            && node.attribute("aria-hidden") == Some("true")
            && node.attribute("marker-end").is_some()
    }));
}

#[cfg(feature = "layout-shoal")]
#[test]
fn native_shoal_markers_and_transparent_canvas_outlines_match_parity() {
    let routes = shoal_clear_routes();
    for style in [
        MarkerStyle::Classic,
        MarkerStyle::Open,
        MarkerStyle::Stealth,
    ] {
        let mut theme = flat_theme();
        theme.form.marker_style = style;
        let fixture = shoal_fixture(
            shoal_model(),
            json!({"c4": {"wrap": false}}),
            Some(&theme),
            adjust_shoal_layout,
        );
        let (parity, draw, compact) = shoal_outputs(&fixture, &routes, None, Some([16.0, 16.0]));
        let a = Document::parse(&parity).unwrap();
        let b = Document::parse(&compact).unwrap();
        compare_viewport(&a, &b);
        compare_geometry(&a, &b, theme.form.stroke_width);
        compare_markers(&a, &b);
        compare_text(&a, &draw);
        if style == MarkerStyle::Classic {
            let markers: Vec<_> = b
                .descendants()
                .filter(|node| node.has_tag_name("marker"))
                .collect();
            assert!(!markers.is_empty());
            for node in markers {
                assert_eq!(node.attribute("overflow"), Some("visible"));
                let child = node.first_element_child().unwrap();
                assert_eq!(child.attribute("stroke-linejoin"), Some("round"));
                assert_eq!(child.attribute("stroke-linecap"), None);
            }
        }
    }

    for style in [MarkerStyle::Classic, MarkerStyle::Stealth] {
        let mut theme = flat_theme();
        theme.form.marker_style = style;
        theme.form.edge_label_bg = EdgeLabelBackground::Transparent;
        let mut fixture = shoal_fixture(
            shoal_model(),
            json!({"c4": {"wrap": false}}),
            Some(&theme),
            adjust_shoal_layout,
        );
        fixture.canvas = Some(Color::TRANSPARENT);
        let (parity, draw, compact) = shoal_outputs(&fixture, &routes, None, Some([16.0, 16.0]));
        let a = Document::parse(&parity).unwrap();
        let b = Document::parse(&compact).unwrap();
        compare_viewport(&a, &b);
        compare_geometry(&a, &b, theme.form.stroke_width);
        compare_text(&a, &draw);
        if style == MarkerStyle::Classic {
            compare_markers(&a, &b);
        } else {
            let cased = b
                .descendants()
                .filter(|node| {
                    node.has_tag_name("marker")
                        && node.attribute("overflow") == Some("visible")
                        && node
                            .children()
                            .filter(|child| child.has_tag_name("path"))
                            .count()
                            == 2
                })
                .count();
            assert!(cased > 0, "expected cased canonical markers");
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_unsupported_and_malformed_inputs_fail_before_visit() {
    let assert_rejected =
        |fixture: &Fixture, context: &C4SvgContext<'_>, expected: &'static str| {
            let result = with_c4_compact_scene::<()>(
                &fixture.artifact,
                &fixture.model,
                fixture.config.as_value(),
                fixture.title,
                context,
                true,
                |_| panic!("unsupported Shoal scene visited"),
            );
            assert!(
                matches!(
                    result,
                    Err(Error::UnsupportedSvgOutputProfile {
                        profile: SvgOutputProfile::NativeCompact,
                        reason,
                    }) if reason == expected
                ),
                "expected {expected:?}, got {result:?}"
            );
        };

    let fixture = shoal_fixture(
        shoal_model(),
        json!({"c4": {"wrap": false}}),
        None,
        adjust_shoal_layout,
    );
    let work = meter();
    assert_rejected(&fixture, &fixture.context(&work), "C4 missing Shoal routes");

    let empty = crate::c4::C4RoutedGeometry {
        boundary_titles: Vec::new(),
        relations: Vec::new(),
    };
    assert_rejected(
        &fixture,
        &shoal_context(&fixture, &work, &empty, None, None),
        "C4 Shoal route count disagrees with layout",
    );

    let routes = shoal_clear_routes();
    assert_rejected(
        &fixture,
        &shoal_context(&fixture, &work, &routes, Some(&[]), None),
        "C4 Shoal route count disagrees with layout",
    );

    let rough = [Some("M0 0 L10 10".to_owned()), None, None];
    let rough_ctx =
        shoal_context(&fixture, &work, &routes, None, None).with_rough_centerlines(&rough);
    assert_rejected(&fixture, &rough_ctx, "C4 hand-drawn Shoal route");

    assert_rejected(
        &fixture,
        &shoal_context(&fixture, &work, &routes, None, Some([f64::NAN, 10.0])),
        "C4 non-finite geometry",
    );

    let mut bad_path = shoal_clear_routes();
    bad_path.relations[0].path = "M10".to_owned();
    assert_rejected(
        &fixture,
        &shoal_context(&fixture, &work, &bad_path, None, None),
        "C4 invalid Shoal relation path",
    );

    #[cfg(feature = "rough-svg")]
    {
        let hand_drawn = shoal_fixture(
            shoal_model(),
            json!({"look": "handDrawn", "c4": {"wrap": false}}),
            None,
            adjust_shoal_layout,
        );
        assert_rejected(
            &hand_drawn,
            &shoal_context(&hand_drawn, &work, &routes, None, None),
            "C4 non-classic look",
        );
    }

    let mut glow = flat_theme();
    glow.elevation = merman_theme_contract::v2::Elevation::Glow {
        color: Color::rgb(10, 20, 30),
        blur: 4.0,
        opacity: 0.5,
    };
    let elevated = shoal_fixture(
        shoal_model(),
        json!({"c4": {"wrap": false}}),
        Some(&glow),
        adjust_shoal_layout,
    );
    assert_rejected(
        &elevated,
        &shoal_context(&elevated, &work, &routes, None, None),
        "C4 Theme v2 elevation",
    );

    let mut auto_theme = flat_theme();
    auto_theme.form.edge_label_bg = EdgeLabelBackground::Auto;
    let mut transparent = shoal_fixture(
        shoal_model(),
        json!({"c4": {"wrap": false}}),
        Some(&auto_theme),
        |layout| {
            adjust_shoal_layout(layout);
            layout.rels[0].label.render_plan = Some(C4TextRenderPlan::RelationInk(Rect::new(
                -20.0, -6.0, 20.0, 6.0,
            )));
        },
    );
    transparent.canvas = Some(Color::TRANSPARENT);
    assert_rejected(
        &transparent,
        &shoal_context(&transparent, &work, &routes, None, None),
        "C4 Shoal stroked relation label",
    );

    let mut unlabeled = shoal_clear_routes();
    for relation in &mut unlabeled.relations {
        relation.label_origin = None;
        relation.label_reference = None;
        relation.shaft_cutout = None;
    }
    let ctx = shoal_context(&transparent, &work, &unlabeled, None, None);
    with_c4_compact_scene(
        &transparent.artifact,
        &transparent.model,
        transparent.config.as_value(),
        None,
        &ctx,
        true,
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn work_limits_and_cancellation_during_measurement_precede_visit() {
    struct CancelOnMeasure<'a>(&'a OperationControl);
    impl TextMeasurer for CancelOnMeasure<'_> {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            self.0.cancel();
            DeterministicTextMeasurer::default().measure(text, style)
        }
    }
    let fixture = Fixture::new(model("C4Context"), json!({}), None);
    let control = OperationControl::new();
    let work =
        OperationWorkMeter::new_with_control(RenderResourcePolicy::interactive(), control.clone());
    let measurer = CancelOnMeasure(&control);
    let context = fixture
        .context(&work)
        .with_legacy_boundary_measurer(&measurer);
    assert!(matches!(with_c4_compact_scene::<()>(
        &fixture.artifact, &fixture.model, fixture.config.as_value(), None, &context, true, |_| panic!("cancelled scene was visited"),
    ), Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit));
    assert!(
        matches!(fixture.project::<()>(&work, |_| panic!("pre-cancelled scene was visited")), Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
    );
    let limit = OperationWorkMeter::new(
        RenderResourcePolicy::interactive()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 10)
            .unwrap(),
    );
    assert!(
        matches!(fixture.project::<()>(&limit, |_| panic!("over-budget scene was visited")), Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units")
    );
}
