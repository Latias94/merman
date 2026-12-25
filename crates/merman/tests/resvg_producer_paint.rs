#![cfg(all(
    feature = "png",
    feature = "native-fonts",
    any(
        all(
            feature = "diagram-flowchart",
            any(feature = "layout-dagre", feature = "layout-elk")
        ),
        all(
            feature = "diagram-agentflow",
            any(feature = "layout-dagre", feature = "layout-shoal")
        ),
        feature = "diagram-swimlane",
        feature = "diagram-tree-view",
        feature = "diagram-zenuml",
    ),
))]

use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};

#[cfg(any(
    all(feature = "diagram-agentflow", feature = "layout-shoal"),
    feature = "diagram-swimlane",
    feature = "diagram-tree-view",
    feature = "diagram-zenuml"
))]
fn resvg_svg(renderer: &Renderer, source: &str, mut request: SvgRequest) -> String {
    request.pipeline = Some(merman::svg::SvgPipeline::resvg_safe());
    let RenderOutput::Svg(Some(svg)) = renderer
        .render(RenderRequest::svg(source, OperationControl::new(), request))
        .unwrap()
    else {
        panic!("expected resvg-safe SVG");
    };
    svg.into_parts().0
}

#[cfg(any(
    all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ),
    all(feature = "diagram-agentflow", feature = "layout-dagre"),
    feature = "diagram-swimlane",
    feature = "diagram-tree-view",
))]
fn png(renderer: &Renderer, source: &str, request: SvgRequest) -> Vec<u8> {
    use merman::svg::export::{NativeFontOptions, RasterOptions};

    let fonts =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../merman-export/tests/fonts");
    let context = NativeFontOptions::default()
        .with_font_file(fonts.join("Cousine-Regular.ttf"))
        .with_font_file(fonts.join("Cousine-Bold.ttf"))
        .with_font_file(fonts.join("Cousine-Italic.ttf"))
        .load(&OperationControl::new())
        .unwrap();
    let RenderOutput::Png(Some(png)) = renderer
        .render(RenderRequest::png(
            source,
            OperationControl::new(),
            merman::PngRequest {
                svg: request,
                options: RasterOptions::default()
                    .with_scale(3.0)
                    .with_font_context(context),
            },
        ))
        .unwrap()
    else {
        panic!("expected PNG");
    };
    let mut reader = png::Decoder::new(std::io::Cursor::new(png.bytes()))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    pixels.truncate(info.buffer_size());
    pixels
}

#[cfg(any(
    all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ),
    all(
        feature = "diagram-agentflow",
        any(feature = "layout-dagre", feature = "layout-shoal")
    ),
    feature = "diagram-swimlane",
))]
mod palette {
    use super::*;
    use merman::{MermaidEngine, SourcePresentationConfig};

    fn renderer(layout: &str, theme: &str, look: &str) -> Renderer {
        Renderer::new().with_presentation_engine(MermaidEngine::new().with_site_config(
            SourcePresentationConfig::from_value(serde_json::json!({
                "layout": layout, "theme": theme, "look": look,
                "handDrawnSeed": 17,
                "htmlLabels": false, "flowchart": {"htmlLabels": false},
                "themeVariables": {
                    "borderColorArray": ["#E21C73", "#1BA06E", "#5D33DC", "#A23411", "#337A21", "#B07020", "#800F60", "#C42457", "#3388EB"],
                    "bkgColorArray": ["#15A8E0", "#FAD337", "#FFAAAA", "#BCF821", "#A2BBF0", "#30DCA9", "#F4DDEA", "#6AF2A3", "#EFB392"],
                    "clusterBkg": "#E0D8CF", "clusterBorder": "#584B40"
                }
            })),
        ))
    }

