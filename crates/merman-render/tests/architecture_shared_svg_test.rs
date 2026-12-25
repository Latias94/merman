#![cfg(all(feature = "diagram-architecture", feature = "layout-shoal"))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::theme::{Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

#[test]
fn shoal_architecture_explicit_transparent_canvas_omits_cyberpunk_textures() {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig:\n  layout: shoal\n---\narchitecture-beta\nservice app(server)[API]\n",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Cyberpunk, None)
        .unwrap();
    for transparent in [false, true] {
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            .unwrap();
        let session = if transparent {
            session.with_canvas_background(Color::TRANSPARENT)
        } else {
            session
        };
        let rendered = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
            .unwrap()
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        for texture in ["pattern", "radialGradient"] {
            assert_eq!(
                document.descendants().any(|node| {
                    node.has_tag_name(texture)
                        && node.ancestors().any(|ancestor| {
                            ancestor.attribute("class") == Some("merman-theme-canvas")
                        })
                }),
                !transparent,
                "transparent={transparent}, texture={texture}"
            );
        }
        assert!(
            document
                .descendants()
                .any(|node| node.attribute("data-id") == Some("app"))
        );
    }
}

#[test]
fn shoal_architecture_routes_around_an_occluded_group_entry() {
    use kurbo::Rect;
    use merman_render::model::ArchitectureDiagramLayout;

    let source = r#"---
config:
  layout: shoal
  htmlLabels: false
  architecture: { htmlLabels: false }
---
architecture-beta
  group org(cloud)[Enterprise Platform]
    group edge(server)[DMZ Edge] in org
      service cdn(internet)[Edge CDN] in edge
      service gw(server)[API Gateway] in edge
    group mesh(server)[Service Mesh] in org
      service auth(server)[AuthN] in mesh
      service pay(server)[Payments] in mesh
      junction j1 in mesh
      junction j2 in mesh
    group data(database)[Storage Tier] in org
      service pg(database)[Ledger DB] in data
      service redis(disk)[Cache] in data
  cdn:R -[HTTPS/3]-> L:gw
  gw:R -[mTLS]-> L:j1
  j1:T -[JWT]-> B:auth
  j1:R -[gRPC]-> L:pay
  j1:B -[sync]-> T:j2
  pay:B -[SQL]-> T:pg
  j2:R -[WAL]-> L:pg
  auth:R -[RESP3]-> L:redis
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Blueprint, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let prepared = family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap();
    let projection = prepared.layout_json().unwrap();
    let layout: ArchitectureDiagramLayout =
        serde_json::from_value(projection["layout"]["ArchitectureDiagram"].clone()).unwrap();
    let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
    let edge = |from, to| {
        layout
            .edges
            .iter()
            .find(|edge| edge.from == from && edge.to == to)
            .unwrap()
    };
    let data = node("data");
    let resp = edge("auth", "redis");
    let wal = edge("j2", "pg");
    let sql = edge("pay", "pg");
    let eps = 1e-7;
    let resp_entry = resp
        .points
        .iter()
        .position(|p| {
            (p.y - (data.y + data.height)).abs() < eps && data.x < p.x && p.x < data.x + data.width
        })
        .unwrap_or_else(|| panic!("the occluded connection enters Storage Tier from its open bottom face: {data:?} {:?}", resp.points));
    let wal_entry = wal
        .points
        .iter()
        .position(|p| (p.x - data.x).abs() < eps && data.y < p.y && p.y < data.y + data.height)
        .expect("the direct WAL connection keeps its left-side entry");
    let segments = |points: &[merman_render::model::LayoutPoint]| {
        points
            .windows(2)
            .map(|p| Rect::from_points((p[0].x, p[0].y), (p[1].x, p[1].y)))
            .collect::<Vec<_>>()
    };
    let wal_legs = segments(&wal.points[wal_entry..]);
    for resp_leg in segments(&resp.points[resp_entry..]) {
        for &wal_leg in &wal_legs {
            assert!(
                !resp_leg.inflate(eps, eps).overlaps(wal_leg),
                "terminal paths touch in Storage Tier: {resp_leg:?} and {wal_leg:?}"
            );
        }
    }
    assert!((resp.points.last().unwrap().x - node("redis").x).abs() < eps);
    assert!(
        sql.points
            .iter()
            .all(|p| (p.x - sql.points[0].x).abs() < eps)
    );

    let svg = prepared
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    for id in ["auth", "pay", "redis"] {
        let service = document
            .descendants()
            .find(|element| {
                element.attribute("data-et") == Some("node")
                    && element.attribute("data-id") == Some(id)
            })
            .unwrap();
        let title = service
            .children()
            .find(|element| element.attribute("text-anchor") == Some("middle"))
            .unwrap();
        let transform: svgtypes::Transform = title.attribute("transform").unwrap().parse().unwrap();
        assert!(
            (transform.e - node(id).width / 2.0).abs() < eps,
            "{id} title is off center"
        );
        if id == "redis" {
            assert!((transform.f - node(id).height).abs() < eps);
        } else {
            assert!(
                transform.f < 0.0,
                "{id} title must leave its bottom stem clear"
            );
        }
    }
}

