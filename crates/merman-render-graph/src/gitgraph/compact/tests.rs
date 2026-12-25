use merman_model::{
    OperationControl,
    families::git_graph::{GitGraphBranch, GitGraphCommit},
    family::DiagramFamilyId,
    presentation::PresentationConfig,
};
use merman_render_core::{
    Error,
    paint_scene::{
        draw_list::{
            DrawGroup, DrawItem, DrawList, DrawPathCommand, DrawRole, DrawText, DrawTextBaseline,
        },
        positioned::{Affine, Point},
        write_svg,
    },
    resources::{RenderResourcePolicy, ResourceLimitId},
    root_svg::RootViewportContext,
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::{BuiltinPreset, FamilyTheme, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::{Value, json};

use super::*;
use crate::gitgraph::{prepare_gitgraph_diagram, render_gitgraph_diagram_svg_model, test_config};

fn history(direction: &str) -> GitGraphDiagramModel {
    let commits = [
        ("root", "main", 0, &[][..], &[][..]),
        ("side", "side lane", 1, &["root"][..], &[][..]),
        ("trunk", "main", 2, &["root"][..], &[][..]),
        (
            "joined",
            "main",
            3,
            &["trunk", "side"][..],
            &["v1", "release & docs"][..],
        ),
        ("picked", "main", 4, &["joined", "side"][..], &["pick"][..]),
    ];
    GitGraphDiagramModel {
        diagram_type: "gitGraph".into(),
        direction: direction.into(),
        current_branch: "main".into(),
        title: Some("  History & releases  ".into()),
        acc_title: Some("Repository history".into()),
        acc_descr: Some("Two lanes\nand a merge.".into()),
        branches: ["main", "side lane"]
            .into_iter()
            .map(|name| GitGraphBranch { name: name.into() })
            .collect(),
        commits: commits
            .into_iter()
            .enumerate()
            .map(
                |(seq, (id, branch, commit_type, parents, tags))| GitGraphCommit {
                    id: id.into(),
                    branch: branch.into(),
                    seq: seq as i64,
                    commit_type,
                    parents: parents.iter().map(|parent| (*parent).into()).collect(),
                    tags: tags.iter().map(|tag| (*tag).into()).collect(),
                    message: String::new(),
                    custom_type: None,
                    custom_id: Some(true),
                },
            )
            .collect(),
        warning_facts: Vec::new(),
    }
}

struct Fixture {
    model: GitGraphDiagramModel,
    config: PresentationConfig,
    layout: GitGraphDiagramLayout,
    typography: GitGraphTypographyThemePlan,
    measurer: DeterministicTextMeasurer,
}

impl Fixture {
    fn new(model: GitGraphDiagramModel, config: Value, native: Option<&FamilyTheme>) -> Self {
        let config = test_config(config);
        let measurer = DeterministicTextMeasurer::default();
        let (layout, typography) =
            prepare_gitgraph_diagram(&model, &config, native, &measurer).unwrap();
        Self {
            model,
            config,
            layout,
            typography,
            measurer,
        }
    }

    fn project<T>(
        &self,
        work: &OperationWorkMeter,
        visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
    ) -> Result<T> {
        with_gitgraph_compact_scene(
            &self.layout,
            &self.model,
            &self.typography,
            &self.config,
            Some("Frontmatter title"),
            &self.measurer,
            &context(work),
            None,
            true,
            visit,
        )
    }

    fn svg(&self) -> String {
        render_gitgraph_diagram_svg_model(
            &self.layout,
            &self.model,
            &self.typography,
            &self.config,
            Some("Frontmatter title"),
            &self.measurer,
            &context(&meter()),
        )
        .unwrap()
        .into_string_for(DiagramFamilyId::GIT_GRAPH)
        .unwrap()
    }

    fn draw(&self) -> DrawList {
        let work = meter();
        self.project(&work, |scene| {
            DrawList::from_paint_scene("gitGraph", scene, Default::default(), &work)
        })
        .unwrap()
    }
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::interactive())
}

fn context(work: &OperationWorkMeter) -> GitGraphSvgContext<'_> {
    let id = SvgId::new("history").unwrap();
    GitGraphSvgContext {
        diagram_id: id,
        viewport: RootViewportContext::new(DiagramFamilyId::GIT_GRAPH, id).with_canvas_padding(4.0),
        work_meter: work,
    }
}

