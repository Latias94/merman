use base64::{Engine as _, engine::general_purpose::STANDARD};
use kurbo::{Affine, BezPath, Line, ParamCurve, ParamCurveNearest, PathSeg, Point, Rect};
use merman_core::{MermaidEngine, ParseOptions};
use roxmltree::{Document, Node};
use std::str::FromStr;

use crate::environment::RenderEnvironment;
use crate::model::{ArchitectureDiagramLayout, LayoutPoint};
use crate::svg::SvgRenderOptions;
use crate::theme::{BuiltinPreset, NativeTheme, ThemeCompiler};
use crate::{LayoutAdaptation, LayoutOptions, family};

fn render(source: &str) -> (ArchitectureDiagramLayout, String) {
    render_with_theme(source, None)
}

fn render_with_theme(
    source: &str,
    theme: Option<NativeTheme>,
) -> (ArchitectureDiagramLayout, String) {
    render_configured(
        &format!("---\nconfig:\n  layout: shoal\n---\n{source}"),
        theme,
    )
}

fn render_configured(
    source: &str,
    theme: Option<NativeTheme>,
) -> (ArchitectureDiagramLayout, String) {
    render_with_options(source, theme, &LayoutOptions::headless_svg_defaults())
}

fn render_with_options(
    source: &str,
    theme: Option<NativeTheme>,
    options: &LayoutOptions,
) -> (ArchitectureDiagramLayout, String) {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let environment = RenderEnvironment::deterministic();
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme),
        None => environment.begin_session(),
    }
    .unwrap();
    let artifact = family::prepare(&parsed, options, session).unwrap();
    let json = artifact.layout_json().unwrap();
    let layout = serde_json::from_value(json["layout"]["ArchitectureDiagram"].clone()).unwrap();
    let svg = artifact
        .render_svg(&SvgRenderOptions::default(), &Default::default())
        .unwrap();
    (layout, svg.svg().to_owned())
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_replays_saved_order_by_service_id() {
    let render = |source, previous| {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let opts = LayoutOptions::default().with_shoal_layout_frame(previous);
        let artifact = family::prepare(&parsed, &opts, session).unwrap();
        let svg = artifact
            .render_svg(&SvgRenderOptions::default(), &Default::default())
            .unwrap();
        svg.shoal_layout_frame().unwrap()
    };
    let before = "---\nconfig:\n  layout: shoal\n---\narchitecture-beta\nservice a(server)[A]\nservice b(server)[B]\n";
    let after = "---\nconfig:\n  layout: shoal\n---\narchitecture-beta\nservice b(server)[B]\nservice a(server)[New A]\n";
    let first = render(before, None);
    let cold = render(after, None);
    let saved = serde_json::to_value(first.as_ref()).unwrap();
    let saved = std::sync::Arc::new(serde_json::from_value(saved).unwrap());
    let replay = render(after, Some(saved));
    let rank = |frame: &crate::ShoalLayoutFrame, id| frame.nodes.get(id).unwrap().rank;
    assert!(rank(&cold, "a") > rank(&cold, "b"));
    assert!(rank(&replay, "a") < rank(&replay, "b"));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_view_box_contains_the_exterior_stroke_and_resolves_gradient() {
    let source = r#"---
config:
  layout: shoal
  architecture:
    padding: 0
  themeVariables:
    archEdgeWidth: 180px
    useGradient: true
---
architecture-beta
service a(server)[A]
service b(server)[B]
a:T -- T:b
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let svg = family::prepare(&parsed, &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&SvgRenderOptions::default(), &Default::default())
        .unwrap();
    let svg = svg.svg();
    let doc = Document::parse(svg).unwrap();
    let view_box: svgtypes::ViewBox = doc
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .parse()
        .unwrap();
    let path = element(&doc, "edge", "edge-0");
    let outer_y = shaft(path)
        .iter()
        .map(|leg| leg.p0.y.min(leg.p1.y))
        .fold(f64::INFINITY, f64::min);
    assert!(view_box.y <= outer_y - 90.0 + 1e-6);
    let id = doc.root_element().attribute("id").unwrap();
    let gradient = format!("{id}-gradient");
    assert!(svg.contains(&format!("url(#{gradient})")));
    assert!(doc.descendants().any(|node| {
        node.has_tag_name("linearGradient") && node.attribute("id") == Some(gradient.as_str())
    }));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_view_box_contains_neo_stroke_and_shadow_at_zero_padding() {
    let source = r#"---
config:
  layout: shoal
  theme: neo
  architecture: {padding: 0}
  themeVariables: {archGroupBorderWidth: 12px}
---
architecture-beta
group network
service api(server) in network
"#;
    let (_, svg) = render_configured(source, None);
    let doc = Document::parse(&svg).unwrap();
    let group = element(&doc, "cluster", "network");
    assert_eq!(
        group.parent_element().unwrap().attribute("data-look"),
        Some("neo")
    );
    let group_ink = rect(group).inflate(6.0, 6.0);
    let css = doc
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|style| style.text())
        .unwrap();
    assert!(css.contains("filter:drop-shadow( 0px 1px 2px"));
    let ink = group_ink.inset(kurbo::Insets::new(6.0, 5.0, 6.0, 7.0));
    assert_contains_rect(root_view_box(&doc), ink);
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_view_box_uses_translated_icon_viewports() {
    use crate::svg::{IconPack, IconRegistry};

    let pack = br##"{
        "prefix":"asset", "width":16, "height":16,
        "icons":{"tile":{"body":"<g transform=\"translate(-48 -48)\"><rect data-icon=\"tile\" width=\"112\" height=\"112\" fill=\"#000\"/></g>"}}
    }"##;
    let registry = IconRegistry::from_packs([IconPack::new(pack)]).unwrap();
    let source = r#"---
config:
  layout: shoal
  architecture: {iconSize: 24, padding: 20}
  themeVariables: {archGroupBorderWidth: 10px}
---
architecture-beta
group fleet(asset:tile)
service outside(asset:tile)
service authored "Ops" in fleet
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .with_icon_registry(registry)
        .begin_session()
        .unwrap();
    let rendered = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = Document::parse(rendered.svg()).unwrap();
    let icons: Vec<_> = doc
        .descendants()
        .filter(|node| {
            node.has_tag_name("svg")
                && node.parent_element().is_some()
                && node
                    .descendants()
                    .any(|child| child.attribute("data-icon") == Some("tile"))
        })
        .collect();
    assert_eq!(icons.len(), 2);
    let authored = doc
        .descendants()
        .find(|node| node.has_tag_name("foreignObject"))
        .unwrap();
    let viewport = |node: Node<'_, '_>| {
        let to_world = node
            .ancestors()
            .fold(Affine::IDENTITY, |local, parent| transform(parent) * local);
        to_world.transform_rect_bbox(Rect::new(
            0.0,
            0.0,
            number(node, "width"),
            number(node, "height"),
        ))
    };
    let group = rect(element(&doc, "cluster", "fleet")).inflate(5.0, 5.0);
    let ink = group
        .union(viewport(authored))
        .union(viewport(icons[0]))
        .union(viewport(icons[1]));
    let expected = ink.inflate(20.0, 20.0);
    let actual = root_view_box(&doc);
    assert_contains_rect(actual, expected);
    assert_contains_rect(expected, actual);
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_places_diagram_title_above_exterior_edge_ink() {
    use crate::environment::TextMeasurementPhase;
    use merman_render_core::text::{
        TextMeasurer, TextStyle, svg_text_vertical_extents_px, svg_title_bbox_vertical_extents_px,
    };

    let title = "Request & response paths across the public gateway and the internal service \
                 network from the client and the load balancer to the regional data store";
    let diagram = |heading: &str| {
        render_configured(
            &format!(
                r#"---
config:
  layout: shoal
  architecture:
    padding: 0
  themeVariables:
    archEdgeWidth: 180px
---
architecture-beta
{heading}accTitle: System overview
accDescr: Routes into the network
service a(server)[A]
service b(server)[B]
a:T -- T:b
"#
            ),
            None,
        )
        .1
    };
    let svg = diagram(&format!("title {title}\n"));
    let doc = Document::parse(&svg).unwrap();
    let root = doc.root_element();
    let a11y_title = root
        .children()
        .find(|node| node.has_tag_name("title"))
        .unwrap();
    assert_eq!(a11y_title.text(), Some("System overview"));
    assert_eq!(
        root.attribute("aria-labelledby"),
        a11y_title.attribute("id")
    );
    let a11y_descr = root
        .children()
        .find(|node| node.has_tag_name("desc"))
        .unwrap();
    assert_eq!(a11y_descr.text(), Some("Routes into the network"));
    assert_eq!(
        root.attribute("aria-describedby"),
        a11y_descr.attribute("id")
    );
    let heading = root
        .children()
        .find(|node| node.has_tag_name("text") && node.text() == Some(title))
        .expect("visible Architecture diagram title");

    let env = RenderEnvironment::deterministic();
    let session = env.begin_session().unwrap();
    let measurer = session.text_measurer(TextMeasurementPhase::SvgBBox);
    let style = TextStyle {
        font_family: heading.attribute("font-family").map(str::to_owned),
        font_size: number(heading, "font-size"),
        font_weight: heading.attribute("font-weight").map(str::to_owned),
        ..TextStyle::default()
    };
    let (left, right) = measurer.measure_svg_title_bbox_x(title, &style);
    assert!((number(heading, "textLength") - left - right).abs() < 1e-6);
    assert_eq!(heading.attribute("lengthAdjust"), Some("spacingAndGlyphs"));
    let (ascent, descent) = svg_text_vertical_extents_px(
        &measurer,
        title,
        &style,
        svg_title_bbox_vertical_extents_px(&style),
    );
    let (x, y) = (number(heading, "x"), number(heading, "y"));
    let view_box: svgtypes::ViewBox = root.attribute("viewBox").unwrap().parse().unwrap();
    let outer_y = shaft(element(&doc, "edge", "edge-0"))
        .iter()
        .map(|leg| leg.p0.y.min(leg.p1.y))
        .fold(f64::INFINITY, f64::min);
    assert!(
        y + descent < outer_y - 90.0,
        "heading overlaps the exterior stroke"
    );
    assert!(view_box.y <= y - ascent + 1e-6);
    assert!(view_box.x <= x - left + 1e-6);
    assert!(view_box.x + view_box.w >= x + right - 1e-6);
    let body = diagram("");
    let body_box: svgtypes::ViewBox = Document::parse(&body)
        .unwrap()
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        view_box.w > body_box.w,
        "long heading must extend the viewport"
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_fit_width_wraps_body_and_frontmatter_titles() {
    let title = "Public gateway and the internal service network from the client & the load \
                 balancer to the regional data store and its asynchronous workers";
    let options = LayoutOptions::headless_svg_defaults()
        .with_container_size(320.0, 600.0)
        .with_adaptation(LayoutAdaptation::FitWidth);
    for (frontmatter, body) in [
        (None, Some(title)),
        (Some(title), None),
        (Some("Alternate title from YAML"), Some(title)),
    ] {
        let frontmatter = frontmatter.map_or_else(String::new, |text| format!("title: '{text}'\n"));
        let body = body.map_or_else(String::new, |text| format!("title {text}\n"));
        let source = format!(
            "---\n{frontmatter}config:\n  layout: shoal\n  architecture: {{padding: 40}}\n---\n\
             architecture-beta\n{body}accTitle: System overview\n\
             accDescr: Routes into the network\nservice api(server)[API]\n"
        );
        let (_, svg) = render_with_options(&source, None, &options);
        let doc = Document::parse(&svg).unwrap();
        let root = doc.root_element();
        let mut headings = root
            .children()
            .filter(|node| node.attribute("class") == Some("architectureDiagramTitleText"));
        let heading = headings.next().expect("visible diagram title");
        assert!(headings.next().is_none());
        assert_eq!(heading.attribute("text-anchor"), Some("middle"));
        let rows: Vec<_> = heading
            .children()
            .filter(|row| row.has_tag_name("tspan"))
            .collect();
        assert!(rows.len() > 1, "title should wrap at the requested width");
        let row_text: Vec<_> = rows.iter().map(|row| row.text().unwrap()).collect();
        assert_eq!(row_text.join(" "), title);

        let view_box: svgtypes::ViewBox = root.attribute("viewBox").unwrap().parse().unwrap();
        assert!(view_box.w <= 320.0 + 1e-6, "{view_box:?}");
        assert!((number(heading, "x") - view_box.x - view_box.w / 2.0).abs() < 1e-6);
        for row in &rows {
            assert_eq!(row.attribute("x"), heading.attribute("x"));
            assert_eq!(row.attribute("lengthAdjust"), Some("spacingAndGlyphs"));
            assert!(number(*row, "textLength") <= 240.0 + 1e-6);
            assert!(number(*row, "y") > view_box.y);
        }
        assert!(
            rows.windows(2)
                .all(|pair| number(pair[0], "y") < number(pair[1], "y"))
        );
        for (tag, attribute, expected) in [
            ("title", "aria-labelledby", "System overview"),
            ("desc", "aria-describedby", "Routes into the network"),
        ] {
            let a11y = root.children().find(|node| node.has_tag_name(tag)).unwrap();
            assert_eq!(a11y.text(), Some(expected));
            assert_eq!(root.attribute(attribute), a11y.attribute("id"));
        }
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_fit_width_reserves_theme_canvas_padding_for_title() {
    let title = "Public gateway and the internal service network from the client and the load \
                 balancer to the regional data store and its asynchronous workers";
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_json(
                br#"{"schema_version":2,"extends":"blueprint","appearances":{"dark":{"canvas":{"padding_px":24}}}}"#,
                None,
            )
            .unwrap(),
    );
    let source = format!(
        "---\ntitle: '{title}'\nconfig:\n  layout: shoal\n  architecture: {{padding: 40}}\n---\n\
         architecture-beta\nservice api(server)[API]\n"
    );
    for adaptation in [LayoutAdaptation::FitWidth, LayoutAdaptation::None] {
        let options = LayoutOptions::headless_svg_defaults()
            .with_container_size(320.0, 600.0)
            .with_adaptation(adaptation);
        let (_, svg) = render_with_options(&source, Some(theme.clone()), &options);
        let doc = Document::parse(&svg).unwrap();
        let root = doc.root_element();
        let heading = root
            .children()
            .find(|node| node.attribute("class") == Some("architectureDiagramTitleText"))
            .expect("visible diagram title");
        if adaptation == LayoutAdaptation::None {
            assert_eq!(heading.text(), Some(title));
            assert!(!heading.children().any(|row| row.is_element()));
            continue;
        }

        let rows: Vec<_> = heading
            .children()
            .filter(|row| row.has_tag_name("tspan"))
            .collect();
        assert!(rows.len() > 1);
        let row_text: Vec<_> = rows.iter().map(|row| row.text().unwrap()).collect();
        assert_eq!(row_text.join(" "), title);
        let view_box: svgtypes::ViewBox = root.attribute("viewBox").unwrap().parse().unwrap();
        let widest = rows
            .iter()
            .map(|&row| number(row, "textLength"))
            .fold(0.0_f64, f64::max);
        assert!(widest <= 192.0 + 1e-6, "widest title row: {widest}");
        assert!(view_box.w <= 320.0 + 1e-6, "{view_box:?}");
        assert!(view_box.w - widest >= 128.0 - 1e-6, "{view_box:?}");
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_renders_a_title_without_services() {
    for (source, title) in [
        (
            "---\nconfig: {layout: shoal}\n---\narchitecture-beta\ntitle Service < 2 & map\n",
            "Service < 2 & map",
        ),
        (
            "---\ntitle: 'Service &lt; 2 &amp; map'\nconfig: {layout: shoal}\n---\narchitecture-beta\n",
            "Service &lt; 2 &amp; map",
        ),
    ] {
        let (_, svg) = render_configured(source, None);
        let doc = Document::parse(&svg).unwrap();
        let root = doc.root_element();
        assert!(
            root.children()
                .any(|node| { node.has_tag_name("text") && node.text() == Some(title) }),
            "missing title for {source:?}"
        );
        assert!(root.attribute("aria-labelledby").is_none());
        let view_box: svgtypes::ViewBox = root.attribute("viewBox").unwrap().parse().unwrap();
        assert!(view_box.w > 0.0 && view_box.h > 0.0);
    }
}

#[cfg(feature = "layout-cytoscape")]
#[test]
fn architecture_cytoscape_preserves_mermaid_diagram_title_parity() {
    let source = "architecture-beta\naccTitle: System overview\nservice api(server)[API]\n";
    let (_, baseline) = render_configured(source, None);
    let (_, with_titles) = render_configured(
        &format!("---\ntitle: Frontmatter heading\n---\n{source}title Body heading\n"),
        None,
    );
    assert_eq!(with_titles, baseline);
}

fn element<'a, 'i>(doc: &'a Document<'i>, kind: &str, id: &str) -> Node<'a, 'i> {
    doc.descendants()
        .find(|node| {
            node.attribute("data-et") == Some(kind) && node.attribute("data-id") == Some(id)
        })
        .unwrap_or_else(|| panic!("missing Architecture {kind} {id}"))
}

fn transform(node: Node<'_, '_>) -> Affine {
    let Some(transform) = node.attribute("transform") else {
        return Affine::IDENTITY;
    };
    let transform = svgtypes::Transform::from_str(transform).unwrap();
    Affine::new([
        transform.a,
        transform.b,
        transform.c,
        transform.d,
        transform.e,
        transform.f,
    ])
}

fn number(node: Node<'_, '_>, key: &str) -> f64 {
    node.attribute(key).unwrap().parse().unwrap()
}

fn root_view_box(doc: &Document<'_>) -> Rect {
    let view: svgtypes::ViewBox = doc
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .parse()
        .unwrap();
    Rect::new(view.x, view.y, view.x + view.w, view.y + view.h)
}

fn assert_contains_rect(view: Rect, ink: Rect) {
    let tolerated = view.inflate(1e-6, 1e-6);
    assert_eq!(tolerated.union(ink), tolerated, "{view:?} clips {ink:?}");
}

fn shaft(node: Node<'_, '_>) -> Vec<Line> {
    BezPath::from_svg(node.attribute("d").unwrap())
        .unwrap()
        .segments()
        .map(|seg| {
            let PathSeg::Line(leg) = seg else {
                panic!("Architecture shaft must be orthogonal")
            };
            assert!(leg.p0.x == leg.p1.x || leg.p0.y == leg.p1.y, "{leg:?}");
            leg
        })
        .collect()
}

fn contacts(node: Node<'_, '_>) -> Vec<Point> {
    let json = STANDARD
        .decode(node.attribute("data-points").unwrap())
        .unwrap();
    serde_json::from_slice::<Vec<LayoutPoint>>(&json)
        .unwrap()
        .into_iter()
        .map(|p| Point::new(p.x, p.y))
        .collect()
}

const GEOMETRY_EPSILON: f64 = 1e-7;

fn near(a: Point, b: Point) -> bool {
    a.distance(b) < GEOMETRY_EPSILON
}

fn junction_body<'a, 'i>(junction: Node<'a, 'i>) -> Node<'a, 'i> {
    junction
        .descendants()
        .find(|node| node.has_tag_name("rect"))
        .unwrap()
}

fn junction_dot(junction: Node<'_, '_>) -> (Point, f64) {
    let body = junction_body(junction);
    assert_eq!(body.attribute("fill-opacity"), None);
    assert!(body.attribute("fill").is_some_and(|fill| fill != "none"));
    let radius = number(body, "rx");
    assert!((2.0..=4.0).contains(&radius), "junction radius {radius}");
    assert_eq!(number(body, "width"), 2.0 * radius);
    assert_eq!(number(body, "height"), 2.0 * radius);
    (transform(junction) * Point::new(radius, radius), radius)
}

fn check_left_icon_contact(service: Node<'_, '_>, point: Point) {
    let body = service
        .descendants()
        .find(|node| node.has_tag_name("svg"))
        .unwrap();
    let top = transform(service) * Point::ZERO;
    let bottom = transform(service) * Point::new(0.0, number(body, "height"));
    assert!(
        (point.x - top.x).abs() < GEOMETRY_EPSILON && (top.y..=bottom.y).contains(&point.y),
        "expected {point:?} on the left face of {:?}",
        service.attribute("data-id")
    );
}

fn vertical(leg: Line) -> bool {
    leg.p0.x == leg.p1.x
}

fn rect(node: Node<'_, '_>) -> Rect {
    let x = number(node, "x");
    let y = number(node, "y");
    Rect::new(x, y, x + number(node, "width"), y + number(node, "height"))
}

fn check_comb_corner_guards(legs: &[Line], points: &[Point]) {
    for (index, bend) in legs.windows(2).enumerate() {
        let (incoming, outgoing) = (bend[0], bend[1]);
        if vertical(incoming) == vertical(outgoing) {
            continue;
        }
        // Guard points sit strictly inside the straight legs on both sides of the bend.
        assert!(
            index > 0
                && vertical(legs[index - 1]) == vertical(incoming)
                && legs
                    .get(index + 2)
                    .is_some_and(|&next| vertical(next) == vertical(outgoing)),
            "expected two corner guards in the SVG at {:?}",
            incoming.end()
        );
        for guard in [incoming.start(), outgoing.end()] {
            assert!(points.iter().any(|&point| near(point, guard)), "{guard:?}");
        }
    }
}

fn check_both_arrows(path: Node<'_, '_>, first: Point, last: Point) {
    let legs = shaft(path);
    let arrows: Vec<_> = path
        .parent_element()
        .unwrap()
        .children()
        .filter(|node| node.has_tag_name("polygon"))
        .collect();
    assert_eq!(arrows.len(), 2);
    for (arrow, (tip, base)) in arrows
        .into_iter()
        .zip([(first, legs[0].start()), (last, legs.last().unwrap().end())])
    {
        check_arrow(arrow, tip, base);
    }
}

fn check_arrow(arrow: Node<'_, '_>, tip: Point, base: Point) {
    let vertices: Vec<_> = svgtypes::PointsParser::from(arrow.attribute("points").unwrap())
        .map(|(x, y)| transform(arrow) * Point::new(x, y))
        .collect();
    assert_eq!(vertices.len(), 3);
    assert_eq!(
        vertices.iter().filter(|&&vertex| near(vertex, tip)).count(),
        1
    );
    let mut base_points = vertices.into_iter().filter(|&point| !near(point, tip));
    assert!(near(
        base_points
            .next()
            .unwrap()
            .midpoint(base_points.next().unwrap()),
        base
    ));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_separates_perpendicular_junction_markers() {
    let (layout, svg) = render(
        "architecture-beta\n\
         service api(server)[API]\n\
         service auth(server)[Auth]\n\
         service worker(server)[Worker]\n\
         junction hub\n\
         api:R <--> L:hub\n\
         hub:T <-- B:auth\n\
         hub:R -- L:worker\n",
    );
    let doc = Document::parse(&svg).unwrap();
    let (center, radius) = junction_dot(element(&doc, "node", "hub"));
    let incoming = element(&doc, "edge", "edge-0");
    let reverse = element(&doc, "edge", "edge-1");
    let onward = element(&doc, "edge", "edge-2");
    let incoming_points = contacts(incoming);
    let left = *incoming_points.last().unwrap();
    let top = contacts(reverse)[0];
    let right = contacts(onward)[0];

    assert!(near(left, Point::new(center.x - radius, center.y)));
    assert!(near(top, Point::new(center.x, center.y - radius)));
    assert!(near(right, Point::new(center.x + radius, center.y)));
    let layout_tip = layout.edges[0].points.last().unwrap();
    assert!(near(left, Point::new(layout_tip.x, layout_tip.y)));
    check_both_arrows(incoming, incoming_points[0], left);
    let arrow = reverse
        .parent_element()
        .unwrap()
        .children()
        .find(|node| node.has_tag_name("polygon"))
        .unwrap();
    check_arrow(arrow, top, shaft(reverse)[0].start());
    assert!(near(shaft(onward)[0].start(), right));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_separates_large_markers_on_the_same_junction_face() {
    let (_, svg) = render_configured(
        "---\nconfig:\n  layout: shoal\n  architecture:\n    iconSize: 240\n---\n\
         architecture-beta\n\
         service first[First]\n\
         service second[Second]\n\
         junction join\n\
         first:R -[Events]-> L:join\n\
         second:R -[Retries]-> L:join\n",
        None,
    );
    let doc = Document::parse(&svg).unwrap();
    let junction = element(&doc, "node", "join");
    let body = junction_body(junction);
    let radius = number(body, "rx");
    let height = number(body, "height");
    let left = transform(junction) * Point::ORIGIN;
    let [first, second] = ["edge-0", "edge-1"].map(|id| {
        let path = element(&doc, "edge", id);
        let arrow = path.next_sibling_element().unwrap();
        assert!(arrow.has_tag_name("polygon"));
        let tip = *contacts(path).last().unwrap();
        assert!((tip.x - left.x).abs() < GEOMETRY_EPSILON);
        assert!(
            (left.y + radius - GEOMETRY_EPSILON..=left.y + height - radius + GEOMETRY_EPSILON)
                .contains(&tip.y)
        );
        check_arrow(arrow, tip, shaft(path).last().unwrap().end());

        let transform = transform(arrow);
        let [top, bottom] = svgtypes::PointsParser::from(arrow.attribute("points").unwrap())
            .map(|(x, y)| (transform * Point::new(x, y)).y)
            .fold([f64::INFINITY, f64::NEG_INFINITY], |[top, bottom], y| {
                [top.min(y), bottom.max(y)]
            });
        assert!((bottom - top - 40.0).abs() < GEOMETRY_EPSILON);
        top..bottom
    });
    assert!(
        first.end < second.start || second.end < first.start,
        "incoming arrow triangles overlap: {first:?} and {second:?}"
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_shows_four_way_splits_and_marked_elbows() {
    let (_, svg) = render(
        "architecture-beta\n\
         service input(server)\n\
         service upper(server)\n\
         service peer(server)\n\
         service output(server)\n\
         junction split\n\
         junction elbow\n\
         junction through\n\
         input:R --> L:split\n\
         split:T --> B:upper\n\
         split:R --> L:peer\n\
         split:B -[sync]-> T:elbow\n\
         elbow:R -- L:through\n\
         through:R --> L:output\n",
    );
    let doc = Document::parse(&svg).unwrap();
    let (split, split_radius) = junction_dot(element(&doc, "node", "split"));
    let (elbow, elbow_radius) = junction_dot(element(&doc, "node", "elbow"));
    let through = element(&doc, "node", "through");
    let body = junction_body(through);
    assert_eq!(body.attribute("fill-opacity"), Some("0"));
    assert_eq!((number(body, "width"), number(body, "height")), (0.0, 0.0));
    let through_center = transform(through) * Point::ORIGIN;

    let route = |index| element(&doc, "edge", &format!("edge-{index}"));
    let points: Vec<_> = (0..6).map(|index| contacts(route(index))).collect();
    for (actual, expected) in [
        (
            *points[0].last().unwrap(),
            Point::new(split.x - split_radius, split.y),
        ),
        (points[1][0], Point::new(split.x, split.y - split_radius)),
        (points[2][0], Point::new(split.x + split_radius, split.y)),
        (points[3][0], Point::new(split.x, split.y + split_radius)),
        (
            *points[3].last().unwrap(),
            Point::new(elbow.x, elbow.y - elbow_radius),
        ),
        (points[4][0], Point::new(elbow.x + elbow_radius, elbow.y)),
        (*points[4].last().unwrap(), through_center),
        (points[5][0], through_center),
    ] {
        assert!(near(actual, expected), "contact {actual:?} vs {expected:?}");
    }
    assert!(near(shaft(route(4)).last().unwrap().end(), through_center));
    assert!(near(shaft(route(5))[0].start(), through_center));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_fit_width_turns_a_continuous_point_junction_chain() {
    let source = "---\nconfig: {layout: shoal}\n---\n\
        architecture-beta\n\
        group g1(cloud)[Edge]\n\
          service e1(internet)[CDN] in g1\n\
        group g2(server)[Core]\n\
          service c1(server)[API] in g2\n\
          junction j1 in g2\n\
          junction j2 in g2\n\
          service c2(server)[Worker] in g2\n\
        group g3(database)[Data]\n\
          service d1(database)[PG] in g3\n\
        group g4(disk)[Archive]\n\
          service a1(disk)[S3] in g4\n\
        group g5(cloud)[Ops]\n\
          service o1(server)[Metrics] in g5\n\
        e1:R -[https]-> L:c1\n\
        c1:R -- L:j1\n\
        j1:R -- L:j2\n\
        j2:R -- L:c2\n\
        c2:R -[sql]-> L:d1\n\
        d1:R -[dump]-> L:a1\n\
        c1:T -[self]-> R:c1\n";
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Blueprint, None)
        .unwrap();
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(240.0, 600.0);
    let (layout, svg) = render_with_options(source, Some(NativeTheme::new(theme)), &options);
    let doc = Document::parse(&svg).unwrap();
    let [first, second] = ["j1", "j2"].map(|id| {
        let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
        assert_eq!((node.width, node.height), (0.0, 0.0));
        let junction = element(&doc, "node", id);
        let body = junction_body(junction);
        assert!(body.attribute("id").unwrap().ends_with(id));
        assert_eq!((number(body, "width"), number(body, "height")), (0.0, 0.0));
        let center = transform(junction) * Point::ORIGIN;
        assert!(near(center, Point::new(node.x, node.y)));
        center
    });
    assert!(first.y < second.y);
    let [entry, middle, exit] =
        ["edge-1", "edge-2", "edge-3"].map(|id| shaft(element(&doc, "edge", id)));
    assert!(near(middle[0].start(), first));
    assert!(near(middle.last().unwrap().end(), second));
    for leg in middle {
        assert!((leg.p0.x - first.x).abs() < GEOMETRY_EPSILON);
        assert!((leg.p1.x - first.x).abs() < GEOMETRY_EPSILON);
        assert!(leg.p0.y < leg.p1.y);
    }
    let entry_end = entry.last().unwrap();
    let exit_start = exit.first().unwrap();
    assert!(near(entry_end.end(), first) && entry_end.p0.y < first.y);
    assert!(near(exit_start.start(), second) && exit_start.p1.y > second.y);
    assert!(entry[0].p1.x > entry[0].p0.x);
    let exit_end = exit.last().unwrap();
    assert!(exit_end.p1.x > exit_end.p0.x);
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_emits_authored_endpoints_for_painted_junction_wires() {
    let (_, svg) = render(
        "architecture-beta\n\
         group vpc[Production]\n\
         service gateway(server)[Gateway] in vpc\n\
         junction bus in vpc\n\
         service sink(disk)[Archive]\n\
         gateway:R -[dispatch]-> L:bus\n\
         bus{group}:R -[replicate]-> L:sink\n",
    );
    let doc = Document::parse(&svg).unwrap();
    let (center, _) = junction_dot(element(&doc, "node", "bus"));
    let edge = element(&doc, "edge", "edge-1");
    assert_eq!(edge.attribute("data-source"), Some("bus"));
    assert_eq!(edge.attribute("data-target"), Some("sink"));
    assert!(!near(contacts(edge)[0], center));
    assert!(shaft(edge).iter().any(|leg| near(leg.start(), center)));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_keeps_the_top_corridor_level_past_a_taller_service_caption() {
    let (_, svg) = render_configured(
        "---\nconfig:\n  layout: shoal\n  theme: dark\n---\n\
         architecture-beta\n\
         group app[Application]\n\
         service api(server)[API] in app\n\
         service worker(server)[Worker<br/>Second] in app\n\
         service store(disk)[Storage]\n\
         api:R --> L:worker\n\
         worker:R --> L:store\n\
         api:T --> B:store\n",
        None,
    );
    let doc = Document::parse(&svg).unwrap();
    let app = rect(element(&doc, "cluster", "app"));
    let worker_top = (transform(element(&doc, "node", "worker")) * Point::ZERO).y;
    let route = element(&doc, "edge", "edge-2");
    let points = contacts(route);
    let border = points
        .iter()
        .find(|point| (point.x - app.x1).abs() < GEOMETRY_EPSILON)
        .unwrap();
    let legs = shaft(route);
    assert!(border.y < worker_top - 6.0);
    assert!(
        legs.iter()
            .filter(|leg| !vertical(**leg) && leg.start().x < app.x1 - GEOMETRY_EPSILON)
            .all(|leg| (leg.start().y - border.y).abs() < GEOMETRY_EPSILON),
        "top corridor must meet the group border on one level: {legs:?}",
    );
    assert!(legs.iter().all(|leg| !near(leg.start(), leg.end())));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_packs_the_empty_group_against_its_own_scope() {
    let (_, svg) = render(
        "architecture-beta\n\
         group outer(cloud)[Outer Zone]\n\
         group empty(server)[Empty Staging Group] in outer\n\
         group active(server)[Active Pool] in outer\n\
         service a(server)[Node A] in active\n\
         service b(server)[Node B] in active\n\
         service island(database)[Isolated DR Backup]\n\
         junction j1 in active\n\
         junction j2 in active\n\
         junction j3 in outer\n\
         a:R --> L:j1\n\
         j1:R -- L:j2\n\
         j2:R --> L:b\n\
         j2:B -- T:j3\n\
         j3:R --> L:island\n",
    );
    let doc = Document::parse(&svg).unwrap();
    let outer = rect(element(&doc, "cluster", "outer"));
    let active = rect(element(&doc, "cluster", "active"));
    let empty = rect(element(&doc, "cluster", "empty"));
    let gap = empty.y0 - active.y1;
    assert!((0.0..100.0).contains(&gap), "empty group gap {gap}");
    assert!(outer.contains(empty.origin()) && outer.contains(Point::new(empty.x1, empty.y1)));
    assert!(outer.y1 - empty.y1 < 100.0);
    let link = contacts(element(&doc, "edge", "edge-4"));
    assert!(link.iter().any(|point| {
        (point.x - outer.x1).abs() < GEOMETRY_EPSILON && (outer.y0..outer.y1).contains(&point.y)
    }));
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_mermaid_neo_dark_paints_group_and_service_surfaces() {
    let source = "---\nconfig:\n  layout: shoal\n  theme: neo-dark\n  htmlLabels: false\n---\n\
         architecture-beta\n\
         group core(cloud)[Core Platform]\n\
         service api(server)[Event Router] in core\n\
         service private \"Internal\" [Service]\n\
         service db(database)[Database] in core\n\
         api:R -[Write Stream<br/>v2]-> L:db\n";
    let (_, svg) = render_configured(source, None);
    let doc = Document::parse(&svg).unwrap();
    let service = element(&doc, "node", "api");
    let neo_service = service
        .children()
        .find(|node| node.attribute("data-look") == Some("neo"))
        .unwrap();
    assert_eq!(neo_service.attribute("class"), Some("node"));
    let tile = neo_service
        .children()
        .find(|node| node.has_tag_name("rect"))
        .unwrap();
    assert_eq!(tile.attribute("fill"), Some("#2a2020"));
    assert!(!service.descendants().any(|node| {
        node.attribute("style")
            .is_some_and(|style| style.contains("#087ebf"))
    }));
    let group = element(&doc, "cluster", "core").parent_element().unwrap();
    assert_eq!(group.attribute("class"), Some("cluster"));
    assert_eq!(group.attribute("data-look"), Some("neo"));
    assert!(!group.descendants().any(|node| node.has_tag_name("svg")));
    let gradient = doc
        .descendants()
        .find(|node| node.has_tag_name("linearGradient"))
        .unwrap();
    let css = doc
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    assert!(css.contains(&format!(
        "stroke:url(#{})",
        gradient.attribute("id").unwrap()
    )));
    element(&doc, "edge-label", "edge-0");

    let light = source.replace("theme: neo-dark", "theme: neo");
    let (_, light) = render_configured(&light, None);
    let light = Document::parse(&light).unwrap();
    let caption = element(&light, "node", "private")
        .descendants()
        .find(|node| node.attribute("class") == Some("node-icon-text"))
        .and_then(|node| node.first_element_child())
        .unwrap();
    assert!(
        caption
            .attribute("style")
            .unwrap()
            .contains("color:#333333;")
    );

    let classic = source.replace("theme: neo-dark", "theme: neo-dark\n  look: classic");
    let (_, classic) = render_configured(&classic, None);
    let classic = Document::parse(&classic).unwrap();
    assert!(
        !element(&classic, "node", "api")
            .descendants()
            .any(|node| node.attribute("data-look") == Some("neo"))
    );

    let native = ThemeCompiler::new()
        .compile_json(br#"{"schema_version":2,"extends":"studio"}"#, None)
        .unwrap();
    let (_, native_svg) = render_configured(source, Some(NativeTheme::new(native)));
    let native = Document::parse(&native_svg).unwrap();
    assert!(
        element(&native, "node", "api")
            .children()
            .any(|node| { node.attribute("class") == Some("architecture-native-service-card") })
    );
    assert!(
        !native
            .descendants()
            .any(|node| node.attribute("data-look") == Some("neo"))
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_paints_a_shared_crossbar_with_a_marked_leaf() {
    let (_, svg) = render(
        "architecture-beta\n\
         junction hub\n\
         service leaf0(server)\n\
         service leaf1(server)\n\
         service leaf2(server)\n\
         service leaf3(server)\n\
         service leaf4(server)\n\
         service leaf5(server)\n\
         align column leaf0 leaf1 leaf2 leaf3 leaf4 leaf5\n\
         hub:R --> L:leaf0\n\
         hub:R -- L:leaf1\n\
         hub:R -- L:leaf2\n\
         hub:R -- L:leaf3\n\
         hub:R -- L:leaf4\n\
         hub:R -- L:leaf5\n",
    );
    let doc = Document::parse(&svg).unwrap();
    assert_eq!(
        doc.descendants()
            .filter(|node| node.attribute("data-et") == Some("edge"))
            .count(),
        6
    );
    let diagram_id = doc.root_element().attribute("id").unwrap();
    let (center, radius) = junction_dot(element(&doc, "node", "hub"));
    let hub = Point::new(center.x + radius, center.y);
    let mut leaf_rows: Vec<f64> = Vec::new();
    let mut bars = Vec::new();
    for index in 0..6 {
        let leaf_id = format!("leaf{index}");
        let path = element(&doc, "edge", &format!("edge-{index}"));
        let id = format!("{diagram_id}-L_hub_{leaf_id}_0");
        assert!(path.has_tag_name("path"));
        assert_eq!(path.attribute("id"), Some(id.as_str()));
        assert!(
            ["marker-start", "marker-end"]
                .iter()
                .all(|&name| path.attribute(name).is_none())
        );
        let arrows: Vec<_> = path
            .parent_element()
            .unwrap()
            .children()
            .filter(|node| node.has_tag_name("polygon"))
            .collect();
        assert_eq!(arrows.len(), usize::from(index == 0));
        assert!(!path.parent_element().unwrap().children().any(|node| {
            node.has_tag_name("polyline") || node.attribute("data-et") == Some("edge-label")
        }));

        let legs = shaft(path);
        let first = legs.first().unwrap();
        let last = legs.last().unwrap();
        let points = contacts(path);
        let tip = *points.last().unwrap();
        assert!(
            near(first.start(), hub),
            "{id}: {:?} vs {hub:?}",
            first.start()
        );
        assert!(near(points[0], hub), "{id}: {:?} vs {hub:?}", points[0]);
        if let [arrow] = arrows.as_slice() {
            let vertices: Vec<_> = svgtypes::PointsParser::from(arrow.attribute("points").unwrap())
                .map(|(x, y)| transform(*arrow) * Point::new(x, y))
                .collect();
            assert!(vertices.iter().any(|&p| near(p, tip)), "{id}");
            let mut base = vertices.into_iter().filter(|&p| !near(p, tip));
            assert!(
                near(
                    base.next().unwrap().midpoint(base.next().unwrap()),
                    last.end()
                ),
                "{id}"
            );
        } else {
            assert!(near(last.end(), tip), "{id}");
        }
        check_left_icon_contact(element(&doc, "node", &leaf_id), tip);
        assert!(first.p0.x < first.p1.x && last.p0.x < last.p1.x, "{id}");
        assert!(
            legs.windows(2)
                .all(|leg| near(leg[0].end(), leg[1].start()))
        );
        check_comb_corner_guards(&legs, &points);

        assert!(
            leaf_rows
                .iter()
                .all(|&y| (y - tip.y).abs() > GEOMETRY_EPSILON)
        );
        leaf_rows.push(tip.y);
        // Only the vertical bar in the open corridor counts, even if the hub lead overlaps.
        bars.extend(
            legs.into_iter()
                .filter(|&leg| vertical(leg) && hub.x < leg.p0.x && leg.p0.x < tip.x)
                .map(|leg| (index, Rect::from_points(leg.p0, leg.p1))),
        );
    }
    assert!(
        bars.iter().enumerate().any(|(index, &(edge, bar))| {
            bars[..index].iter().any(|&(peer, other)| {
                edge != peer
                    && (bar.x0 - other.x0).abs() < GEOMETRY_EPSILON
                    && bar.y1.min(other.y1) - bar.y0.max(other.y0) > GEOMETRY_EPSILON
            })
        }),
        "expected two edge paths to share a positive length of the crossbar"
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_edge_ids_count_occurrences_per_ordered_pair() {
    let (_, svg) = render(
        "architecture-beta\nservice a(server)\nservice b(server)\n\
         a:R --> L:b\nb:L --> R:a\na:R --> L:b\n",
    );
    let doc = Document::parse(&svg).unwrap();
    let diagram_id = doc.root_element().attribute("id").unwrap();
    for (index, suffix) in ["a_b_0", "b_a_0", "a_b_1"].into_iter().enumerate() {
        let path = element(&doc, "edge", &format!("edge-{index}"));
        assert_eq!(
            path.attribute("id"),
            Some(format!("{diagram_id}-L_{suffix}").as_str())
        );
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_paints_full_routes_and_true_double_arrow_contacts() {
    let (layout, svg) = render(
        "architecture-beta\n\
         group outer[Network]\n\
         group inner[Application] in outer\n\
         service api[Application Gateway] in inner\n\
         service client(server)[Public client]\n\
         service store(database)[Cold storage] in inner\n\
         junction hub in outer\n\
         api:B <-[synchronize]-> L:store\n\
         api{group}:R <--> L:hub\n\
         hub:R <--> L:client\n",
    );
    let doc = Document::parse(&svg).unwrap();
    let inner = element(&doc, "cluster", "inner");
    let api = element(&doc, "node", "api");
    let hub = element(&doc, "node", "hub");
    let client = element(&doc, "node", "client");
    let store = element(&doc, "node", "store");
    let api_outline = api
        .descendants()
        .find(|node| node.has_tag_name("path"))
        .unwrap();
    let painted_outline =
        transform(api) * BezPath::from_svg(api_outline.attribute("d").unwrap()).unwrap();
    let api_route = element(&doc, "edge", "edge-0");
    let api_points = contacts(api_route);
    assert!(
        painted_outline
            .segments()
            .any(|segment| near(segment.start(), api_points[0])
                || segment.nearest(api_points[0], 1e-6).distance_sq < 1e-10)
    );
    let api_shaft = shaft(api_route);
    assert!(api_shaft.len() >= 2);
    assert_eq!(api_shaft[0].start().x, api_shaft[0].end().x);
    let store_lead = api_shaft.last().unwrap();
    assert_eq!(store_lead.start().y, store_lead.end().y);
    assert!(api_points.len() > 3);
    let store_tip = *api_points.last().unwrap();
    check_left_icon_contact(store, store_tip);
    check_both_arrows(api_route, api_points[0], store_tip);
    let label = element(&doc, "edge-label", "edge-0");
    assert_eq!(label.parent_element(), api_route.parent_element());
    assert!(
        label
            .descendants()
            .any(|node| node.is_text() && node.text() == Some("synchronize"))
    );

    let group_route = element(&doc, "edge", "edge-1");
    assert_eq!(group_route.attribute("data-source"), Some("inner"));
    assert_eq!(group_route.attribute("data-target"), Some("hub"));
    let group_points = contacts(group_route);
    let (center, radius) = junction_dot(hub);
    let left = Point::new(center.x - radius, center.y);
    let right = Point::new(center.x + radius, center.y);
    let group_rect = rect(inner);
    assert!((group_points[0].x - group_rect.x1).abs() < 1e-7);
    assert!((group_rect.y0..=group_rect.y1).contains(&group_points[0].y));
    assert!(near(*group_points.last().unwrap(), left));
    check_both_arrows(group_route, group_points[0], left);
    assert_eq!(layout.edges[1].from, "api");
    assert_eq!(layout.edges[1].from_cluster.as_deref(), Some("inner"));

    let outer_route = element(&doc, "edge", "edge-2");
    let outer_points = contacts(outer_route);
    assert!(near(outer_points[0], right));
    let client_tip = *outer_points.last().unwrap();
    check_left_icon_contact(client, client_tip);
    check_both_arrows(outer_route, right, client_tip);
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_open_markers_keep_canonical_contacts_under_theme_v2() {
    let source = "architecture-beta\n\
        group root[Network]\n\
        service api[Application Gateway] in root\n\
        service store(database)[Cold storage] in root\n\
        api:B <-[synchronize]-> L:store\n";
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version":2,"extends":"studio",
                "roles":{"surface.node":"#DDEEFF","surface.container":"#E0E8F0"},
                "typography":{"sans":["Architecture Text","sans-serif"],"base_size_px":24},
                "form":{"radius":7,"container_radius":11,"connector_width":4,
                        "edge_style":"orthogonal","marker_style":"open","elevation":"flat"}
            }"##,
            None,
        )
        .unwrap();
    let (classic, _) = render(source);
    let (layout, svg) = render_with_theme(source, Some(NativeTheme::new(theme)));
    let doc = Document::parse(&svg).unwrap();

    let group = element(&doc, "cluster", "root");
    assert_eq!(group.attribute("rx"), Some("11"));
    assert!(group.attribute("style").unwrap().contains("fill:#E0E8F0"));
    let api = element(&doc, "node", "api");
    let card = api
        .children()
        .find(|node| node.attribute("class") == Some("architecture-native-service-card"))
        .unwrap();
    assert_eq!(card.attribute("rx"), Some("7"));
    assert_eq!(card.attribute("fill"), Some("#DDEEFF"));
    let css = doc
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    assert!(css.contains("font-family:\"Architecture Text\", sans-serif;font-size:24px;"));
    assert!(css.contains(".edge{stroke-width:4px;"));
    assert!(
        layout.edges[0].label.as_ref().unwrap().width
            > classic.edges[0].label.as_ref().unwrap().width
    );
    element(&doc, "edge-label", "edge-0");

    let path = element(&doc, "edge", "edge-0");
    let points = contacts(path);
    let legs = shaft(path);
    let start = points[0];
    let end = *points.last().unwrap();
    let references = [legs[0].start(), legs.last().unwrap().end()];
    let markers: Vec<_> = path
        .parent_element()
        .unwrap()
        .children()
        .filter(|node| node.has_tag_name("path") && node.attribute("marker-end").is_some())
        .collect();
    assert_eq!(markers.len(), 2);
    for ((carrier, tip), reference) in markers.into_iter().zip([start, end]).zip(references) {
        let line = shaft(carrier)[0];
        assert!(near(line.end(), reference));
        let url = carrier.attribute("marker-end").unwrap();
        let id = url
            .strip_prefix("url(#")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let marker = doc
            .descendants()
            .find(|node| node.attribute("id") == Some(id))
            .unwrap();
        let glyph = marker.first_element_child().unwrap();
        assert_eq!(marker.attribute("overflow"), Some("visible"));
        let radius = number(glyph, "stroke-width") * number(marker, "markerWidth") / 20.0;
        assert!((radius - 2.0).abs() < 1e-9);
        assert!(near(
            reference + (line.end() - line.start()).normalize() * radius,
            tip
        ));
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_honors_row_column_and_declared_order_in_a_wired_group() {
    let (layout, svg) = render(
        "architecture-beta\n\
         group root(cloud)[Architecture grid]\n\
         service a[A] in root\n\
         service b[B] in root\n\
         service c[C] in root\n\
         service d[D] in root\n\
         align row a b\n\
         align row c d\n\
         align column a c\n\
         align column b d\n\
         a:R <--> L:b\n\
         a:B <--> T:c\n\
         b:B <--> T:d\n\
         c:R <--> L:d\n",
    );
    let centers: Vec<_> = layout
        .nodes
        .iter()
        .take(4)
        .map(|node| Point::new(node.x + node.width / 2.0, node.y + node.height / 2.0))
        .collect();
    let [a, b, c, d] = centers.as_slice() else {
        panic!("missing services")
    };
    assert_eq!(a.y, b.y);
    assert_eq!(c.y, d.y);
    assert_eq!(a.x, c.x);
    assert_eq!(b.x, d.x);
    assert!(a.x < b.x && a.y < c.y);
    let doc = Document::parse(&svg).unwrap();
    for index in 0..4 {
        let route = element(&doc, "edge", &format!("edge-{index}"));
        let points = contacts(route);
        check_both_arrows(route, points[0], *points.last().unwrap());
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_studio_keeps_bounded_rounded_corners() {
    let source = "architecture-beta\n\
        group edge(cloud)[Edge]\n\
        service cdn(internet)[CDN] in edge\n\
        service gw(server)[API Gateway] in edge\n\
        group core(cloud)[Core Services]\n\
        service auth(server)[Auth] in core\n\
        service orders(server)[Orders] in core\n\
        group data(database)[Storage]\n\
        service cache(disk)[Redis] in data\n\
        service db(database)[Postgres] in data\n\
        cdn:R --> L:gw\n\
        gw:B --> T:auth\n\
        gw:R --> L:orders\n\
        auth:R --> L:cache\n\
        orders:B --> T:db\n";
    let theme = ThemeCompiler::new()
        .compile_json(br#"{"schema_version":2,"extends":"studio"}"#, None)
        .unwrap();
    let (_, svg) = render_with_theme(source, Some(NativeTheme::new(theme)));
    let doc = Document::parse(&svg).unwrap();
    let mut corner_count = 0usize;
    let mut max_arm = 0.0_f64;
    for node in doc
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("class") == Some("edge"))
    {
        let path = kurbo::BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
        for segment in path.segments() {
            if let kurbo::PathSeg::Cubic(curve) = segment {
                let chord = curve.p3 - curve.p0;
                let arm = chord.x.abs().max(chord.y.abs());
                corner_count += 1;
                max_arm = max_arm.max(arm);
            }
        }
    }
    assert!(
        corner_count > 0,
        "expected rounded corners on studio architecture routes"
    );
    assert!(
        max_arm <= 16.0,
        "studio architecture corners must stay bounded, got max arm {max_arm:.2}px"
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_studio_keeps_aligned_trunks_straight_without_overshoot() {
    let source = "architecture-beta\n\
        group edge(cloud)[Edge Layer]\n\
        group core(server)[Core Services]\n\
        service cdn(internet)[CDN] in edge\n\
        service gw(server)[API Gateway] in edge\n\
        service auth(server)[Auth] in core\n\
        service orders(server)[Orders] in core\n\
        service cache(disk)[Redis Cache] in core\n\
        service db(database)[Postgres] in core\n\
        cdn:R --> L:gw\n\
        gw:B --> T:auth\n\
        gw:R --> L:orders\n\
        auth:R --> L:cache\n\
        orders:B --> T:db\n\
        cache:B --> T:db\n";
    let theme = ThemeCompiler::new()
        .compile_json(br#"{"schema_version":2,"extends":"studio"}"#, None)
        .unwrap();
    let (_, svg) = render_with_theme(source, Some(NativeTheme::new(theme)));
    let doc = Document::parse(&svg).unwrap();

    // Aligned vertical edges stay straight without title U-detours or 8 px port jogs.
    for edge_id in ["edge-1", "edge-5"] {
        let d = element(&doc, "edge", edge_id).attribute("d").unwrap();
        assert!(
            !d.contains('A') && !d.contains('C'),
            "{edge_id} should stay dead straight, got {d}"
        );
        let path = kurbo::BezPath::from_svg(d).unwrap();
        let start_x = path.segments().next().unwrap().start().x;
        for seg in path.segments() {
            assert!(
                (seg.start().x - start_x).abs() < 1e-6 && (seg.end().x - start_x).abs() < 1e-6,
                "{edge_id} drifted off x={start_x}: {d}"
            );
            assert!(
                (seg.end().y - seg.start().y).abs() > 1e-3,
                "{edge_id} emitted a degenerate horizontal micro-segment: {d}"
            );
        }
    }

    // gw:R --> L:orders enters core on orders's left corridor without overshooting past orders:L.
    let orders_d = element(&doc, "edge", "edge-2").attribute("d").unwrap();
    let orders_path = kurbo::BezPath::from_svg(orders_d).unwrap();
    for seg in orders_path.segments() {
        assert!(
            seg.end().x >= seg.start().x - 1e-6,
            "gw:R --> L:orders must not backtrack horizontally: {orders_d}"
        );
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_title_rows_stay_clear_of_a_two_level_top_crossing() {
    let (_, svg) = render(
        "architecture-beta\n\
         group top[Wide scope Wide scope Wide scope Wide scope]\n\
         group mid[Wide scope Wide scope Wide scope Wide scope] in top\n\
         group low[Wide scope Wide scope Wide scope Wide scope] in mid\n\
         service s_top(server)[S TOP] in top\n\
         service s_mid(server)[S MID] in mid\n\
         service s_low(server)[S LOW] in low\n\
         service db(database)[DB] in low\n\
         s_top:B --> T:s_mid\n\
         s_mid:B --> T:s_low\n\
         s_low:R --> L:db\n\
         db:T --> B:s_top\n",
    );
    let doc = Document::parse(&svg).unwrap();
    let crossing = element(&doc, "edge", "edge-3");
    let route = shaft(crossing);
    for id in ["mid", "low"] {
        let frame = rect(element(&doc, "cluster", id));
        let heading = element(&doc, "cluster-label", id);
        let at = transform(heading) * Point::ORIGIN;
        let row = heading
            .descendants()
            .find(|node| node.has_tag_name("tspan"))
            .unwrap();
        let painted_right = at.x + number(row, "textLength");
        assert_eq!(row.attribute("lengthAdjust"), Some("spacingAndGlyphs"));
        let branch = route
            .iter()
            .find(|leg| {
                vertical(**leg)
                    && leg.p0.y.max(leg.p1.y) > at.y
                    && leg.p0.y.min(leg.p1.y) <= frame.y0
            })
            .expect("painted leg spans the title band and the top border");
        assert!(frame.x0 < branch.p0.x && branch.p0.x < frame.x1);
        assert!(painted_right + 1.0 < branch.p0.x);
        assert!(
            contacts(crossing)
                .iter()
                .any(|p| near(*p, Point::new(branch.p0.x, frame.y0)))
        );
    }
    assert!(crossing.attribute("clip-path").is_none());
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_shoal_struck_group_title_cuts_only_the_crossing_shaft() {
    use kurbo::Shape;

    let (_, svg) = render_configured(
        r#"---
config:
  layout: shoal
  architecture:
    padding: 0
    iconSize: 15
  themeVariables:
    archEdgeWidth: 12px
---
architecture-beta
group top[Wide scope Wide scope Wide scope Wide scope]
group mid[Wide scope Wide scope Wide scope Wide scope] in top
group low[Wide Wide Wide Wide Wide Wide Wide Wide] in mid
service s_top(server)[S TOP] in top
service s_mid(server)[S MID] in mid
service s_low(server)[S LOW] in low
service db(database)[DB] in low
s_top:B --> T:s_mid
s_mid:R --> L:s_low
s_low:R --> L:db
db:T --> B:s_top
"#,
        None,
    );
    let doc = Document::parse(&svg).unwrap();
    let crossing = element(&doc, "edge", "edge-3");
    let reference = crossing.attribute("clip-path").expect("struck heading");
    let id = reference
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    let clip = doc
        .descendants()
        .find(|node| node.has_tag_name("clipPath") && node.attribute("id") == Some(id))
        .unwrap()
        .first_element_child()
        .unwrap();
    assert_eq!(clip.attribute("clip-rule"), Some("evenodd"));
    let clip = BezPath::from_svg(clip.attribute("d").unwrap()).unwrap();
    let heading = element(&doc, "cluster-label", "low");
    let at = transform(heading) * Point::ORIGIN;
    let row = heading
        .descendants()
        .find(|node| node.has_tag_name("tspan"))
        .unwrap();
    let route = shaft(crossing);
    let inside_heading = route
        .iter()
        .filter(|leg| !vertical(**leg))
        .map(|leg| leg.eval(0.5))
        .find(|p| (at.x..at.x + number(row, "textLength")).contains(&p.x) && p.y > at.y)
        .expect("the route turns across the heading below the top border");
    assert_eq!(clip.winding(inside_heading) % 2, 0);
    for terminal in [route[0].start(), route.last().unwrap().end()] {
        assert_ne!(clip.winding(terminal) % 2, 0);
    }
    let arrow = crossing.next_sibling_element().unwrap();
    assert!(arrow.has_tag_name("polygon"));
    assert!(arrow.attribute("clip-path").is_none());
    let tip = *contacts(crossing).last().unwrap();
    check_arrow(arrow, tip, route.last().unwrap().end());
    assert!(
        element(&doc, "edge", "edge-1")
            .attribute("clip-path")
            .is_none()
    );
}