#[test]
fn shoal_architecture_joins_group_ports_to_their_junctions_without_moving_arrows() {
    use kurbo::{BezPath, ParamCurve, Point, Rect, Shape, Vec2};
    use merman_render::model::ArchitectureDiagramLayout;

    let eps = 1e-7;
    for (source_side, target_side, alignment, members, normal) in [
        ('R', 'L', "row", "bus blocker", Vec2::new(1.0, 0.0)),
        ('L', 'R', "row", "blocker bus", Vec2::new(-1.0, 0.0)),
        ('B', 'T', "column", "bus blocker", Vec2::new(0.0, 1.0)),
        ('T', 'B', "column", "blocker bus", Vec2::new(0.0, -1.0)),
    ] {
        let source = format!(
            "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\narchitecture-beta\n\
             group outer\ngroup left_group in outer\ngroup right_group\n\
             junction bus in left_group\nservice blocker(server)[Blocker] in left_group\n\
             junction target in right_group\nalign {alignment} {members}\n\
             bus{{group}}:{source_side} <--> {target_side}:target{{group}}\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let prepared = family::prepare(
            parsed.presentation(),
            &LayoutOptions::headless_svg_defaults(),
            session,
        )
        .unwrap();
        let projection = prepared.layout_json().unwrap();
        let layout: ArchitectureDiagramLayout =
            serde_json::from_value(projection["layout"]["ArchitectureDiagram"].clone()).unwrap();
        let node_rect = |id| {
            let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
            Rect::new(node.x, node.y, node.x + node.width, node.y + node.height)
        };
        let edge = &layout.edges[0];
        assert_eq!(edge.from_cluster.as_deref(), Some("left_group"));
        assert_eq!(edge.to_cluster.as_deref(), Some("right_group"));
        let tip = |p: &merman_render::model::LayoutPoint| Point::new(p.x, p.y);
        let start_port = tip(edge.points.first().unwrap());
        let end_port = tip(edge.points.last().unwrap());
        let center = node_rect("bus").center();
        let target = node_rect("target").center();
        let close = |a: Point, b: Point| (a - b).hypot() < eps;

        let rendered = prepared
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let path = document
            .descendants()
            .find(|node| node.attribute("data-et") == Some("edge"))
            .unwrap();
        assert_eq!(path.attribute("data-source"), Some("bus"));
        assert_eq!(path.attribute("data-target"), Some("target"));
        let shaft = BezPath::from_svg(path.attribute("d").unwrap()).unwrap();
        let segments = shaft.segments().collect::<Vec<_>>();
        let start = segments
            .iter()
            .position(|segment| close(segment.start(), center))
            .unwrap_or_else(|| {
                panic!("{source_side}: missing junction start {center:?}: {shaft:?}")
            });
        let end = segments[start..]
            .iter()
            .position(|segment| close(segment.end(), start_port))
            .map(|end| start + end)
            .expect("source continuation reaches the marker's group port");
        let blocker = node_rect("blocker").inflate(1.0, 1.0);
        for segment in &segments[start..=end] {
            assert!(
                (0..=8).all(|step| !blocker.contains(segment.eval(f64::from(step) / 8.0))),
                "{source_side}: continuation crosses the blocker: {segment:?}"
            );
        }
        let end_wire = segments
            .iter()
            .skip_while(|segment| !close(segment.start(), end_port));
        let target_group = node_rect("right_group").inflate(eps, eps);
        assert!(
            end_wire
                .take_while(|segment| target_group.contains(segment.end()))
                .any(|segment| close(segment.end(), target)),
            "{source_side}: target continuation misses its junction"
        );

        let viewport: Vec<f64> = document
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .split_whitespace()
            .map(|value| value.parse().unwrap())
            .collect();
        let viewport = Rect::new(
            viewport[0],
            viewport[1],
            viewport[0] + viewport[2],
            viewport[1] + viewport[3],
        );
        let shaft_bounds = shaft.bounding_box().inflate(1.0, 1.0);
        assert!(viewport.contains(Point::new(shaft_bounds.x0, shaft_bounds.y0)));
        assert!(viewport.contains(Point::new(shaft_bounds.x1, shaft_bounds.y1)));

        let arrows: Vec<_> = path
            .parent_element()
            .unwrap()
            .children()
            .filter(|node| node.attribute("class") == Some("arrow"))
            .collect();
        assert_eq!(arrows.len(), 2);
        for (arrow, (port, normal)) in arrows
            .into_iter()
            .zip([(start_port, normal), (end_port, -normal)])
        {
            let transform: svgtypes::Transform =
                arrow.attribute("transform").unwrap().parse().unwrap();
            let vertices: Vec<_> = svgtypes::PointsParser::from(arrow.attribute("points").unwrap())
                .map(|(x, y)| Point::new(x + transform.e, y + transform.f))
                .collect();
            assert!(vertices.iter().any(|&vertex| close(vertex, port)));
            assert!(vertices.iter().all(|&vertex| viewport.contains(vertex) && (vertex - port).dot(normal) >= -eps));
            assert!(
                vertices
                    .iter()
                    .any(|&vertex| (vertex - port).dot(normal) > 8.0)
            );
        }
    }
}