fn approx(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
}

fn number(node: Node<'_, '_>, name: &str) -> f64 {
    node.attribute(name).unwrap().parse().unwrap()
}

fn numbers(input: &str) -> impl Iterator<Item = f64> + '_ {
    input
        .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
        .filter(|value| !value.is_empty())
        .map(|value| value.parse().unwrap())
}

fn svg_transform(node: Node<'_, '_>) -> Affine {
    node.ancestors()
        .filter_map(|node| node.attribute("transform"))
        .fold(Affine::IDENTITY, |parent, transform| {
            let local =
                transform
                    .split_terminator(')')
                    .fold(Affine::IDENTITY, |affine, operation| {
                        let (kind, args) = operation.trim().split_once('(').unwrap();
                        let args: Vec<_> = numbers(args).collect();
                        affine
                            * match (kind, args.as_slice()) {
                                ("translate", &[x, y]) => Affine::translate((x, y)),
                                ("rotate", &[degrees, x, y]) => {
                                    Affine::rotate_about(degrees.to_radians(), Point::new(x, y))
                                }
                                _ => panic!("unsupported fixture transform: {transform}"),
                            }
                    });
            local * parent
        })
}

fn draw_transform(group: &DrawGroup) -> Affine {
    group
        .effects
        .and_then(|effects| effects.transform)
        .map_or(Affine::IDENTITY, |transform| {
            let [[xx, xy], [yx, yy]] = transform.columns;
            let [tx, ty] = transform.translation;
            Affine::new([xx, xy, yx, yy, tx, ty])
        })
}

fn compare_points(drawn: Point, svg: Point) {
    approx(drawn.x, svg.x);
    approx(drawn.y, svg.y);
}