    #[cfg(any(
        all(
            feature = "diagram-flowchart",
            any(feature = "layout-dagre", feature = "layout-elk")
        ),
        all(feature = "diagram-agentflow", feature = "layout-dagre"),
        feature = "diagram-swimlane",
    ))]
    fn assert_png_colors(pixels: &[u8], colors: &[[u8; 4]]) {
        for color in colors {
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|&p| p == color)
                    .take(8)
                    .count()
                    == 8,
                "expected visible palette color {color:?}"
            );
        }
    }

    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    #[test]
    fn flowchart_container_slots_reach_png() {
        let source = "flowchart LR\nsubgraph Outer\nsubgraph Inner\nA --> B\nend\nend\nB --> C\n";
        for (layout, theme) in [
            #[cfg(feature = "layout-dagre")]
            ("dagre", "redux-color"),
            #[cfg(feature = "layout-elk")]
            ("elk", "redux-dark-color"),
        ] {
            let renderer = renderer(layout, theme, "classic");
            let pixels = png(&renderer, source, SvgRequest::default());
            assert_png_colors(
                &pixels,
                &[
                    [21, 168, 224, 255],
                    [226, 28, 115, 255],
                    [250, 211, 55, 255],
                    [27, 160, 110, 255],
                ],
            );
        }
    }

    #[cfg(all(feature = "diagram-agentflow", feature = "layout-dagre"))]
    #[test]
    fn agentflow_expanded_and_collapsed_container_slots_reach_png() {
        let source = "agentflow-beta LR\nflow Outer[\"Outer\"]\nstep[\"Build\"]@{ shape: tool }\nflow Closed[\"Closed\"]@{ view: collapsed }\nhidden[\"Hidden\"]@{ shape: task }\nend\nstep --> hidden\nend\nconnector api[\"API\"]\nhidden --> api\n";
        for look in ["classic", "handDrawn"] {
            let renderer = renderer("dagre", "redux-dark-color", look);
            let pixels = png(&renderer, source, SvgRequest::default());
            assert_png_colors(
                &pixels,
                &[
                    [106, 242, 163, 255],
                    [196, 36, 87, 255],
                    [239, 179, 146, 255],
                    [51, 136, 235, 255],
                ],
            );
        }
    }

    #[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
    #[test]
    fn agentflow_shoal_container_palette_reaches_native_paint_for_both_redux_themes() {
        let source = "agentflow-beta LR\nflow Outer[\"Outer\"]\nstep[\"Build\"]@{ shape: tool }\nflow Closed[\"Closed\"]@{ view: collapsed }\nhidden[\"Hidden\"]@{ shape: task }\nend\nstep --> hidden\nend\nconnector api[\"API\"]\nhidden --> api\n";
        for theme in ["redux-color", "redux-dark-color"] {
            for look in ["classic", "neo", "handDrawn"] {
                let renderer = renderer("shoal", theme, look);
                let svg = resvg_svg(&renderer, source, SvgRequest::default());
                let doc = roxmltree::Document::parse(&svg).unwrap();
                let tree = usvg::Tree::from_str(
                    &svg,
                    &usvg::Options::default(),
                    &usvg::Resolvers::default(),
                )
                .unwrap();
                for (id, stroke, fill) in [
                    ("Outer", [196, 36, 87], [106, 242, 163]),
                    ("Closed", [51, 136, 235], [239, 179, 146]),
                ] {
                    let node = doc
                        .descendants()
                        .find(|node| {
                            node.attribute("data-id") == Some(id) && node.has_attribute("id")
                        })
                        .unwrap();
                    let color =
                        |[r, g, b]: [u8; 3]| usvg::Paint::Color(usvg::Color::new_rgb(r, g, b));
                    let paths = paths_in(&tree, node.attribute("id").unwrap());
                    assert!(
                        paths.iter().any(|path| path
                            .stroke()
                            .is_some_and(|paint| { paint.paint() == &color(stroke) })),
                        "{theme} {look} {id} stroke"
                    );
                    assert!(
                        paths.iter().any(|path| path
                            .fill()
                            .is_some_and(|paint| { paint.paint() == &color(fill) })
                            || path
                                .stroke()
                                .is_some_and(|paint| { paint.paint() == &color(fill) })),
                        "{theme} {look} {id} fill"
                    );
                    if theme == "redux-dark-color" {
                        let text = node
                            .descendants()
                            .find(|element| element.has_tag_name("text"))
                            .unwrap();
                        assert!(
                            text.ancestors().take_while(|element| *element != node).any(
                                |element| element
                                    .attribute("style")
                                    .is_some_and(|style| style.contains("#0F172A"))
                            ),
                            "{look} {id} label needs dark ink on its light container"
                        );
                    }
                }
            }
        }
    }

    #[cfg(feature = "diagram-swimlane")]
    #[test]
    fn swimlane_redux_distinguishes_rough_hachure_from_both_outlines() {
        let source =
            "swimlane-beta LR\nsubgraph Lane\nsubgraph Inner\nA --> B\nend\nend\nB --> C\n";
        let renderer = renderer("swimlane", "redux-dark-color", "handDrawn");
        let pixels = png(&renderer, source, SvgRequest::default());
        assert_png_colors(
            &pixels,
            &[
                [21, 168, 224, 255],
                [226, 28, 115, 255],
                [250, 211, 55, 255],
                [27, 160, 110, 255],
            ],
        );

        let svg = resvg_svg(&renderer, source, SvgRequest::default());
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let lane = doc
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("cluster")
                    && node.attribute("data-id") == Some("Lane")
            })
            .unwrap();
        let tree =
            usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default())
                .unwrap();
        let paths = paths_in(&tree, lane.attribute("id").unwrap());
        assert_eq!(paths.len(), 3, "body outline, title hachure, title outline");
        assert!(paths.iter().all(|path| path.fill().is_none()));
        let border = usvg::Color::new_rgb(226, 28, 115);
        let background = usvg::Color::new_rgb(21, 168, 224);
        for (path, color) in paths.iter().zip([border, background, border]) {
            assert_eq!(path.stroke().unwrap().paint(), &usvg::Paint::Color(color));
        }
    }

    #[cfg(feature = "diagram-swimlane")]
    #[test]
    fn swimlane_neo_keeps_default_and_authored_borders_in_png() {
        let source =
            "swimlane-beta LR\nsubgraph Lane\nA --> B\nend\nB --> C\nstyle Lane stroke:#E21C73\n";
        let renderer = renderer("swimlane", "default", "neo");
        let pixels = png(&renderer, source, SvgRequest::default());
        assert_png_colors(&pixels, &[[88, 75, 64, 255], [226, 28, 115, 255]]);
    }
}

