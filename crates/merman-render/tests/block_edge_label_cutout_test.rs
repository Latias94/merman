#![cfg(all(feature = "diagram-block", feature = "layout-shoal"))]

use base64::Engine as _;
use kurbo::{Affine, BezPath, Line, ParamCurve, PathEl, PathSeg, Point, Rect, Shape, Vec2};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::LayoutPoint;
use merman_render::resources::RenderResourcePolicy;
use merman_render::svg::SvgRenderOptions;
use merman_render::theme::{Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{Appearance, BuiltinPreset, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::{Value, json};

const BLOCK: &str = r#"block
  columns 4
  A space:2 B
  C space:2 D
  A -- "sync" <--> B
  C --> D
"#;

#[cfg(feature = "rough-svg")]
#[test]
fn t05_painted_reciprocal_shafts_and_classic_captions_stay_clear() {
    let source = concat!(
        "---\nconfig: {layout: shoal, look: handDrawn}\n---\n",
        "block-beta\ncolumns 3\n",
        "A[\"Gateway\"] B[\"Router\"] C[\"Store\"]\n",
        "D[\"Worker 1\"] E[\"Worker 2\"] F[\"Audit\"]\n",
        "A -- \"route\" --> C\nA -- \"fanout\" --> F\nC -- \"retry\" --> A\n",
        "D -- \"sync\" --> F\nB -- \"check\" --> E\n",
    );
    for preset in [
        None,
        Some((BuiltinPreset::Studio, Appearance::Light)),
        Some((BuiltinPreset::Tokyo, Appearance::Dark)),
    ] {
        let theme = preset.map(|(preset, appearance)| {
            NativeTheme::new(
                ThemeCompiler::new()
                    .compile_preset(preset, Some(appearance))
                    .unwrap(),
            )
        });
        let svg = render_source(source, theme, Color::TRANSPARENT);
        let document = Document::parse(&svg).unwrap();
        let [outbound, inbound] = ["-A-C", "-C-A"].map(|id| edge(&document, id));
        let [out_lines, in_lines] = [outbound, inbound].map(|shaft| {
            assert!(shaft.attribute("data-merman-centerline").is_some());
            let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
            let mut lines = Vec::new();
            let mut previous = Point::ORIGIN;
            kurbo::flatten(path, 0.05, |element| match element {
                PathEl::MoveTo(point) => previous = point,
                PathEl::LineTo(point) => {
                    lines.push(Line::new(previous, point));
                    previous = point;
                }
                _ => unreachable!(),
            });
            lines
        });
        assert!(
            out_lines.iter().all(|&line| {
                in_lines.iter().all(|&other| {
                    PathSeg::Line(line).intersect_line(other).iter().all(|hit| {
                        !(1e-6..1.0 - 1e-6).contains(&hit.segment_t)
                            || !(1e-6..1.0 - 1e-6).contains(&hit.line_t)
                    })
                })
            }),
            "{preset:?}: the painted sibling edges cross"
        );
        if preset.is_none() {
            let shafts = ["-A-C", "-A-F", "-C-A", "-D-F", "-B-E"].map(|id| edge(&document, id));
            for (owner, caption) in shafts.iter().enumerate() {
                let rect = caption_bounds(*caption, true).inflate(-1.0, -1.0);
                for (other, shaft) in shafts.iter().enumerate().filter(|(slot, _)| *slot != owner) {
                    let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
                    assert!(
                        !path.segments().any(|segment| {
                            rect.contains(segment.start())
                                || rect.path_segments(0.0).any(|side| {
                                    !segment
                                        .intersect_line(Line::new(side.start(), side.end()))
                                        .is_empty()
                                })
                        }),
                        "caption {owner} {rect:?} sits on foreign shaft {other} {} in Classic handDrawn",
                        shaft.attribute("d").unwrap(),
                    );
                }
            }
        }
    }
}

fn render(body: &str, config: Value, mode: Option<&str>, canvas: Color) -> String {
    let source = format!("---\nconfig: {config}\n---\n{body}");
    let theme = mode.map(|mode| {
        let document = json!({
            "schema_version": 2,
            "extends": "paper",
            "form": { "edge_label_bg": mode },
        });
        NativeTheme::new(
            ThemeCompiler::new()
                .compile_json(document.to_string().as_bytes(), None)
                .unwrap(),
        )
    });
    render_source(&source, theme, canvas)
}

fn render_source(source: &str, theme: Option<NativeTheme>, canvas: Color) -> String {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let environment = RenderEnvironment::deterministic()
        .with_resource_policy(RenderResourcePolicy::constrained());
    let session = if let Some(theme) = theme {
        environment.begin_session_with_native_theme(theme)
    } else {
        environment.begin_session()
    }
    .unwrap()
    .with_canvas_background(canvas);
    family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap()
    .render_svg(&SvgRenderOptions::default(), &Default::default())
    .unwrap()
    .svg()
    .to_owned()
}

fn edge<'a, 'input>(document: &'a Document<'input>, suffix: &str) -> Node<'a, 'input> {
    document
        .descendants()
        .find(|node| {
            node.attribute("data-edge") == Some("true")
                && node
                    .attribute("data-id")
                    .is_some_and(|id| id.ends_with(suffix))
        })
        .expect("Block edge")
}

fn definition<'a, 'input>(node: Node<'a, 'input>, attribute: &str) -> Node<'a, 'input> {
    let id = node
        .attribute(attribute)
        .unwrap_or_else(|| panic!("missing {attribute} on {:?}", node.attribute("id")))
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    let mut matches = node
        .document()
        .descendants()
        .filter(|candidate| candidate.attribute("id") == Some(id));
    let definition = matches.next().expect("referenced definition");
    assert!(matches.next().is_none(), "duplicate definition {id}");
    definition
}

fn translation(node: Node<'_, '_>) -> Vec2 {
    let (x, y) = node
        .attribute("transform")
        .unwrap()
        .strip_prefix("translate(")
        .unwrap()
        .strip_suffix(')')
        .unwrap()
        .split_once(',')
        .unwrap();
    Vec2::new(x.trim().parse().unwrap(), y.trim().parse().unwrap())
}

fn caption_node<'a, 'input>(shaft: Node<'a, 'input>) -> Node<'a, 'input> {
    shaft
        .document()
        .descendants()
        .find(|node| {
            node.attribute("class") == Some("label")
                && node.attribute("data-id") == shaft.attribute("data-id")
        })
        .expect("label for this shaft")
}

fn caption_bounds(shaft: Node<'_, '_>, html: bool) -> Rect {
    let label = caption_node(shaft);
    let origin = Point::ORIGIN + translation(label.parent_element().unwrap()) + translation(label);
    let box_node = label.first_element_child().unwrap();
    assert!(box_node.has_tag_name(if html { "foreignObject" } else { "rect" }));
    rect_in_frame(box_node, origin)
}

fn rect_in_frame(box_node: Node<'_, '_>, origin: Point) -> Rect {
    let number = |attr| box_node.attribute(attr).unwrap_or("0").parse().unwrap();
    Rect::from_origin_size(
        origin + Vec2::new(number("x"), number("y")),
        (number("width"), number("height")),
    )
}

fn block_node<'a, 'input>(document: &'a Document<'input>, id: &str) -> Node<'a, 'input> {
    document
        .descendants()
        .find(|node| {
            node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
        })
        .expect("Block node")
}

#[cfg(feature = "rough-svg")]
#[test]
fn shoal_block_nested_edge_escapes_past_the_diamond_and_foreign_caption() {
    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S91_block_composite_nested_3deep_labeled.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let svg = render_source(source, Some(NativeTheme::new(studio)), Color::TRANSPARENT);
    let document = Document::parse(&svg).unwrap();
    let shaft = edge(&document, "-A-E");
    let encoded = shaft.attribute("data-points").unwrap();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let points: Vec<LayoutPoint> = serde_json::from_slice(&decoded).unwrap();
    assert!(
        points
            .windows(2)
            .all(|pair| { pair[0].x == pair[1].x || pair[0].y == pair[1].y }),
        "the nested edge has a diagonal fallback: {points:?}"
    );

    let gate = block_node(&document, "B");
    let outline =
        BezPath::from_svg(gate.first_element_child().unwrap().attribute("d").unwrap()).unwrap();
    let start = caption_node(edge(&document, "-A-B"))
        .parent_element()
        .unwrap();
    let plate = start.first_element_child().unwrap();
    assert_eq!(
        plate.attribute("class"),
        Some("merman-edge-label-background")
    );
    let start = rect_in_frame(plate, Point::ORIGIN + translation(start));
    let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
    for segment in path.segments() {
        for sample in 0..=64 {
            let point = segment.eval(f64::from(sample) / 64.0);
            assert_eq!(
                outline.winding(point - translation(gate)),
                0,
                "shaft enters Gate at {point:?}"
            );
            assert!(
                !start.contains(point),
                "shaft enters the start caption at {point:?}"
            );
        }
    }
    assert!(
        shaft.attribute("marker-end").is_some()
            || shaft.next_sibling_element().is_some_and(|node| {
                node.attribute("d") == shaft.attribute("d")
                    && node.attribute("marker-end").is_some()
            })
    );
}

#[test]
fn shoal_block_bypass_keeps_visible_space_around_the_queue() {
    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S90_block_facing_all_shapes_tight.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let svg = render_source(
        source,
        Some(NativeTheme::new(studio)),
        Color::rgb(245, 247, 250),
    );
    let document = Document::parse(&svg).unwrap();
    let queue = block_node(&document, "K");
    let outline = queue.first_element_child().unwrap();
    let clearance = 6.0;
    let radius: f64 = outline.attribute("rx").unwrap().parse().unwrap();
    let halo = rect_in_frame(outline, Point::ORIGIN + translation(queue))
        .inflate(clearance, clearance)
        .to_rounded_rect(radius + clearance);
    let path = BezPath::from_svg(edge(&document, "-J-L").attribute("d").unwrap()).unwrap();
    for segment in path.segments() {
        for sample in 0..=64 {
            let point = segment.eval(f64::from(sample) / 64.0);
            assert!(
                !halo.contains(point),
                "skip approaches Queue within {clearance}px at {point:?}"
            );
        }
    }
}

#[test]
fn shoal_block_auto_caption_samples_the_composite_within_the_reserved_footprint() {
    let source = "---\nconfig: {layout: shoal, block: {padding: 0}}\n---\n\
                  block\ncolumns 5\nblock:Group:4\ncolumns 4\nA space:2 B\nend\nC\nspace:5\nD space:2 E F\n\
                  A -- \"inside\" --> B\nD -- \"outside\" --> E\n";
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let roles = &studio.family("block").roles;
    let [container, canvas] = [roles.surface_container, roles.canvas.first_color()];
    assert_ne!(container, canvas);
    let svg = render_source(source, Some(NativeTheme::new(studio)), Color::TRANSPARENT);
    let document = Document::parse(&svg).unwrap();
    for (id, expected) in [("-A-B", container), ("-D-E", canvas)] {
        let shaft = edge(&document, id);
        let label = caption_bounds(shaft, true);
        let group = caption_node(shaft).parent_element().unwrap();
        let plate = group.first_element_child().unwrap();
        assert_eq!(
            plate.attribute("class"),
            Some("merman-edge-label-background")
        );
        assert_eq!(plate.attribute("fill"), Some(expected.to_string().as_str()));
        let bounds = rect_in_frame(plate, Point::ORIGIN + translation(group));
        for (actual, expected) in [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
            .into_iter()
            .zip([
                label.x0 - 2.0,
                label.y0 - 2.0,
                label.x1 + 2.0,
                label.y1 + 2.0,
            ])
        {
            assert!(
                (actual - expected).abs() < 1e-8,
                "{bounds:?} around {label:?}"
            );
        }
        let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
        assert_cutout(shaft, &path, label);
    }
}

fn assert_cutout(shaft: Node<'_, '_>, path: &BezPath, label: Rect) -> BezPath {
    assert!(
        path.segments().any(|segment| (0..=16)
            .any(|sample| { label.contains(segment.eval(f64::from(sample) / 16.0)) })),
        "the fixture must have a shaft that crosses its caption. {} {path:?} vs {label:?}",
        shaft.attribute("data-id").unwrap_or_default()
    );
    let clip = definition(shaft, "clip-path");
    assert!(clip.has_tag_name("clipPath"));
    let contour = clip.first_element_child().unwrap();
    assert_eq!(contour.attribute("clip-rule"), Some("evenodd"));
    let contour = BezPath::from_svg(contour.attribute("d").unwrap()).unwrap();
    let group = caption_node(shaft).parent_element().unwrap();
    let label = group
        .children()
        .find(|node| node.attribute("class") == Some("merman-edge-label-background"))
        .map_or(label, |plate| {
            assert_eq!(plate.attribute("fill-opacity"), Some("0.88"));
            rect_in_frame(plate, Point::ORIGIN + translation(group))
        });
    let inside = label.inflate(-0.1, -0.1);
    for point in [
        inside.center(),
        Point::new(inside.x0, inside.y0),
        Point::new(inside.x1, inside.y0),
        Point::new(inside.x0, inside.y1),
        Point::new(inside.x1, inside.y1),
    ] {
        assert_eq!(contour.winding(point) % 2, 0, "visible ink at {point:?}");
    }
    for x in [label.x0 - 0.5, label.x1 + 0.5] {
        assert_ne!(contour.winding(Point::new(x, label.center().y)) % 2, 0);
    }
    contour
}

#[cfg(feature = "rough-svg")]
#[test]
fn shoal_block_cuts_transparent_captions_on_the_owning_shaft() {
    let opaque = Color::rgb(250, 249, 248);
    for html in [false, true] {
        for (mode, canvas, paint) in [
            (Some("auto"), Color::TRANSPARENT, None),
            (Some("canvas"), Color::TRANSPARENT, None),
            (Some("transparent"), opaque, None),
            (None, opaque, Some("rgba(12, 23, 34, 0)")),
            (None, Color::TRANSPARENT, None),
        ] {
            let mut config = json!({
                "layout": "shoal",
                "look": if html { "handDrawn" } else { "classic" },
                "htmlLabels": html,
            });
            if let Some(paint) = paint {
                config["themeVariables"] = json!({ "edgeLabelBackground": paint });
            }
            let svg = render(BLOCK, config, mode, canvas);
            let document = Document::parse(&svg).unwrap();
            let shaft = edge(&document, "-A-B");
            let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
            let contour = assert_cutout(shaft, &path, caption_bounds(shaft, html));
            assert_eq!(edge(&document, "-C-D").attribute("clip-path"), None);
            let start = path.segments().next().unwrap();
            let end = path.segments().last().unwrap();
            for (attribute, contact, shoulder) in [
                ("marker-start", start.start(), start.end()),
                ("marker-end", end.end(), end.start()),
            ] {
                let ink = point_marker_bounds(
                    definition(shaft, attribute),
                    contact,
                    shoulder,
                    attribute == "marker-start",
                );
                for corner in [ink.origin(), Point::new(ink.x1, ink.y1)] {
                    assert_ne!(contour.winding(corner) % 2, 0);
                }
            }
            let css = document
                .descendants()
                .find(|node| node.has_tag_name("style"))
                .and_then(|node| node.text())
                .unwrap();
            assert!(css.contains(".edgeLabel{background-color:transparent;"));
            assert!(css.contains(".labelBkg{background-color:transparent}"));
            assert!(css.contains("background-color:transparent;fill:transparent;"));
        }
    }
}

#[cfg(feature = "rough-svg")]
#[test]
fn shoal_block_s61_separates_shapes_routes_and_transparent_captions() {
    use merman_layout_shoal::Side;
    use merman_render::model::{BlockDiagramLayout, LayoutPoint};
    use merman_render::theme::Appearance;
    use merman_theme_contract::v2::BuiltinPreset;

    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S61_block_bidir_parallel_shapes_trans_handdrawn.mmd"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap()
        .with_canvas_background(Color::TRANSPARENT);
    let artifact = family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap();
    let layout: BlockDiagramLayout = serde_json::from_value(
        artifact.layout_geometry_json().unwrap()["layout"]["BlockDiagram"].clone(),
    )
    .unwrap();
    let svg = artifact
        .render_svg(&SvgRenderOptions::default(), &Default::default())
        .unwrap();
    let document = Document::parse(svg.svg()).unwrap();
    let mut stadiums = document
        .descendants()
        .filter(|node| node.attribute("data-merman-shape") == Some("stadium"));
    assert_eq!(stadiums.next().unwrap().attribute("data-id"), Some("C"));
    assert!(stadiums.next().is_none());
    let view_box: Vec<f64> = document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|number| number.parse().unwrap())
        .collect();
    let viewport = Rect::from_origin_size((view_box[0], view_box[1]), (view_box[2], view_box[3]));
    let [a, b, c, d, e, f, g] = layout.nodes.as_slice() else {
        panic!("expected the seven S61 blocks");
    };
    assert_eq!([a.x, b.x, c.x], [d.x, f.x, g.x]);
    assert_eq!([a.y, b.y, c.y], [a.y; 3]);
    assert_eq!([d.y, e.y, f.y, g.y], [d.y; 4]);
    let outlines: Vec<_> = layout
        .shape_geometries
        .iter()
        .map(|shape| {
            let (x0, y0, x1, y1) = shape.rendered_extents();
            let outline = Rect::new(x0, y0, x1, y1);
            let slot = shape.allocated;
            let slot = Rect::from_center_size((slot.x, slot.y), (slot.width, slot.height));
            assert!(
                slot.inflate(0.01, 0.01).contains_rect(outline),
                "{} exceeds its slot",
                shape.id
            );
            assert!(viewport.contains_rect(outline));
            (shape.id.as_str(), outline)
        })
        .collect();
    for (i, (id, outline)) in outlines.iter().enumerate() {
        for (other, bounds) in &outlines[..i] {
            assert_eq!(
                outline.intersect(*bounds).area(),
                0.0,
                "{id} overlaps {other}"
            );
        }
    }

    assert_eq!(layout.edges.len(), 9);
    let captions: Vec<_> = layout
        .edges
        .iter()
        .map(|link| caption_bounds(edge(&document, &link.id), false))
        .collect();
    let point = |p: &LayoutPoint| Point::new(p.x, p.y);
    let [fan1, fan2] =
        ["1-A-F", "1-D-F"].map(|id| layout.edges.iter().position(|link| link.id == id).unwrap());
    let [first, second] = [fan1, fan2].map(|i| {
        layout.edges[i]
            .points
            .windows(2)
            .map(|pair| Line::new(point(&pair[0]), point(&pair[1])))
            .collect::<Vec<_>>()
    });
    for line in first {
        for &peer in &second {
            let a = line.bounding_box();
            let b = peer.bounding_box();
            let shared = (a.width() == 0.0
                && b.width() == 0.0
                && a.x0 == b.x0
                && a.y0.max(b.y0) < a.y1.min(b.y1))
                || (a.height() == 0.0
                    && b.height() == 0.0
                    && a.y0 == b.y0
                    && a.x0.max(b.x0) < a.x1.min(b.x1));
            assert!(!shared, "fan1 and fan2 share a run: {line:?}, {peer:?}");
            assert!(
                PathSeg::Line(line).intersect_line(peer).is_empty(),
                "fan1 and fan2 cross: {line:?}, {peer:?}"
            );
        }
    }
    for (i, (link, &caption)) in layout.edges.iter().zip(&captions).enumerate() {
        let shaft = edge(&document, &link.id);
        let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
        let enters = |rect: Rect| {
            let interior = rect.inflate(-0.01, -0.01);
            path.segments().any(|seg| {
                interior.contains(seg.start())
                    || interior.path_segments(0.0).any(|edge| {
                        let border = Line::new(edge.start(), edge.end());
                        !seg.intersect_line(border).is_empty()
                    })
            })
        };
        assert!(viewport.contains_rect(path.bounding_box()));
        assert!(viewport.contains_rect(caption));
        assert!(enters(caption), "{} shaft misses its caption", link.id);
        assert!(definition(shaft, "clip-path").has_tag_name("clipPath"));
        assert!(definition(shaft, "marker-end").has_tag_name("marker"));
        for (id, outline) in &outlines {
            assert_eq!(
                caption.intersect(*outline).area(),
                0.0,
                "{} caption overlaps {id}",
                link.id
            );
            if *id != link.from && *id != link.to {
                assert!(!enters(*outline), "{} crosses {id}", link.id);
            }
        }
        for (j, &peer) in captions.iter().enumerate().filter(|(j, _)| *j != i) {
            assert_eq!(
                caption.intersect(peer).area(),
                0.0,
                "{} caption overlaps its peer",
                link.id
            );
            assert!(
                !enters(peer),
                "{} crosses caption {}",
                link.id,
                layout.edges[j].id
            );
        }
        if i == fan1 || i == fan2 {
            let peer = if i == fan1 { fan2 } else { fan1 };
            let group = caption_node(edge(&document, &layout.edges[peer].id))
                .parent_element()
                .unwrap();
            let backplate = group
                .children()
                .find(|node| node.attribute("class") == Some("merman-edge-label-background"))
                .expect("painted caption backplate");
            let ink_clearance = rect_in_frame(backplate, Point::ORIGIN + translation(group));
            assert!(
                !enters(ink_clearance.inflate(1.0, 1.0)),
                "{} rough stroke grazes the caption of {}",
                link.id,
                layout.edges[peer].id
            );
        }
        let points = &link.points;
        let last = points.len() - 1;
        for (id, contact, next) in [(&link.from, 0, 1), (&link.to, last, last - 1)] {
            let at = point(&points[contact]);
            let offset = point(&points[next]) - at;
            let (side, across) = match (offset.x, offset.y) {
                (0.0, y) if y < 0.0 => (Side::Top, at.x),
                (0.0, y) if y > 0.0 => (Side::Bottom, at.x),
                (x, 0.0) if x < 0.0 => (Side::Left, at.y),
                (x, 0.0) if x > 0.0 => (Side::Right, at.y),
                _ => panic!("{} has no straight terminal lead at {id}", link.id),
            };
            let shape = layout
                .shape_geometries
                .iter()
                .find(|shape| &shape.id == id)
                .unwrap();
            let expected = shape.face_contact(side, across).unwrap();
            assert!(
                (point(&expected) - at).hypot() < 1e-6,
                "{} misses the contour of {id}",
                link.id
            );
        }
    }
    for (left, right, reverse) in [(0, 1, true), (2, 3, false)] {
        let ends = |i: usize| {
            let points = &layout.edges[i].points;
            [point(&points[0]), point(points.last().unwrap())]
        };
        let mut peer = ends(right);
        if reverse {
            peer.reverse();
        }
        for (a, b) in ends(left).into_iter().zip(peer) {
            assert!(
                (a - b).hypot() >= 8.0,
                "coincident contacts at {a:?} and {b:?}"
            );
        }
    }
}

#[test]
fn shoal_block_routes_both_markers_clear_of_an_opaque_caption() {
    let svg = render(
        "block\n  A B\n  A -- \"sync\" <--> B\n",
        json!({ "layout": "shoal", "htmlLabels": false, "block": { "padding": 12 } }),
        Some("auto"),
        Color::rgb(255, 255, 255),
    );
    let document = Document::parse(&svg).unwrap();
    let shaft = edge(&document, "-A-B");
    assert!(shaft.attribute("clip-path").is_none());
    let label = caption_bounds(shaft, false);
    let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
    assert_markers_clear_of_caption(shaft, &path, label);
}

fn assert_markers_clear_of_caption(shaft: Node<'_, '_>, path: &BezPath, label: Rect) {
    let start = path.segments().next().unwrap();
    let end = path.segments().last().unwrap();
    for (attribute, contact, toward_edge) in [
        ("marker-start", start.start(), start.end()),
        ("marker-end", end.end(), end.start()),
    ] {
        let ink = point_marker_bounds(
            definition(shaft, attribute),
            contact,
            toward_edge,
            attribute == "marker-start",
        );
        assert_eq!(
            label.intersect(ink).area(),
            0.0,
            "{attribute}: {ink:?} overlaps {label:?}"
        );
    }
}

fn point_marker_bounds(
    marker: Node<'_, '_>,
    reference: Point,
    shoulder: Point,
    start: bool,
) -> Rect {
    assert!(marker.has_tag_name("marker"));
    let number = |key| marker.attribute(key).unwrap().parse::<f64>().unwrap();
    let glyph = marker.first_element_child().unwrap();
    let path = BezPath::from_svg(glyph.attribute("d").unwrap()).unwrap();
    let scale = number("markerWidth") / 10.0;
    let reverse = start && marker.attribute("orient") == Some("auto");
    let direction = if reverse {
        shoulder - reference
    } else {
        reference - shoulder
    };
    let stroke: f64 = glyph
        .attribute("stroke-width")
        .map_or(1.0, |width| width.parse().unwrap());
    let world = Affine::translate(reference.to_vec2())
        * Affine::rotate(direction.y.atan2(direction.x))
        * Affine::scale(scale)
        * Affine::translate((-number("refX"), -number("refY")));
    (world * path)
        .bounding_box()
        .inflate(stroke * scale / 2.0, stroke * scale / 2.0)
}

#[test]
fn shoal_block_reserves_marker_room_for_a_caption_wider_than_the_grid_gap() {
    let svg = render(
        "block\n  A B\n  A -- \"a caption wider than the gap\" <--> B\n",
        json!({ "layout": "shoal", "htmlLabels": false, "block": { "padding": 0 } }),
        Some("transparent"),
        Color::TRANSPARENT,
    );
    let document = Document::parse(&svg).unwrap();
    let shaft = edge(&document, "-A-B");
    let label = caption_bounds(shaft, false);
    let path = BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
    let contour = assert_cutout(shaft, &path, label);
    assert_markers_clear_of_caption(shaft, &path, label);
    for contact in [
        path.segments().next().unwrap().start(),
        path.segments().last().unwrap().end(),
    ] {
        assert_ne!(
            contour.winding(contact) % 2,
            0,
            "marker at {contact:?} is clipped"
        );
    }
}

#[test]
fn block_painted_captions_and_legacy_routes_keep_their_shafts() {
    let opaque = Color::rgb(250, 249, 248);
    for (layout, mode, canvas, paint) in [
        (Some("shoal"), Some("auto"), opaque, None),
        (Some("shoal"), Some("pill"), Color::TRANSPARENT, None),
        (Some("shoal"), None, Color::TRANSPARENT, Some("#123456")),
        #[cfg(feature = "layout-dagre")]
        (None, Some("transparent"), Color::TRANSPARENT, None),
    ] {
        let mut config = match layout {
            Some(layout) => json!({ "layout": layout }),
            None => json!({}),
        };
        if let Some(paint) = paint {
            config["themeVariables"] = json!({ "edgeLabelBackground": paint });
        }
        let svg = render(BLOCK, config, mode, canvas);
        let document = Document::parse(&svg).unwrap();
        let shaft = edge(&document, "-A-B");
        assert_eq!(shaft.attribute("clip-path"), None);
        assert!(definition(shaft, "marker-start").has_tag_name("marker"));
        assert!(definition(shaft, "marker-end").has_tag_name("marker"));
    }
}