fn compare_geometry(fixture: &Fixture, draw: &DrawList) {
    let svg = fixture.svg();
    let doc = Document::parse(&svg).unwrap();
    let mut view_box = numbers(doc.root_element().attribute("viewBox").unwrap());
    let frame = draw.viewport().view_box;
    for actual in [frame.x, frame.y, frame.width, frame.height] {
        approx(actual, view_box.next().unwrap());
    }
    assert!(view_box.next().is_none());
    assert_eq!(
        draw.metadata().title.as_deref(),
        doc.root_element()
            .children()
            .find(|node| node.has_tag_name("title"))
            .and_then(|node| node.text())
    );
    assert_eq!(
        draw.metadata().description.as_deref(),
        doc.root_element()
            .children()
            .find(|node| node.has_tag_name("desc"))
            .and_then(|node| node.text())
    );
    let svg_items = doc
        .descendants()
        .filter(|node| {
            matches!(
                node.tag_name().name(),
                "line" | "rect" | "text" | "path" | "circle" | "polygon"
            )
        })
        .collect::<Vec<_>>();
    let scene_items = draw
        .groups()
        .iter()
        .flat_map(|group| group.items.iter().map(move |item| (group, item)))
        .collect::<Vec<_>>();
    assert_eq!(scene_items.len(), svg_items.len());
    for ((group, item), node) in scene_items.into_iter().zip(svg_items) {
        let scene = draw_transform(group);
        let svg = svg_transform(node);
        let point = |x, y| Point::new(number(node, x), number(node, y));
        match (item, node.tag_name().name()) {
            (DrawItem::Rect { bounds, radius, .. }, "rect") => {
                compare_points(
                    scene * Point::new(bounds.x, bounds.y),
                    svg * point("x", "y"),
                );
                approx(bounds.width, number(node, "width"));
                approx(bounds.height, number(node, "height"));
                assert_eq!(
                    *radius,
                    node.attribute("rx")
                        .map_or(0.0, |value| value.parse().unwrap())
                );
            }
            (
                DrawItem::Circle {
                    center: [x, y],
                    radius,
                    ..
                },
                "circle",
            ) => {
                compare_points(scene * Point::new(*x, *y), svg * point("cx", "cy"));
                approx(*radius, number(node, "r"));
            }
            (DrawItem::Polygon { points, .. }, "polygon") => {
                let svg_points = numbers(node.attribute("points").unwrap()).collect::<Vec<_>>();
                assert_eq!(points.len(), 6);
                for ([x, y], &[px, py]) in points.iter().zip(svg_points.as_chunks::<2>().0) {
                    compare_points(scene * Point::new(*x, *y), svg * Point::new(px, py));
                }
            }
            (DrawItem::Path(path), "line") => {
                let [
                    DrawPathCommand::MoveTo { end: [x1, y1] },
                    DrawPathCommand::LineTo { end: [x2, y2] },
                ] = path.commands.as_slice()
                else {
                    panic!("expected a straight line: {path:?}");
                };
                compare_points(scene * Point::new(*x1, *y1), svg * point("x1", "y1"));
                compare_points(scene * Point::new(*x2, *y2), svg * point("x2", "y2"));
            }
            (DrawItem::Path(path), "path") if group.role == DrawRole::Edge => {
                let mut tokens = node
                    .attribute("d")
                    .unwrap()
                    .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
                    .filter(|token| !token.is_empty());
                for command in &path.commands {
                    let kind = tokens.next().unwrap();
                    let mut scalar = || tokens.next().unwrap().parse::<f64>().unwrap();
                    match (command, kind) {
                        (DrawPathCommand::MoveTo { end }, "M")
                        | (DrawPathCommand::LineTo { end }, "L") => {
                            approx(end[0], scalar());
                            approx(end[1], scalar());
                        }
                        (
                            DrawPathCommand::ArcTo {
                                radii,
                                x_axis_rotation_deg,
                                large_arc,
                                clockwise,
                                end,
                            },
                            "A",
                        ) => {
                            approx(radii[0], scalar());
                            approx(radii[1], scalar());
                            approx(*x_axis_rotation_deg, scalar());
                            assert_eq!(*large_arc, scalar() == 1.0);
                            assert_eq!(*clockwise, scalar() == 1.0);
                            approx(end[0], scalar());
                            approx(end[1], scalar());
                        }
                        _ => panic!("unexpected path command: {kind} {command:?}"),
                    }
                }
                assert!(tokens.next().is_none());
                assert_eq!(path.paint.stroke.unwrap().line_cap, SceneLineCap::Round);
            }
            (DrawItem::Path(path), "path") => {
                let offsets = path
                    .commands
                    .iter()
                    .map(|command| match command {
                        DrawPathCommand::MoveTo { end } | DrawPathCommand::LineTo { end } => *end,
                        _ => panic!("reverse glyph needs straight segments"),
                    })
                    .collect::<Vec<_>>();
                let svg_coords = node.attribute("d").unwrap().replace(['M', 'L'], " ");
                assert_eq!(
                    offsets.as_flattened(),
                    &numbers(&svg_coords).collect::<Vec<_>>()
                );
            }
            (DrawItem::Text(text), "text") if text.baseline == DrawTextBaseline::Central => {
                let row = node.first_element_child().unwrap();
                assert_eq!(row.text(), Some(text.text.as_str()));
                assert_eq!(row.attribute("dy"), Some("1em"));
                approx(text.position[0], (svg * Point::ORIGIN).x);
                let card = node
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .prev_sibling_element()
                    .unwrap();
                assert!(card.has_tag_name("rect"));
                let center = svg_transform(card)
                    * Point::new(
                        number(card, "x"),
                        number(card, "y") + number(card, "height") / 2.0,
                    );
                approx(text.position[1], center.y);
            }
            (DrawItem::Text(text), "text") => {
                assert_eq!(node.text(), Some(text.text.as_str()));
                let [x, y] = text.position;
                compare_points(scene * Point::new(x, y), svg * point("x", "y"));
                assert_eq!(text.baseline, DrawTextBaseline::Alphabetic);
            }
            _ => panic!("paint order diverged: {item:?} vs {node:?}"),
        }
    }
}

