#![cfg(feature = "parity-svg")]
#![cfg(all(feature = "all-diagrams", feature = "layout-shoal"))]

use std::collections::BTreeSet;

use merman::theme::{ThemeCompiler, ThemeSelection};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};

#[test]
#[cfg(feature = "parity-svg")]
fn native_open_markers_share_the_same_stroke_contract() {
    let renderer = Renderer::new();
    let theme = ThemeSelection::compiled(
        ThemeCompiler::new()
            .compile_json(
                br#"{"schema_version":2,"extends":"paper","form":{"connector_width":3,"marker_style":"open"}}"#,
                None,
            )
            .unwrap(),
    );
    for (body, layout) in [
        (
            "stateDiagram-v2\n[*] --> Ready\nReady --> [*]",
            ", layout: shoal",
        ),
        (
            "requirementDiagram\nrequirement A {\n id: 1\n}\nrequirement B {\n id: 2\n}\nA - derives -> B",
            ", layout: shoal",
        ),
        (
            "architecture-beta\nservice api[API]\nservice db[Database]\napi:R --> L:db",
            ", layout: shoal",
        ),
        ("block-beta\ncolumns 2\nA B\nA --> B", ", layout: shoal"),
        (
            "C4Context\nSystem(a, \"Gateway\")\nSystem(b, \"Worker\")\nRel(a, b, \"Sends\")",
            ", layout: shoal",
        ),
        ("usecase-beta\nA --> B", ", layout: shoal"),
        ("sequenceDiagram\nA->>B: Request", ""),
    ] {
        let source = format!("---\nconfig: {{htmlLabels: false{layout}}}\n---\n{body}\n");
        let RenderOutput::Svg(Some(svg)) = renderer
            .render(RenderRequest::svg(
                &source,
                OperationControl::new(),
                SvgRequest::default().with_native_theme(theme.clone()),
            ))
            .unwrap_or_else(|error| panic!("{body}: {error}"))
        else {
            panic!("missing SVG for {body}");
        };
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        let referenced = document
            .descendants()
            .flat_map(|node| [node.attribute("marker-start"), node.attribute("marker-end")])
            .flatten()
            .map(|url| {
                url.strip_prefix("url(#")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap()
            })
            .collect::<BTreeSet<_>>();
        let mut open = 0;
        for id in referenced {
            let marker = document
                .descendants()
                .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
                .unwrap_or_else(|| panic!("{body}: missing {id}"));
            for glyph in marker.children().filter(roxmltree::Node::is_element) {
                if glyph.attribute("fill") != Some("none")
                    || glyph.attribute("stroke-linejoin") != Some("round")
                {
                    continue;
                }
                assert_eq!(marker.attribute("overflow"), Some("visible"), "{id}");
                assert_eq!(glyph.attribute("stroke-linecap"), Some("round"), "{id}");
                assert_eq!(
                    marker.attribute("markerUnits"),
                    Some("userSpaceOnUse"),
                    "{id}"
                );
                let pixel_width = |node: roxmltree::Node<'_, '_>, name| {
                    node.attribute(name).unwrap().parse::<f64>().unwrap()
                };
                let units = marker
                    .attribute("viewBox")
                    .unwrap()
                    .split_ascii_whitespace()
                    .nth(2)
                    .unwrap()
                    .parse::<f64>()
                    .unwrap();
                let stroke =
                    pixel_width(glyph, "stroke-width") * pixel_width(marker, "markerWidth") / units;
                assert!((stroke - 3.0).abs() < 1e-6, "{id}: {stroke}");
                open += 1;
            }
        }
        assert!(open > 0, "{body}: missing open marker");
    }
}
