#![cfg(any(feature = "diagram-sequence", feature = "diagram-zenuml"))]

use std::collections::HashSet;

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};

fn render(source: &str, diagram_id: &str) -> String {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .unwrap()
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some(diagram_id.to_owned()),
                ..SvgRenderOptions::default()
            },
            &SvgDebugOptions::default(),
        )
        .unwrap()
        .svg()
        .to_owned()
}

fn mount_two(source: &str, first_id: &str, second_id: &str) -> String {
    let first = render(source, first_id);
    let second = render(source, second_id);
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{first}{second}</svg>"#)
}

fn assert_unique_ids(mounted: &roxmltree::Document<'_>) {
    let mut ids = HashSet::new();
    for id in mounted
        .descendants()
        .filter_map(|node| node.attribute("id"))
    {
        assert!(ids.insert(id), "duplicate SVG id {id}");
    }
}

fn local_url(value: &str) -> Option<&str> {
    value.strip_prefix("url(#")?.strip_suffix(')')
}

#[cfg(feature = "diagram-sequence")]
#[test]
fn sequence_mirrored_actor_occurrences_have_distinct_ids_and_local_markers() {
    let source = r#"%%{init: {"sequence": {"mirrorActors": true, "forceMenus": true}}}%%
sequenceDiagram
actor A as Alice
actor B as Bob
participant C@{ "type": "control" }
participant D@{ "type": "control" }
participant E@{ "type": "boundary" }
participant F
link F: Docs @ https://example.com
A->>C: Start
D-->>F: Finish
"#;
    let mounted = mount_two(source, "actor0", "sequence-peer");
    let document = roxmltree::Document::parse(&mounted).unwrap();
    assert_unique_ids(&document);

    for svg in document
        .root_element()
        .children()
        .filter(|node| node.is_element())
    {
        let groups = || svg.children().filter(|node| node.has_tag_name("g"));
        for name in ["A", "B", "E"] {
            let glyphs: Vec<_> = groups()
                .filter(|node| node.attribute("name") == Some(name))
                .collect();
            assert_eq!(glyphs.len(), 2, "mirrored glyphs for {name}");
            for glyph in glyphs {
                assert_eq!(
                    glyph
                        .children()
                        .filter(|node| node.has_tag_name("line") && node.attribute("id").is_some())
                        .count(),
                    2,
                    "identified torso and arms for {name}"
                );
            }
        }
        for name in ["C", "D"] {
            let glyphs: Vec<_> = groups()
                .filter(|node| node.attribute("name") == Some(name))
                .collect();
            assert_eq!(glyphs.len(), 2, "mirrored control glyphs for {name}");
            for glyph in glyphs {
                let marker = glyph
                    .descendants()
                    .find(|node| node.has_tag_name("marker"))
                    .unwrap();
                let marker_end = glyph
                    .children()
                    .find_map(|node| node.attribute("marker-end"))
                    .unwrap();
                assert_eq!(Some(local_url(marker_end).unwrap()), marker.attribute("id"));
            }
        }
        assert_eq!(
            svg.descendants()
                .filter(|node| node.attribute("data-et") == Some("life-line")
                    && node.attribute("id").is_some())
                .count(),
            6
        );
        assert!(
            groups().any(|node| node.attribute("class") == Some("actorPopupMenu")
                && node.attribute("id").is_some())
        );
        let message_markers: Vec<_> = svg
            .descendants()
            .filter(|node| node.attribute("data-et") == Some("message"))
            .filter_map(|node| node.attribute("marker-end").and_then(local_url))
            .collect();
        assert_eq!(message_markers.len(), 2);
        for id in message_markers {
            assert!(
                svg.descendants()
                    .any(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
            );
        }
    }
}

#[cfg(feature = "diagram-zenuml")]
#[test]
fn zenuml_cloud_icons_rebase_definitions_and_uses_per_participant_occurrence() {
    let source = r#"zenuml
@AzureFunction First
@AzureFunction Second
@Lambda Job
@Lambda Other
@EC2 Host
@SQS Queue
@SNS Topic
@IAM Policy
First->Second.run()
new Second
new Second
"#;
    let mounted = mount_two(source, "zenuml-one", "zenuml-two");
    let document = roxmltree::Document::parse(&mounted).unwrap();
    assert_unique_ids(&document);

    for svg in document
        .root_element()
        .children()
        .filter(|node| node.is_element())
    {
        for (kind, occurrences, ids_per_icon) in [
            ("azurefunction", 3, 1),
            ("lambda", 2, 2),
            ("ec2", 1, 2),
            ("sqs", 1, 2),
            ("sns", 1, 2),
            ("iam", 1, 2),
        ] {
            let icons: Vec<_> = svg
                .descendants()
                .filter(|node| node.attribute("data-icon") == Some(kind))
                .collect();
            assert_eq!(icons.len(), occurrences, "{kind} occurrences");
            for icon in icons {
                assert_eq!(
                    icon.descendants()
                        .filter(|node| node.attribute("id").is_some())
                        .count(),
                    ids_per_icon
                );
                if kind == "azurefunction" {
                    let paint = icon
                        .descendants()
                        .filter_map(|node| node.attribute("fill").and_then(local_url))
                        .next()
                        .expect("the lightning bolt uses a gradient");
                    let gradient = icon
                        .descendants()
                        .find(|node| {
                            node.has_tag_name("linearGradient")
                                && node.attribute("id") == Some(paint)
                        })
                        .expect("reference to this participant's gradient");
                    assert_eq!(
                        gradient
                            .children()
                            .filter(|node| node.has_tag_name("stop"))
                            .count(),
                        5
                    );
                }
            }
        }
    }
}