fn labels(draw: &DrawList) -> impl Iterator<Item = &DrawText> {
    draw.groups()
        .iter()
        .flat_map(|group| &group.items)
        .filter_map(|item| match item {
            DrawItem::Text(text) => Some(text),
            _ => None,
        })
}

#[test]
fn classic_and_native_geometry_follow_svg_paint_order_in_every_orientation() {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::PaperCut, None)
        .unwrap();
    let dark = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Blueprint, None)
        .unwrap();
    for native in [
        None,
        Some(theme.family("gitGraph")),
        Some(dark.family("gitGraph")),
    ] {
        for direction in ["LR", "TB", "BT"] {
            for parallel in [false, true] {
                let fixture = Fixture::new(
                    history(direction),
                    json!({"gitGraph": {
                        "parallelCommits": parallel, "diagramPadding": 3, "titleTopMargin": 21, "useMaxWidth": false
                    }}),
                    native,
                );
                let draw = fixture.draw();
                compare_geometry(&fixture, &draw);
                assert_eq!(fixture.layout.parallel_commits, parallel);
                let axis = |id| {
                    let commit = fixture
                        .layout
                        .commits
                        .iter()
                        .find(|commit| commit.id == id)
                        .unwrap();
                    if direction == "LR" {
                        commit.x
                    } else {
                        commit.y
                    }
                };
                if parallel {
                    assert_eq!(axis("side"), axis("trunk"));
                } else {
                    assert_ne!(axis("side"), axis("trunk"));
                }
                assert_eq!(axis("root") > axis("joined"), direction == "BT");
                let arrows: Vec<_> = draw
                    .groups()
                    .iter()
                    .filter(|group| group.role == DrawRole::Edge)
                    .collect();
                assert_eq!(arrows.len(), 6);
                assert!(arrows.iter().any(|group| matches!(&group.items[0], DrawItem::Path(path) if path.commands.iter().any(|cmd| matches!(cmd, DrawPathCommand::ArcTo { .. })))));
                let text: Vec<_> = labels(&draw).map(|label| label.text.as_str()).collect();
                let tag_idx = text
                    .iter()
                    .position(|&label| label == "release & docs")
                    .unwrap();
                assert_eq!(
                    &text[tag_idx - 1..=tag_idx + 1],
                    ["joined", "release & docs", "v1"]
                );
                assert!(!text.contains(&"picked"));
                assert_eq!(text.last(), Some(&"History & releases"));
            }
        }
    }
}

