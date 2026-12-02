#![cfg(feature = "diagram-flowchart")]

use futures::executor::block_on;
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::PresentationDiagram;
use merman_render::LayoutOptions;
use merman_render::environment::{RenderEnvironment, RenderSession};
use merman_render::family;
use merman_render::model::FlowchartLayout;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};

fn layout_flowchart_render_model(
    parsed: PresentationDiagram,
    options: &LayoutOptions,
    session: RenderSession,
) -> merman_render::Result<FlowchartLayout> {
    let artifact = family::prepare(&parsed, options, session)?;
    let projection = artifact.layout_json()?;
    serde_json::from_value(projection["layout"]["FlowchartV2"].clone())
        .map_err(merman_render::Error::from)
}

fn render_flowchart_artifact(
    parsed: PresentationDiagram,
    layout_options: &LayoutOptions,
    session: RenderSession,
) -> merman_render::Result<String> {
    let artifact = family::prepare(&parsed, layout_options, session)?;
    let rendered =
        artifact.render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())?;
    Ok(rendered.svg().to_owned())
}

fn attr_value<'a>(s: &'a str, name: &str) -> &'a str {
    let needle = format!(r#"{name}=""#);
    let start = s.find(&needle).expect("attribute") + needle.len();
    let end = s[start..].find('"').expect("attribute end") + start;
    &s[start..end]
}

fn parse_translate(value: &str) -> (f64, f64) {
    let inner = value
        .strip_prefix("translate(")
        .and_then(|v| v.strip_suffix(')'))
        .expect("translate(...)");
    let mut parts = inner.split(',').map(str::trim);
    let x = parts.next().expect("translate x").parse().expect("x");
    let y = parts.next().expect("translate y").parse().expect("y");
    (x, y)
}

fn path_numbers(path: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut start = None;
    for (idx, ch) in path.char_indices() {
        let is_number_char = ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | 'e' | 'E');
        if is_number_char {
            start.get_or_insert(idx);
        } else if let Some(s) = start.take()
            && let Ok(v) = path[s..idx].parse()
        {
            out.push(v);
        }
    }
    if let Some(s) = start
        && let Ok(v) = path[s..].parse()
    {
        out.push(v);
    }
    out
}