#[cfg(feature = "rough-svg")]
#[test]
fn shoal_architecture_sketch_keeps_the_outer_marker_runway_with_a_junction_wire() {
    use base64::Engine as _;
    use kurbo::{BezPath, ParamCurve, Point, Rect};
    use merman_render::model::LayoutPoint;

    let source = "---\nconfig: {layout: shoal, htmlLabels: false, handDrawnSeed: 17}\n---\n\
        architecture-beta\n  group g(cloud)[Group]\n  junction bus in g\n\
        service local(server)[Local] in g\n  service ext(server)[External]\n\
        local:R -- L:bus\n  bus{group}:R <--> R:ext\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"studio","form":{"edge_style":"sketch","marker_style":"classic"}}"#,
            None,
        )
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let rendered = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    let edge = document
        .descendants()
        .find(|node| node.attribute("data-id") == Some("edge-1"))
        .unwrap();
    let points = base64::engine::general_purpose::STANDARD
        .decode(edge.attribute("data-points").unwrap())
        .unwrap();
    let outer: Vec<LayoutPoint> = serde_json::from_slice(&points).unwrap();
    let target = outer.last().unwrap();
    let (lead, distance) = (outer[outer.len() - 2].x, 80.0 / 6.0);
    let shoulder = target.x + distance;
    assert!(lead > shoulder);
    let shaft = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
    let approach: Vec<_> = shaft
        .segments()
        .filter(|segment| (segment.end() - Point::new(shoulder, target.y)).hypot() < 1e-7)
        .collect();
    assert_eq!(approach.len(), 2);
    for segment in approach {
        for t in [0.0, 0.25, 0.5, 0.75] {
            assert!((segment.eval(t).y - target.y).abs() < 1e-7, "{segment:?}");
        }
    }

    let view_box: svgtypes::ViewBox = document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .parse()
        .unwrap();
    let view = Rect::new(
        view_box.x,
        view_box.y,
        view_box.x + view_box.w,
        view_box.y + view_box.h,
    )
    .inflate(1e-6, 1e-6);
    // Rough control points from the exterior shaft and the junction wire share one viewport.
    let ink = shaft.control_box().inflate(0.75, 0.75);
    assert_eq!(view.union(ink), view, "{view:?} clips {ink:?}");
}

#[test]
fn shoal_architecture_separates_wide_markers_projected_from_the_same_child() {
    let source = "---\nconfig: {layout: shoal, htmlLabels: false, architecture: {iconSize: 160}}\n---\n\
        architecture-beta\ngroup g\njunction j in g\nservice a(server)[A]\n\
        service b(server)[B]\nalign column a b\nj{group}:R <-- L:a\nj{group}:R <-- L:b\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let rendered = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    let mut intervals = Vec::new();
    for arrow in document
        .descendants()
        .filter(|node| node.attribute("class") == Some("arrow"))
    {
        let translation: svgtypes::Transform =
            arrow.attribute("transform").unwrap().parse().unwrap();
        let ys = svgtypes::PointsParser::from(arrow.attribute("points").unwrap())
            .map(|(_, y)| y + translation.f);
        intervals.push(ys.fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], y| {
            [lo.min(y), hi.max(y)]
        }));
    }
    assert_eq!(intervals.len(), 2);
    intervals.sort_by(|a, b| a[0].total_cmp(&b[0]));
    assert!(intervals[0][1] < intervals[1][0], "{intervals:?}");
}