#[test]
fn branch_rows_use_resvg_safe_centers_and_preserve_parity_row_order() {
    for direction in ["LR", "TB", "BT"] {
        for theme in ["default", "redux"] {
            let mut model = history(direction);
            model.branches[1].name = "\n upper\\n<BR /> lower \n".into();
            for commit in &mut model.commits {
                if commit.branch == "side lane" {
                    commit.branch.clone_from(&model.branches[1].name);
                }
            }
            let fixture = Fixture::new(
                model,
                json!({"theme": theme, "themeVariables": {"fontSize": "20px", "noteFontWeight": "600"}}),
                None,
            );
            let parity = fixture.svg();
            let doc = Document::parse(&parity).unwrap();
            let class = |node: Node<'_, '_>, value: &str| {
                node.attribute("class")
                    .is_some_and(|class| class.split_ascii_whitespace().any(|class| class == value))
            };
            let rect = doc
                .descendants()
                .find(|node| class(*node, "label1") && node.has_tag_name("rect"))
                .unwrap();
            let group = doc
                .descendants()
                .find(|node| class(*node, "branch-label1"))
                .unwrap();
            let parity_rows: Vec<_> = group
                .descendants()
                .filter(|node| node.has_tag_name("tspan"))
                .collect();
            assert_eq!(
                parity_rows
                    .iter()
                    .map(|row| row.text().unwrap_or(""))
                    .collect::<Vec<_>>(),
                ["", "upper", "", "lower", ""]
            );
            assert!(
                parity_rows
                    .iter()
                    .all(|row| row.attribute("dy") == Some("1em"))
            );
            let center = svg_transform(rect)
                * Point::new(
                    number(rect, "x"),
                    number(rect, "y") + number(rect, "height") / 2.0,
                );
            let draw = fixture.draw();
            let rows: Vec<_> = labels(&draw)
                .filter(|label| ["upper", "lower"].contains(&label.text.as_str()))
                .collect();
            assert_eq!(rows.len(), 2);
            for (label, offset) in rows.into_iter().zip([-10.0, 10.0]) {
                approx(label.position[0], (svg_transform(group) * Point::ORIGIN).x);
                approx(label.position[1], center.y + offset);
                assert_eq!(label.dy, 0.0);
                assert_eq!(label.baseline, DrawTextBaseline::Central);
                assert_eq!(label.style.weight, (theme == "redux").then_some(600));
            }
            let work = meter();
            let compact = fixture
                .project(&work, |scene| {
                    write_svg(scene, context(&work).diagram_id, &work)
                })
                .unwrap();
            let compact_doc = Document::parse(&compact).unwrap();
            let upper = compact_doc
                .descendants()
                .find(|node| node.has_tag_name("text") && node.text() == Some("upper"))
                .unwrap();
            assert_eq!(upper.attribute("dominant-baseline"), Some("central"));
            assert_eq!(upper.attribute("alignment-baseline"), Some("central"));
            approx(number(upper, "y"), center.y - 10.0);
        }
    }
}

#[test]
fn classic_and_native_commit_and_label_paints_use_their_theme_roles() {
    let options = json!({"themeVariables": {
        "git0": "#010203", "gitInv0": "#040506", "primaryColor": "#070809",
        "commitLabelBackground": "rgba(10, 20, 30, .8)", "commitLineColor": "#1a2b3c"
    }});
    let classic = Fixture::new(history("LR"), options, None).draw();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::PaperCut, None)
        .unwrap();
    let family = theme.family("gitGraph");
    let native = Fixture::new(history("LR"), json!({}), Some(family)).draw();
    for (draw, native) in [(&classic, false), (&native, true)] {
        let ink = if native {
            solid(family.data.ink(0))
        } else {
            solid(Color::rgb(1, 2, 3))
        };
        let surface = if native {
            solid(family.roles.surface_node)
        } else {
            solid(Color::rgb(7, 8, 9))
        };
        let glyphs: Vec<_> = draw
            .groups()
            .iter()
            .filter(|group| group.role == DrawRole::Node)
            .map(|group| group.items.as_slice())
            .collect();
        let [normal, reverse, highlight, merge, cherry_pick] = glyphs.as_slice() else {
            panic!("five commit glyphs")
        };
        assert!(
            matches!(normal, [DrawItem::Circle { radius: 10.0, paint, .. }] if paint.fill.unwrap().red == ink.red)
        );
        assert!(
            matches!(reverse, [DrawItem::Circle { .. }, DrawItem::Path(cross)] if cross.commands.len() == 4 && cross.paint.stroke.unwrap().width == if native { 2.0 } else { 3.0 })
        );
        assert!(
            matches!(highlight, [DrawItem::Rect { bounds, paint, .. }, DrawItem::Rect { paint: inner, .. }] if bounds.width == 20.0 && paint.fill.unwrap().red == if native { ink.red } else { 4.0 } && inner.fill.unwrap().red == surface.red)
        );
        assert!(
            matches!(merge, [DrawItem::Circle { center: first, radius: 10.0, .. }, DrawItem::Circle { center: second, radius: 6.0, paint }] if first == second && paint.fill.unwrap().red == surface.red)
        );
        assert!(matches!(
            cherry_pick,
            [
                DrawItem::Circle { .. },
                DrawItem::Circle { radius: 2.75, .. },
                DrawItem::Circle { radius: 2.75, .. },
                DrawItem::Path(_),
                DrawItem::Path(_)
            ]
        ));
        let [
            DrawItem::Path(spine),
            DrawItem::Rect { paint: branch, .. },
            DrawItem::Text(text),
        ] = draw.groups()[0].items.as_slice()
        else {
            panic!("main branch")
        };
        assert_eq!(spine.paint.stroke.unwrap().dash, Some([2.0, 2.0]));
        if native {
            assert_eq!(
                spine.paint.stroke.unwrap().width,
                family.form.connector_width
            );
            assert_eq!(branch.fill.unwrap().red, solid(family.data.fill(0)).red);
            assert_eq!(text.style.fill.red, solid(family.data.fill_ink(0)).red);
            assert_eq!(text.style.weight, Some(family.typography.label_weight));
            assert_eq!(
                labels(draw).last().unwrap().style.weight,
                Some(family.typography.title_weight)
            );
        } else {
            assert_eq!(spine.paint.stroke.unwrap().color.red, 26.0);
            assert_eq!(branch.fill.unwrap().red, 1.0);
            let backplate = draw
                .groups()
                .iter()
                .find(|group| group.id.as_deref() == Some("commit-label"))
                .unwrap();
            assert!(
                matches!(&backplate.items[0], DrawItem::Rect { paint, .. } if paint.fill.unwrap().alpha == 0.4)
            );
        }
        let tag = draw
            .groups()
            .iter()
            .find(|group| group.id.as_deref() == Some("tag"))
            .unwrap();
        let [
            DrawItem::Polygon { paint, .. },
            DrawItem::Circle { radius: 1.5, .. },
            DrawItem::Text(_),
        ] = tag.items.as_slice()
        else {
            panic!("tag paint order")
        };
        if native {
            assert_eq!(
                paint.fill.unwrap().red,
                solid(family.roles.surface_callout).red
            );
            assert_eq!(paint.stroke.unwrap().width, family.form.stroke_width);
        }
    }
}