fn shape_path_bbox(shape_chunk: &str) -> (f64, f64, f64, f64) {
    let mut rest = shape_chunk;
    let mut bbox: Option<(f64, f64, f64, f64)> = None;
    while let Some(idx) = rest.find(r#"<path d=""#) {
        rest = &rest[idx + r#"<path d=""#.len()..];
        let end = rest.find('"').expect("path d end");
        let nums = path_numbers(&rest[..end]);
        for pair in nums.as_chunks::<2>().0.iter() {
            let point = (pair[0], pair[1], pair[0], pair[1]);
            bbox = Some(match bbox {
                Some((min_x, min_y, max_x, max_y)) => (
                    min_x.min(point.0),
                    min_y.min(point.1),
                    max_x.max(point.2),
                    max_y.max(point.3),
                ),
                None => point,
            });
        }
        rest = &rest[end..];
    }
    bbox.expect("shape path bbox")
}

fn assert_close(actual: f64, expected: f64, name: &str) {
    assert!(
        (actual - expected).abs() <= 1e-6,
        "{name}: expected {expected}, got {actual}"
    );
}

#[test]
fn flowchart_stacked_rectangle_svg_uses_layout_bbox_once() {
    let _session = RenderEnvironment::deterministic().begin_session().unwrap();
    let text = r#"---
config:
  look: classic
---
flowchart
 n0@{ shape: procs, label: "procs" }
"#;
    let engine = MermaidEngine::new();
    let parsed = block_on(engine.parse_diagram_for_render_model(text, ParseOptions::default()))
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();

    let layout_options = LayoutOptions::default();
    let layout = layout_flowchart_render_model(
        parsed.clone(),
        &layout_options,
        RenderEnvironment::deterministic()
            .begin_session()
            .expect("begin layout session"),
    )
    .expect("layout ok");
    let node = layout.nodes.iter().find(|n| n.id == "n0").expect("node n0");

    let svg = render_flowchart_artifact(parsed, &layout_options, _session).expect("render svg");

    let node_start = svg.find(r#"<g class="node default""#).expect("node group");
    let node_chunk = &svg[node_start..];
    let label_start = node_chunk.find(r#"<g class="label""#).expect("label group");
    let shape_chunk = &node_chunk[..label_start];
    let label_chunk = &node_chunk[label_start..];

    let (min_x, min_y, max_x, max_y) = shape_path_bbox(shape_chunk);
    assert_close(
        max_x - min_x,
        node.width,
        "stacked rectangle rendered width",
    );
    assert_close(
        max_y - min_y,
        node.height,
        "stacked rectangle rendered height",
    );

    let label_open_end = label_chunk.find('>').expect("label open end");
    let label_open = &label_chunk[..label_open_end];
    let (label_x, label_y) = parse_translate(attr_value(label_open, "transform"));
    let foreign_object_start = label_chunk
        .find("<foreignObject ")
        .expect("foreignObject start");
    let foreign_object_open_end = label_chunk[foreign_object_start..]
        .find('>')
        .expect("foreignObject open end")
        + foreign_object_start;
    let foreign_object_open = &label_chunk[foreign_object_start..foreign_object_open_end];
    let label_w: f64 = attr_value(foreign_object_open, "width")
        .parse()
        .expect("label width");
    let label_h: f64 = attr_value(foreign_object_open, "height")
        .parse()
        .expect("label height");

    assert_close(label_x, -label_w / 2.0 - 5.0, "stacked rectangle label x");
    assert_close(label_y, -label_h / 2.0 + 5.0, "stacked rectangle label y");
}

#[test]
fn flowchart_stacked_rectangle_neo_uses_source_padding_and_layer_offset() {
    let _session = RenderEnvironment::deterministic().begin_session().unwrap();
    let text = r#"---
config:
  look: neo
---
flowchart
 n0@{ shape: procs, label: "procs" }
"#;
    let engine = MermaidEngine::new();
    let parsed = block_on(engine.parse_diagram_for_render_model(text, ParseOptions::default()))
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();

    let layout_options = LayoutOptions::default();
    let layout = layout_flowchart_render_model(
        parsed.clone(),
        &layout_options,
        RenderEnvironment::deterministic()
            .begin_session()
            .expect("begin layout session"),
    )
    .expect("layout ok");
    let node = layout.nodes.iter().find(|n| n.id == "n0").expect("node n0");

    let svg = render_flowchart_artifact(parsed, &layout_options, _session).expect("render svg");
    let node_start = svg.find(r#"<g class="node default""#).expect("node group");
    let node_chunk = &svg[node_start..];
    let label_start = node_chunk.find(r#"<g class="label""#).expect("label group");
    let shape_chunk = &node_chunk[..label_start];
    let label_chunk = &node_chunk[label_start..];

    let (min_x, min_y, max_x, max_y) = shape_path_bbox(shape_chunk);
    assert_close(
        max_x - min_x,
        node.width,
        "neo stacked rectangle rendered width",
    );
    assert_close(
        max_y - min_y,
        node.height,
        "neo stacked rectangle rendered height",
    );

    let label_open_end = label_chunk.find('>').expect("label open end");
    let label_open = &label_chunk[..label_open_end];
    let (label_x, label_y) = parse_translate(attr_value(label_open, "transform"));
    let foreign_object_start = label_chunk
        .find("<foreignObject ")
        .expect("foreignObject start");
    let foreign_object_open_end = label_chunk[foreign_object_start..]
        .find('>')
        .expect("foreignObject open end")
        + foreign_object_start;
    let foreign_object_open = &label_chunk[foreign_object_start..foreign_object_open_end];
    let label_w: f64 = attr_value(foreign_object_open, "width")
        .parse()
        .expect("label width");
    let label_h: f64 = attr_value(foreign_object_open, "height")
        .parse()
        .expect("label height");
    assert_close(
        label_x,
        -label_w / 2.0 - 10.0,
        "neo stacked rectangle label x",
    );
    assert_close(
        label_y,
        -label_h / 2.0 + 10.0,
        "neo stacked rectangle label y",
    );
}

#[test]
fn flowchart_stacked_rectangle_classic_merges_each_layer_path() {
    let _session = RenderEnvironment::deterministic().begin_session().unwrap();
    let text = r#"flowchart
 n0@{ shape: procs, label: "procs" }
"#;
    let engine = MermaidEngine::new();
    let parsed = block_on(engine.parse_diagram_for_render_model(text, ParseOptions::default()))
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();

    let layout_options = LayoutOptions::default();
    let svg = render_flowchart_artifact(parsed, &layout_options, _session).expect("render svg");

    let node_start = svg.find(r#"<g class="node default""#).expect("node group");
    let node_chunk = &svg[node_start..];
    let label_start = node_chunk.find(r#"<g class="label""#).expect("label group");
    let shape_chunk = &node_chunk[..label_start];

    assert!(
        shape_chunk.matches(r#"<g><path "#).count() >= 2,
        "expected Mermaid 11.15 classic procs to merge each RoughJS layer into a grouped path: {svg}"
    );
    assert!(
        shape_chunk.contains(r#"fill-opacity="1""#)
            && shape_chunk.contains(r#"stroke-opacity="1""#),
        "expected merged paths to carry Mermaid 11.15 mergePaths fill/stroke opacity attrs: {svg}"
    );
    assert!(
        !shape_chunk.contains(r#"stroke="none" stroke-width="0""#),
        "expected classic procs not to expose separate fill/stroke RoughJS paths after mergePaths: {svg}"
    );
}
