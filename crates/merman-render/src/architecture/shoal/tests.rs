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
    let options = LayoutOptions::default()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(320.0, 600.0);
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