#[test]
fn compact_uses_parent_size_for_em_and_rejects_positive_rem() {
    for (commit, tag, commit_size, tag_size) in [
        ("150%", "1.5em", 36.0, 36.0),
        ("1e-999fr", "-1px", 24.0, 24.0),
    ] {
        let fixture = Fixture::new(
            history("LR"),
            json!({"themeVariables": {
                "fontSize": "24px", "commitLabelFontSize": commit, "tagLabelFontSize": tag
            }}),
            None,
        );
        let draw = fixture.draw();
        for (label, size) in [
            ("main", 24.0),
            ("root", commit_size),
            ("release & docs", tag_size),
        ] {
            assert_eq!(
                labels(&draw)
                    .find(|text| text.text == label)
                    .unwrap()
                    .style
                    .size,
                size
            );
        }
    }
    for (commit, tag) in [("1.25REM", "1.5em"), ("150%", "1.25rem")] {
        let fixture = Fixture::new(
            history("LR"),
            json!({"themeVariables": {
                "fontSize": "24px", "commitLabelFontSize": commit, "tagLabelFontSize": tag
            }}),
            None,
        );
        assert_unsupported(&fixture, "font size");
    }
}

#[test]
fn generated_palettes_and_missing_numbered_rules_preserve_svg_paint() {
    for (theme, card_color, card_stroke, text_color, weight) in [
        ("redux", 113.0, Some(97.0), 97.0, Some(650)),
        ("redux-dark", 113.0, Some(97.0), 97.0, Some(650)),
        ("redux-color", 177.0, Some(177.0), 97.0, Some(650)),
        ("redux-dark-color", 113.0, Some(177.0), 97.0, Some(650)),
        ("neo", 145.0, None, 65.0, None),
        ("neo-dark", 145.0, None, 65.0, None),
    ] {
        let fixture = Fixture::new(
            history("LR"),
            json!({"theme": theme, "themeVariables": {
                "nodeBorder": "#616263", "mainBkg": "#717273", "textColor": "#919293",
                "borderColorArray": ["#a1a2a3", "#b1b2b3"], "gitBranchLabel1": "#414243",
                "noteFontWeight": "650", "strokeWidth": "2.5px"
            }}),
            None,
        );
        let draw = fixture.draw();
        compare_geometry(&fixture, &draw);
        let [
            DrawItem::Path(line),
            DrawItem::Rect { paint, .. },
            DrawItem::Text(text),
        ] = draw.groups()[1].items.as_slice()
        else {
            panic!("side branch")
        };
        assert_eq!(line.paint.stroke.unwrap().dash, Some([4.0, 2.0]));
        assert_eq!(line.paint.stroke.unwrap().width, 2.5);
        assert_eq!(paint.fill.unwrap().red, card_color, "{theme}");
        assert_eq!(
            paint.stroke.map(|stroke| stroke.color.red),
            card_stroke,
            "{theme}"
        );
        assert_eq!(text.style.fill.red, text_color, "{theme}");
        assert_eq!(text.style.weight, weight, "{theme}");
        let main = draw
            .groups()
            .iter()
            .find(|group| group.role == DrawRole::Node)
            .unwrap();
        assert!(
            matches!(&main.items[0], DrawItem::Circle { paint, .. } if paint.fill.unwrap().red == 97.0 && paint.stroke.unwrap().color.red == 97.0)
        );
    }

    let fixture = Fixture::new(
        history("LR"),
        json!({"themeVariables": {"THEME_COLOR_LIMIT": 1, "textColor": "#123456"}}),
        None,
    );
    let draw = fixture.draw();
    let [
        DrawItem::Path(_),
        DrawItem::Rect { paint, .. },
        DrawItem::Text(text),
    ] = draw.groups()[1].items.as_slice()
    else {
        panic!("side branch without a numbered CSS rule")
    };
    // The generic .branch-label selector does not match the numbered class.
    assert_eq!(paint.fill.unwrap(), text.style.fill);
    assert_eq!(text.style.fill.red, 18.0);
    assert!(paint.stroke.is_none());
    assert!(
        draw.groups()
            .iter()
            .filter(|group| group.role == DrawRole::Edge)
            .count()
            < fixture.layout.arrows.len()
    );
}

