use super::*;
#[cfg(feature = "parity-svg")]
use crate::environment::RenderEnvironment;
#[cfg(feature = "parity-svg")]
use crate::svg::SvgRenderOptions;
#[cfg(feature = "parity-svg")]
use crate::theme::{BuiltinPreset, NativeTheme, ThemeCompiler};
#[cfg(feature = "parity-svg")]
use crate::{LayoutOptions, family};
#[cfg(feature = "parity-svg")]
use merman_core::{MermaidEngine, ParseOptions};

#[cfg(feature = "parity-svg")]
fn render(source: &str, options: &LayoutOptions) -> (ArchitectureDiagramLayout, String) {
    let source = format!("---\nconfig:\n  layout: shoal\n---\n{source}");
    render_with_theme(&source, options, None)
}

#[cfg(feature = "parity-svg")]
fn render_with_theme(
    source: &str,
    options: &LayoutOptions,
    theme: Option<NativeTheme>,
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

#[cfg(feature = "parity-svg")]
fn view_box(svg: &str) -> svgtypes::ViewBox {
    roxmltree::Document::parse(svg)
        .unwrap()
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
#[cfg(feature = "parity-svg")]
fn classic_zero_padding_leaves_a_turn_aisle_for_a_marked_same_side_edge() {
    let (layout, _) = render_with_theme(
        "---\nconfig:\n  layout: shoal\n  architecture: {padding: 0}\n---\n\
         architecture-beta\n\
         group g\n\
         service a(server) in g\n\
         service b(server) in g\n\
         a:R --> R:b\n",
        &LayoutOptions::default(),
        None,
    );
    let [a, b, group] = layout.nodes.as_slice() else {
        panic!("expected two services and their group");
    };
    let points = &layout.edges[0].points;
    assert_eq!(points.first().unwrap().x, a.x + a.width);
    assert_eq!(points.last().unwrap().x, b.x + b.width);
    assert!(points.iter().any(|p| p.x > b.x + b.width));
    assert!(points.iter().all(|p| {
        p.x >= group.x
            && p.x <= group.x + group.width
            && p.y >= group.y
            && p.y <= group.y + group.height
    }));
}

#[test]
#[cfg(feature = "parity-svg")]
fn explicit_zero_node_separation_uses_the_grid_minimum() {
    let gap = |separation| {
        let (layout, _) = render_with_theme(
            &format!(
                "---\nconfig:\n  layout: shoal\n  architecture: {{nodeSeparation: {separation}}}\n---\n\
                 architecture-beta\nservice a(server)\nservice b(server)\na:B -- T:b\n"
            ),
            &LayoutOptions::default(),
            None,
        );
        let [a, b] = layout.nodes.as_slice() else {
            panic!("expected two services");
        };
        b.y - (a.y + a.height)
    };
    let (zero, one) = (gap(0), gap(1));
    assert!(zero > 0.0 && zero <= one, "zero={zero}, one={one}");
}

#[test]
#[cfg(feature = "parity-svg")]
fn tall_intra_group_caption_stays_inside_its_group_and_ancestors() {
    let caption = "wrapped label words ".repeat(40);
    let (layout, _) = render(
        &format!(
            "architecture-beta\n\
             group outer(cloud)[Parent]\n\
             group inner(cloud)[Owner] in outer\n\
             service a(server) in inner\n\
             service b(server) in inner\n\
             a:R -[{caption}]-> L:b\n"
        ),
        &LayoutOptions::default(),
    );
    let label = layout.edges[0].label.as_ref().unwrap();
    assert!(label.height > 300.0, "caption must wrap into tall text");
    let (top, bottom) = (label.y - label.height / 2.0, label.y + label.height / 2.0);
    for id in ["inner", "outer"] {
        let scope = layout.nodes.iter().find(|node| node.id == id).unwrap();
        assert!(
            scope.y <= top && bottom <= scope.y + scope.height,
            "{id}={scope:?}, label={label:?}"
        );
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn stacked_tall_self_loop_backplates_stay_inside_zero_padding_owner_and_ancestors() {
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, None)
            .unwrap(),
    );
    let caption = "wrapped label words ".repeat(40);
    let rect = |node: roxmltree::Node<'_, '_>| {
        let [x, y, width, height]: [f64; 4] =
            ["x", "y", "width", "height"].map(|key| node.attribute(key).unwrap().parse().unwrap());
        kurbo::Rect::from_origin_size((x, y), (width, height))
    };
    for count in [1, 2] {
        let edges = format!("a:R -[{caption}]-> R:a\n").repeat(count);
        let (_, svg) = render_with_theme(
            &format!(
                "---\nconfig:\n  layout: shoal\n  architecture: {{padding: 0}}\n---\n\
                 architecture-beta\n\
                 group outer(cloud)[Parent]\n\
                 group inner(cloud)[Owner] in outer\n\
                 service a(server) in inner\n\
                 {edges}"
            ),
            &LayoutOptions::default(),
            Some(theme.clone()),
        );
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let backplates: Vec<_> = doc
            .descendants()
            .filter(|node| node.attribute("data-et") == Some("edge-label"))
            .map(|label| {
                let anchor: svgtypes::Transform =
                    label.attribute("transform").unwrap().parse().unwrap();
                let plate = label
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("rect") && node.attribute("class") == Some("background")
                    })
                    .unwrap();
                rect(plate) + kurbo::Vec2::new(anchor.e, anchor.f)
            })
            .collect();
        assert_eq!(backplates.len(), count);
        for pair in backplates.windows(2) {
            assert!(
                pair[0].y1 < pair[1].y0 || pair[1].y1 < pair[0].y0,
                "{pair:?}"
            );
        }
        for id in ["inner", "outer"] {
            let group = doc
                .descendants()
                .find(|node| {
                    node.attribute("data-et") == Some("cluster")
                        && node.attribute("data-id") == Some(id)
                })
                .unwrap();
            let frame = rect(group);
            for &ink in &backplates {
                assert!(
                    ink.height() > 300.0,
                    "caption must wrap into a tall backplate"
                );
                assert_eq!(frame.union(ink), frame, "{id}={frame:?}, backplate={ink:?}");
            }
        }
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn asymmetric_titles_keep_service_centers_and_horizontal_ports_aligned() {
    let (layout, _) = render(
        "architecture-beta\n\
         service left(server)[Title above]\n\
         service right(server)[Title below]\n\
         service lower(server)\n\
         left:R --> L:right\n\
         left:B -- T:lower\n",
        &LayoutOptions::default(),
    );
    let left = &layout.nodes[0];
    let right = &layout.nodes[1];
    let center_y = left.y + left.height / 2.0;
    assert!((right.y + right.height / 2.0 - center_y).abs() < 1e-7);
    let route = &layout.edges[0].points;
    let start = route.first().unwrap();
    let end = route.last().unwrap();
    assert!((start.x - left.x - left.width).abs() < 1e-7);
    assert!((end.x - right.x).abs() < 1e-7);
    assert!((start.y - center_y).abs() < 1e-7);
    assert!((end.y - center_y).abs() < 1e-7);
    let vertical = &layout.edges[1].points;
    assert!((vertical.first().unwrap().y - left.y - left.height).abs() < 1e-7);
    assert!((vertical.last().unwrap().y - layout.nodes[2].y).abs() < 1e-7);
}

#[test]
#[cfg(feature = "parity-svg")]
fn marked_junction_fan_in_paints_a_slim_face_with_separate_contacts() {
    let (layout, svg) = render(
        "architecture-beta\n\
         service s1(server)[Svc 1]\n\
         service s2(server)[Svc 2]\n\
         service s3(server)[Svc 3]\n\
         junction join\n\
         s1:B -- T:s2\n\
         s2:B -- T:s3\n\
         s1:R -[r1]-> L:join\n\
         s2:R -[r2]-> L:join\n\
         s3:R -[r3]-> L:join\n",
        &LayoutOptions::default(),
    );
    let junction = layout.nodes.iter().find(|node| node.id == "join").unwrap();
    assert_eq!(junction.width, 8.0);
    assert!((40.0..=42.0).contains(&junction.height));
    let document = roxmltree::Document::parse(&svg).unwrap();
    let body = document
        .descendants()
        .find(|node| node.attribute("data-id") == Some("join"))
        .unwrap()
        .descendants()
        .find(|node| node.has_tag_name("rect"))
        .unwrap();
    assert_eq!(body.attribute("width"), Some("8"));
    let height: f64 = body.attribute("height").unwrap().parse().unwrap();
    assert!((height - junction.height).abs() < 1e-7);
    assert_eq!(body.attribute("rx"), Some("4"));

    let mut contacts: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| edge.to == "join")
        .map(|edge| edge.points.last().unwrap())
        .collect();
    assert_eq!(contacts.len(), 3);
    assert!(
        contacts
            .iter()
            .all(|point| (point.x - junction.x).abs() < 1e-7)
    );
    contacts.sort_unstable_by(|first, next| first.y.total_cmp(&next.y));
    assert!(
        contacts
            .windows(2)
            .all(|pair| pair[1].y - pair[0].y >= 15.99)
    );
}

#[test]
fn junction_size_stays_bounded_and_reserves_the_correct_axis() {
    let mut faces = [(0, false); 4];
    faces[Side::Top as usize] = (100, true);
    let shape = JunctionShape::measure(&faces, 14.0, 16.0);
    assert_eq!((shape.size.width, shape.size.height), (56.0, 8.0));
    assert_eq!(shape.profile().port_span(Side::Top), 48.0);
    assert_eq!(shape.profile().port_span(Side::Left), 0.0);

    faces[Side::Left as usize] = (100, true);
    let shape = JunctionShape::measure(&faces, 14.0, 16.0);
    assert_eq!((shape.size.width, shape.size.height), (24.0, 24.0));
}

#[test]
#[cfg(feature = "parity-svg")]
fn fit_width_reserves_both_sides_of_the_emitted_viewport() {
    // Two compact side-by-side services span 185.5px (265.5px with 40px viewport padding on both
    // sides). At 260px, reserving only one side (220px >= 185.5px) would let them stay side-by-side
    // and overflow the 260px viewport; reserving both sides (180px < 185.5px) forces vertical wrap.
    let options = LayoutOptions::default()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(260.0, 600.0);
    let (layout, svg) = render(
        "architecture-beta\nservice a(server)\nservice b(server)",
        &options,
    );
    assert_eq!(layout.nodes[0].x, layout.nodes[1].x);
    assert_ne!(layout.nodes[0].y, layout.nodes[1].y);
    let view_box = view_box(&svg);
    assert!(view_box.w <= options.container_width, "{view_box:?}");
}

#[test]
#[cfg(feature = "parity-svg")]
fn classic_fit_width_wraps_for_the_painted_iconless_service_stroke() {
    let source = "\
---
config:
  layout: shoal
  architecture: {iconSize: 80, idealEdgeLengthMultiplier: 1, padding: 0}
  themeVariables: {archGroupBorderWidth: 2px}
---
architecture-beta
service a
service b
";
    for (width, wraps) in [(240.0, true), (242.0, false)] {
        let options = LayoutOptions::headless_svg_defaults()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(width, 600.0);
        let (layout, svg) = render_with_theme(source, &options, None);
        let [a, b] = layout.nodes.as_slice() else {
            panic!("expected two services");
        };
        assert_eq!((a.width, b.width), (80.0, 80.0));
        assert_eq!(a.x == b.x, wraps);
        assert_eq!(a.y != b.y, wraps);
        let view = view_box(&svg);
        assert_eq!(view.w, if wraps { 82.0 } else { 242.0 }, "{view:?}");
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn classic_fit_width_reserves_the_painted_outer_edge_stroke() {
    let source = "\
---
config:
  layout: shoal
  architecture: {iconSize: 80, idealEdgeLengthMultiplier: 1, padding: 0}
  themeVariables: {archEdgeWidth: 12px}
---
architecture-beta
service a(server)
service b(server)
b:R -- R:b
";
    for (width, wraps) in [(251.0, true), (252.0, true), (258.0, false)] {
        let options = LayoutOptions::headless_svg_defaults()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(width, 600.0);
        let (layout, svg) = render_with_theme(source, &options, None);
        let [a, b] = layout.nodes.as_slice() else {
            panic!("expected two services");
        };
        assert_eq!(a.x == b.x, wraps);
        assert_eq!(a.y != b.y, wraps);
        let view = view_box(&svg);
        assert_eq!(view.w, if wraps { 98.0 } else { 258.0 }, "{view:?}");
        assert!(view.w <= width, "{view:?}");
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn paper_cut_fit_width_wraps_when_painted_services_exceed_the_viewport() {
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_preset(BuiltinPreset::PaperCut, None)
            .unwrap(),
    );
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(212.0, 600.0);
    let (layout, svg) = render_with_theme(
        "---\nconfig:\n  layout: shoal\n  architecture: {iconSize: 80}\n---\n\
         architecture-beta\nservice a(server)\nservice b(server)\n",
        &options,
        Some(theme),
    );
    let [a, b] = layout.nodes.as_slice() else {
        panic!("expected two services");
    };
    let view = view_box(&svg);
    assert!(view.w <= options.container_width, "{view:?}");
    assert_eq!((a.width, b.width), (80.0, 80.0));
    assert_eq!(a.x, b.x);
    assert_ne!(a.y, b.y);
}

#[test]
#[cfg(feature = "parity-svg")]
fn native_fit_width_keeps_the_compact_row_and_preserves_authored_size_and_padding() {
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_json(
                br#"{"schema_version":2,"extends":"blueprint","appearances":{"dark":{"canvas":{"padding_px":10}}}}"#,
                None,
            )
            .unwrap(),
    );
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(192.0, 600.0);
    for (authored, diagram_padding) in [(false, 12.0), (true, 26.0)] {
        let architecture = if authored {
            "  architecture: {iconSize: 80, padding: 26}\n"
        } else {
            ""
        };
        let (layout, svg) = render_with_theme(
            &format!(
                "---\nconfig:\n  layout: shoal\n{architecture}---\n\
                 architecture-beta\nservice a(server)\nservice b(server)\n"
            ),
            &options,
            Some(theme.clone()),
        );
        let [a, b] = layout.nodes.as_slice() else {
            panic!("expected two services");
        };
        if authored {
            assert_eq!(a.width, 80.0);
            assert_eq!(a.x, b.x);
            assert_ne!(a.y, b.y);
        } else {
            assert!([56.0, 48.0].contains(&a.width));
            assert_ne!(a.x, b.x);
            assert_eq!(a.y, b.y);
        }
        assert_eq!(a.width, b.width);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let card = document
            .descendants()
            .find(|node| node.attribute("class") == Some("architecture-native-service-card"))
            .unwrap();
        let width: f64 = card.attribute("width").unwrap().parse().unwrap();
        let stroke: f64 = card.attribute("stroke-width").unwrap().parse().unwrap();
        assert_eq!(width, a.width);
        let min_x = a.x.min(b.x);
        let max_x = a.x.max(b.x) + width;
        let view_box = view_box(&svg);
        let total_padding = diagram_padding + 10.0 + stroke / 2.0;
        assert!((min_x - view_box.x - total_padding).abs() < 1e-7);
        assert!((view_box.x + view_box.w - max_x - total_padding).abs() < 1e-7);
        assert!(view_box.w <= options.container_width, "{view_box:?}");
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn zero_edge_fit_width_is_independent_of_native_connector_width() {
    let source = "---\nconfig:\n  layout: shoal\n  architecture: {padding: 0, iconSize: 80}\n---\n\
                  architecture-beta\nservice first(server)\nservice second(server)\n";
    let theme = |connector_width| {
        NativeTheme::new(
            ThemeCompiler::new()
                .compile_json(
                    format!(
                        r#"{{"schema_version":2,"extends":"studio","form":{{"connector_width":{connector_width}}}}}"#
                    )
                    .as_bytes(),
                    None,
                )
                .unwrap(),
        )
    };
    let (_, natural_svg) = render_with_theme(source, &LayoutOptions::default(), Some(theme(1)));
    let natural_width = view_box(&natural_svg).w;
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(natural_width + 0.01, 600.0);
    let (layout, svg) = render_with_theme(source, &options, Some(theme(4)));
    let [first, second] = layout.nodes.as_slice() else {
        panic!("expected two services");
    };
    assert!(first.x < second.x && first.y == second.y, "{layout:?}");
    assert!((view_box(&svg).w - natural_width).abs() < 1e-6);
}

#[test]
#[cfg(feature = "parity-svg")]
fn architecture_declared_alignments_hold_across_unequal_group_spans() {
    let (layout, _) = render(
        "architecture-beta\n\
         group wide\n\
         group narrow\n\
         service a(server) in wide\n\
         service aa(server) in wide\n\
         service b(server) in wide\n\
         service x(server) in narrow\n\
         service y(server) in narrow\n\
         align row a aa\n\
         align column a b\n\
         align column x y\n\
         align row aa x\n\
         align row b y\n",
        &LayoutOptions::default(),
    );
    let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
    for (first, second) in [("a", "aa"), ("aa", "x"), ("b", "y")] {
        let (a, b) = (node(first), node(second));
        assert_eq!(a.y, b.y, "{first}, {second}");
        assert!(a.x < b.x, "{first}, {second}");
    }
    for (first, second) in [("a", "b"), ("x", "y")] {
        let (a, b) = (node(first), node(second));
        assert_eq!(a.x, b.x, "{first}, {second}");
        assert!(a.y < b.y, "{first}, {second}");
    }
    assert!(node("wide").width > node("narrow").width);
}

#[test]
#[cfg(feature = "parity-svg")]
fn fit_width_preserves_the_junction_spine_and_side_by_side_shelves() {
    let theme = NativeTheme::new(
        ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Blueprint, None)
            .unwrap(),
    );
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(420.0, 600.0);
    for (id, source) in [
        (
            "S44",
            include_str!(
                "../../../../../fixtures/_verification/shoal-stress/mmd/S44_fitwidth_420_arch.mmd"
            ),
        ),
        (
            "S92",
            include_str!(
                "../../../../../fixtures/_verification/shoal-stress/mmd/S92_arch_5to1_junction_and_fitwidth_420.mmd"
            ),
        ),
    ] {
        let (layout, rendered) = render_with_theme(source, &options, Some(theme.clone()));
        let doc = roxmltree::Document::parse(&rendered).unwrap();
        let view_box = view_box(&rendered);
        assert!(view_box.w <= options.container_width, "{id}: {view_box:?}");
        if id == "S92" {
            let at = |id| {
                doc.descendants()
                    .find(|node| node.has_tag_name("g") && node.attribute("data-id") == Some(id))
                    .unwrap()
                    .attribute("transform")
                    .unwrap()
                    .parse::<svgtypes::Transform>()
                    .unwrap()
            };
            let spine = ["s1", "s2", "s3", "s4", "s5"].map(at);
            assert!(spine.windows(2).all(|p| p[0].f < p[1].f));
            assert!(spine.iter().all(|p| (p.e - spine[2].e).abs() < 1e-6));
            assert!(at("j1").e > spine[2].e);
            let cluster = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
            let (app, data) = (cluster("app"), cluster("data"));
            assert!(app.x + app.width < data.x, "{id}: {view_box:?}");
            assert!(data.y < app.y + app.height, "{id}: {view_box:?}");
            assert!(view_box.h < 820.0, "{id}: {view_box:?}");
        }
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn stacked_top_self_loops_stay_inside_group_with_vertical_chain() {
    assert_stacked_vertical_loop_backplates_inside_ancestors('T');
}

#[test]
#[cfg(feature = "parity-svg")]
fn stacked_opposite_side_self_loops_stay_inside_group_with_vertical_chain() {
    assert_stacked_vertical_loop_backplates_inside_ancestors('B');
}

#[cfg(feature = "parity-svg")]
fn assert_stacked_vertical_loop_backplates_inside_ancestors(second_side: char) {
    let long_label = vec!["wrapped label words"; 20].join(" ");
    let source = format!(
        "---\nconfig:\n  layout: shoal\n  architecture:\n    padding: 0\n---\n\
         architecture-beta\n\
         group outer(cloud)[Outer]\n\
         group inner(cloud)[Inner] in outer\n\
         service a(server)[A] in inner\n\
         service b0(server)[B0] in inner\n\
         service b1(server)[B1] in inner\n\
         service b2(server)[B2] in inner\n\
         a:B --> T:b0\n\
         b0:B --> T:b1\n\
         b1:B --> T:b2\n\
         a:T -[{long_label}]-> T:a\n\
         a:{second_side} -[{long_label}]-> {second_side}:a\n"
    );
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let (layout, rendered) = render_with_theme(
        &source,
        &LayoutOptions::default(),
        Some(NativeTheme::new(theme)),
    );
    let inner = layout
        .nodes
        .iter()
        .find(|node| node.id == "inner")
        .expect("inner group");
    let outer = layout
        .nodes
        .iter()
        .find(|node| node.id == "outer")
        .expect("outer group");
    let doc = roxmltree::Document::parse(&rendered).unwrap();
    let plates: Vec<_> = doc
        .descendants()
        .filter(|node| node.attribute("data-et") == Some("edge-label"))
        .map(|label| {
            let anchor: svgtypes::Transform =
                label.attribute("transform").unwrap().parse().unwrap();
            let plate = label
                .descendants()
                .find(|node| {
                    node.has_tag_name("rect") && node.attribute("class") == Some("background")
                })
                .unwrap();
            let [x, y, width, height]: [f64; 4] = ["x", "y", "width", "height"]
                .map(|attr| plate.attribute(attr).unwrap().parse().unwrap());
            kurbo::Rect::from_origin_size((anchor.e + x, anchor.f + y), (width, height))
        })
        .collect();
    let [first, second] = plates.as_slice() else {
        panic!("expected two loop caption backplates");
    };
    assert!(first.intersect(*second).is_zero_area(), "{plates:?}");
    for group in [inner, outer] {
        let frame = kurbo::Rect::from_origin_size((group.x, group.y), (group.width, group.height))
            .inflate(1e-6, 1e-6);
        for &ink in &plates {
            assert_eq!(frame.union(ink), frame, "{}: {ink:?}", group.id);
        }
    }
}
