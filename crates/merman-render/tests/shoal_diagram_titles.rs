#![cfg(all(feature = "all-diagrams", feature = "layout-shoal"))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::theme::{Appearance, NativeTheme};
use merman_render::{LayoutAdaptation, LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::{Document, Node};

const TITLE: &str = "A long title for the public drawing showing several stages of the order process from validation through the final settlement and reporting steps";

fn render(body: &str, title: bool, adaptation: LayoutAdaptation) -> String {
    let mut source =
        String::from("---\nconfig: {layout: shoal, look: handDrawn, htmlLabels: false}\n");
    if title {
        source.push_str("title: ");
        source.push_str(TITLE);
        source.push('\n');
    }
    source.push_str("---\n");
    source.push_str(body);
    let diagram = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap_or_else(|error| panic!("{body}: {error}"))
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    family::prepare(
        diagram.presentation(),
        &LayoutOptions::headless_svg_defaults()
            .with_container_size(420.0, 600.0)
            .with_adaptation(adaptation),
        session,
    )
    .unwrap_or_else(|error| panic!("{body}: {error}"))
    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
    .unwrap_or_else(|error| panic!("{body}: {error}"))
    .svg()
    .to_owned()
}

fn viewport(document: &Document<'_>) -> [f64; 4] {
    document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|part| part.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

fn coordinate(node: Node<'_, '_>, name: &str) -> f64 {
    node.attribute(name).unwrap().parse().unwrap()
}

#[test]
fn fit_width_titles_share_the_requested_width_and_clear_the_painted_graph() {
    for (body, class) in [
        ("flowchart TD\nA --> B\n", "flowchartTitleText"),
        (
            "agentflow-beta TB\nflow Main\nA --> B\nend\n",
            "agentflowTitleText",
        ),
        (
            "swimlane-beta TD\nsubgraph Lane\nA --> B\nend\n",
            "flowchartTitleText",
        ),
        (
            "stateDiagram-v2\n[*] --> InProgress\nInProgress --> [*]\n",
            "statediagramTitleText",
        ),
        ("erDiagram\nA ||--|| B : owns\n", "erDiagramTitleText"),
        (
            "requirementDiagram\nrequirement A {\n id: 1\n}\n",
            "requirementDiagramTitleText",
        ),
        (
            "usecase-beta\ndirection TB\nA --> B\n",
            "usecaseDiagramTitleText",
        ),
        (
            "architecture-beta\nservice api(server)[API]\n",
            "architectureDiagramTitleText",
        ),
        ("C4Context\nSystem(api, \"API\")\n", "c4-diagram-title"),
    ] {
        let untitled = render(body, false, LayoutAdaptation::FitWidth);
        let natural = render(body, true, LayoutAdaptation::None);
        let fitted = render(body, true, LayoutAdaptation::FitWidth);
        let content = Document::parse(&untitled).unwrap();
        let content_box = viewport(&content);
        let geometry: String = content
            .root_element()
            .children()
            .filter(|node| {
                node.is_element() && node.attribute("class") != Some("merman-theme-canvas")
            })
            .map(|node| &untitled[node.range()])
            .collect();
        let paint = merman_render_core::svg_bounds::svg_emitted_bounds_from_svg(&geometry)
            .unwrap_or_else(|| panic!("{class}: missing painted geometry"));
        let natural_box = viewport(&Document::parse(&natural).unwrap());
        let document = Document::parse(&fitted).unwrap();
        let fitted_box = viewport(&document);
        assert!(natural_box[2] > 420.0, "{class}: {natural_box:?}");
        assert!(
            fitted_box[2] <= 420.0,
            "{class}: {fitted_box:?}; untitled: {content_box:?}"
        );
        let title = document
            .descendants()
            .find(|node| node.attribute("class") == Some(class))
            .unwrap_or_else(|| panic!("missing {class}"));
        let rows: Vec<_> = title
            .children()
            .filter(|node| node.has_tag_name("tspan"))
            .collect();
        assert!(rows.len() > 1, "{class}: title did not wrap");
        let text = rows
            .iter()
            .map(|row| row.text().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            text.join(" "),
            TITLE,
            "{class}: title changed during wrapping"
        );
        let x = coordinate(title, "x");
        for row in &rows {
            assert_eq!(coordinate(*row, "x"), x, "{class}: row is not centered");
            let half_width = coordinate(*row, "textLength") / 2.0;
            assert!(
                x - half_width >= fitted_box[0],
                "{class}: title left overflow"
            );
            assert!(
                x + half_width <= fitted_box[0] + fitted_box[2],
                "{class}: title right overflow"
            );
        }
        let first = coordinate(rows[0], "y");
        let last = coordinate(*rows.last().unwrap(), "y");
        assert!(first > fitted_box[1], "{class}: title top overflow");
        assert!(
            last > first && last < paint.min_y,
            "{class}: title bottom baseline {last} reaches the graph at {}",
            paint.min_y,
        );
    }
}