#[test]
fn source_entities_are_decoded_for_paint_and_accessibility() {
    let mut model = history("LR");
    model.title = Some("History #amp; releases".into());
    model.acc_title = Some("Repository #amp; history".into());
    model.acc_descr = Some("Release #169; 2026".into());
    model.branches[1].name = "side #amp; lane".into();
    model.commits[1].branch.clone_from(&model.branches[1].name);
    model.commits[0].tags.push("release #65;".into());
    let fixture = Fixture::new(model, json!({}), None);
    let draw = fixture.draw();
    compare_geometry(&fixture, &draw);
    assert_eq!(
        draw.metadata().title.as_deref(),
        Some("Repository & history")
    );
    assert_eq!(
        draw.metadata().description.as_deref(),
        Some("Release © 2026")
    );
    let text: Vec<_> = labels(&draw).map(|label| label.text.as_str()).collect();
    assert!(text.contains(&"side & lane"));
    assert!(text.contains(&"release A"));
    assert_eq!(text.last(), Some(&"History & releases"));
}

#[test]
fn hidden_or_zero_size_labels_do_not_emit_text_and_rotation_is_optional() {
    let fixture = Fixture::new(
        history("LR"),
        json!({"gitGraph": {"rotateCommitLabel": false, "showBranches": false, "showCommitLabel": false},
            "themeVariables": {"commitLabelFontSize": "var(--size)"}}),
        None,
    );
    let draw = fixture.draw();
    compare_geometry(&fixture, &draw);
    assert!(draw.groups().iter().all(|group| group.effects.is_none()));
    assert_eq!(
        labels(&draw)
            .map(|label| label.text.as_str())
            .collect::<Vec<_>>(),
        ["release & docs", "v1", "pick", "History & releases"]
    );

    let fixture = Fixture::new(
        history("TB"),
        json!({"themeVariables": {"fontSize": "0px", "commitLabelFontSize": "0rem", "tagLabelFontSize": "0px"}}),
        None,
    );
    let draw = fixture.draw();
    assert_eq!(
        labels(&draw)
            .map(|label| label.text.as_str())
            .collect::<Vec<_>>(),
        ["History & releases"]
    );
}