#[cfg(any(
    all(feature = "diagram-agentflow", feature = "layout-shoal"),
    feature = "diagram-swimlane",
    feature = "diagram-zenuml"
))]
fn paths_in<'a>(tree: &'a usvg::Tree, id: &str) -> Vec<&'a usvg::Path> {
    fn collect<'a>(node: &'a usvg::Node, paths: &mut Vec<&'a usvg::Path>) {
        match node {
            usvg::Node::Path(path) => paths.push(path),
            usvg::Node::Group(group) => {
                for child in group.children() {
                    collect(child, paths);
                }
            }
            _ => {}
        }
    }
    let mut paths = Vec::new();
    collect(tree.node_by_id(id).unwrap(), &mut paths);
    paths
}

#[cfg(feature = "diagram-tree-view")]
#[test]
fn tree_view_native_weight_reaches_file_and_description_without_changing_directories() {
    use merman::theme::{ThemeCompiler, ThemeSelection};

    fn weights(tree: &usvg::Group, result: &mut std::collections::BTreeMap<String, u16>) {
        for child in tree.children() {
            match child {
                usvg::Node::Text(text) => {
                    for chunk in text.chunks() {
                        result.insert(chunk.text().to_owned(), chunk.spans()[0].font().weight());
                    }
                }
                usvg::Node::Group(group) => weights(group, result),
                _ => {}
            }
        }
    }

    let renderer = Renderer::new();
    let source = "treeView-beta\nFolder/\n  File ## Comment\n";
    let weight_request = |weight| {
        let theme = ThemeCompiler::new().compile_json(format!(
            r#"{{"schema_version":2,"extends":"studio","typography":{{"mono":["Cousine","monospace"],"label_weight":{weight},"title_weight":400,"base_size_px":24}}}}"#
        ).as_bytes(), None).unwrap();
        SvgRequest::default().with_native_theme(ThemeSelection::compiled(theme))
    };
    let bold = weight_request(700);
    let svg = resvg_svg(&renderer, source, bold.clone());
    let options = usvg::Options::default();
    let mut fontdb = usvg::fontdb::Database::new();
    fontdb.load_font_data(
        include_bytes!("../../merman-export/tests/fonts/Cousine-Regular.ttf").to_vec(),
    );
    fontdb.load_font_data(
        include_bytes!("../../merman-export/tests/fonts/Cousine-Bold.ttf").to_vec(),
    );
    let font_resolver = usvg::FontdbResolver::new(move || fontdb);
    let resolvers = usvg::Resolvers {
        font: &font_resolver,
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&svg, &options, &resolvers).unwrap();
    let mut actual = Default::default();
    weights(tree.root(), &mut actual);
    assert_eq!(actual["Folder"], 400);
    assert_eq!(actual["File"], 700);
    assert_eq!(actual["Comment"], 700);
    assert_ne!(
        png(&renderer, source, bold),
        png(&renderer, source, weight_request(400))
    );
}

#[cfg(feature = "diagram-zenuml")]
#[test]
fn zenuml_database_gets_a_theme_outline_and_actor_keeps_its_asset_stroke() {
    use merman::{MermaidEngine, SourcePresentationConfig};

    let renderer = Renderer::new().with_presentation_engine(MermaidEngine::new().with_site_config(
        SourcePresentationConfig::from_value(serde_json::json!({
            "themeVariables": {"zenuml": {"actorTextColor": "#204080", "actorBorderColor": "#E21C73"}}
        })),
    ));
    let source = "zenuml\n@Actor Alice\n@Database Data\nAlice->Data: Write\n";
    let mut svg = resvg_svg(&renderer, source, SvgRequest::default());
    let document = roxmltree::Document::parse(&svg).unwrap();
    let mut icons = ["actor", "database"].map(|kind| {
        let icon = document
            .descendants()
            .find(|node| node.has_tag_name("g") && node.attribute("data-icon") == Some(kind))
            .unwrap();
        (icon.range().start + "<g".len(), kind)
    });
    icons.sort_by_key(|(position, _)| std::cmp::Reverse(*position));
    for (position, kind) in icons {
        svg.insert_str(position, &format!(r#" id="{kind}-icon""#));
    }
    let tree =
        usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default()).unwrap();
    let database = paths_in(&tree, "database-icon");
    assert_eq!(database.len(), 1);
    let ink = usvg::Paint::Color(usvg::Color::new_rgb(32, 64, 128));
    let border = usvg::Paint::Color(usvg::Color::new_rgb(226, 28, 115));
    assert_eq!(database[0].fill().unwrap().paint(), &ink);
    assert_eq!(database[0].stroke().unwrap().paint(), &border);
    assert_eq!(database[0].stroke().unwrap().width().get(), 1.0);
    let actor = paths_in(&tree, "actor-icon");
    assert!(!actor.is_empty());
    for path in actor {
        assert_eq!(path.stroke().unwrap().paint(), &ink);
    }
}
