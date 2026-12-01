use super::*;
use crate::environment::RenderEnvironment;
use crate::svg::SvgRenderOptions;
use crate::{LayoutAdaptation, LayoutOptions, family};
use merman_core::{MermaidEngine, ParseOptions};

fn render(source: &str, options: &LayoutOptions) -> (ArchitectureDiagramLayout, String) {
    let source = format!("---\nconfig:\n  layout: shoal\n---\n{source}");
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, options, session).unwrap();
    let json = artifact.layout_json().unwrap();
    let layout = serde_json::from_value(json["layout"]["ArchitectureDiagram"].clone()).unwrap();
    let svg = artifact
        .render_svg(&SvgRenderOptions::default(), &Default::default())
        .unwrap();
    (layout, svg.svg().to_owned())
}

#[test]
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
    let document = roxmltree::Document::parse(&svg).unwrap();
    let view_box: svgtypes::ViewBox = document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .parse()
        .unwrap();
    assert!(view_box.w <= options.container_width, "{view_box:?}");
}

#[test]
fn fit_width_folds_nested_shelves_and_preserves_the_junction_spine() {
    let theme = crate::theme::ThemeCompiler::new()
        .compile_preset(crate::theme::BuiltinPreset::Blueprint, None)
        .unwrap();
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
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(crate::theme::NativeTheme::new(theme.clone()))
            .unwrap();
        let rendered = family::prepare(parsed.presentation(), &options, session)
            .unwrap()
            .render_svg(&SvgRenderOptions::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
        let view_box: svgtypes::ViewBox = doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .parse()
            .unwrap();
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
        }
    }
}