#[test]
fn profile_rejects_unrepresentable_paint_before_visiting() {
    for (config, reason) in [
        #[cfg(feature = "rough-svg")]
        (json!({"look": "handDrawn"}), "hand-drawn"),
        (json!({"themeCSS": ".commit {fill:red}"}), "theme CSS"),
        (
            json!({"themeVariables": {"git0": "var(--paint)"}}),
            "unresolved paint",
        ),
        (
            json!({"themeVariables": {"fontFamily": "var(--font)"}}),
            "font stack",
        ),
        (
            json!({"themeVariables": {"commitLabelFontSize": "var(--size)"}}),
            "font size",
        ),
        (
            json!({"themeVariables": {"commitLabelFontSize": "12px;fill:red"}}),
            "font size",
        ),
        (
            json!({"theme": "redux", "themeVariables": {"noteFontWeight": "var(--weight)"}}),
            "font weight",
        ),
        (
            json!({"themeVariables": {"strokeWidth": "var(--width)"}}),
            "stroke width",
        ),
        (
            json!({"theme": "neo", "themeVariables": {"useGradient": true}}),
            "gradient",
        ),
        (
            json!({"theme": "redux", "themeVariables": {"dropShadow": "url(#drop-shadow)"}}),
            "tag label filter",
        ),
    ] {
        let fixture = Fixture::new(history("LR"), config, None);
        assert_unsupported(&fixture, reason);
    }
    for text in [
        " leading",
        "trailing ",
        "two  spaces",
        "two\twords",
        "two\nwords",
        "#32;leading",
    ] {
        let mut model = history("TB");
        model.commits[0].tags.push(text.into());
        assert_unsupported(
            &Fixture::new(model, json!({}), None),
            "whitespace normalization",
        );
    }
}

fn assert_unsupported(fixture: &Fixture, expected: &str) {
    let error = fixture
        .project(&meter(), |_| -> Result<()> {
            panic!("inadmissible scene visited")
        })
        .unwrap_err();
    assert!(
        matches!(error, Error::UnsupportedSvgOutputProfile { profile: SvgOutputProfile::NativeCompact, reason } if reason.contains(expected)),
        "{error:?}"
    );
}

#[test]
fn exact_emit_budget_and_cancellation_are_checked_before_scene_publication() {
    let fixture = Fixture::new(
        history("BT"),
        json!({"gitGraph": {"parallelCommits": true}}),
        None,
    );
    let work = meter();
    fixture.project(&work, |_| Ok(())).unwrap();
    let used = work.used();
    let policy = |maximum| {
        RenderResourcePolicy::interactive()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, maximum)
            .unwrap()
    };
    let exact = OperationWorkMeter::new(policy(used));
    fixture.project(&exact, |_| Ok(())).unwrap();
    let under = OperationWorkMeter::new(policy(used - 1));
    assert!(
        matches!(fixture.project(&under, |_| -> Result<()> { panic!("over-budget scene visited") }), Err(Error::ResourceLimitExceeded(error)) if error.limit == ResourceLimitId::MaxLayoutWorkUnits.as_str() && error.max == used - 1)
    );

    for checkpoints in [0, 45] {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(checkpoints);
        let work =
            OperationWorkMeter::new_with_control(RenderResourcePolicy::interactive(), control);
        assert!(
            matches!(fixture.project(&work, |_| -> Result<()> { panic!("cancelled scene visited") }), Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
        );
        assert_eq!(work.used() > 0, checkpoints > 0);
    }
}
