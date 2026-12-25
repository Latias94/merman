#![cfg(all(feature = "diagram-sequence", feature = "svg"))]

use merman::svg::SvgOutputProfile;
use merman::{
    OperationControl, RenderError, RenderOutput, RenderRequest, Renderer, SvgOutput, SvgRequest,
};

#[cfg(feature = "native-compact")]
#[path = "native_compact/paint.rs"]
mod paint;

#[cfg(feature = "native-compact")]
fn inherited_attr<'tree>(node: roxmltree::Node<'tree, '_>, name: &str) -> Option<&'tree str> {
    node.attribute(name).or_else(|| {
        node.ancestors()
            .skip(1)
            .filter(|ancestor| ancestor.has_tag_name("g"))
            .find_map(|group| group.attribute(name))
    })
}

#[cfg(feature = "native-compact")]
// Parse the absolute commands emitted by the SVG profiles, retaining the exact arc operands.
fn path_segments(mut data: &str) -> Vec<(char, Vec<f64>)> {
    let separator = |ch: char| ch == ',' || ch.is_ascii_whitespace();
    let digits = |ch: char| ch.is_ascii_digit();
    let mut segments = Vec::new();
    let (mut pen, mut start) = ([0.0; 2], [0.0; 2]);
    let mut command = ' ';
    data = data.trim_start_matches(separator);
    while let Some(first) = data.chars().next() {
        if first.is_ascii_alphabetic() {
            command = first;
            data = &data[1..];
        }
        assert!(!segments.is_empty() || command == 'M', "expected MoveTo");
        let count = match command {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            'C' => 6,
            'A' => 7,
            'Z' => 0,
            _ => panic!("unexpected SVG command {command:?} near {data:?}"),
        };
        let mut args = Vec::with_capacity(count);
        for index in 0..count {
            data = data.trim_start_matches(separator);
            let rest = if command == 'A' && matches!(index, 3 | 4) {
                data.strip_prefix(['0', '1']).expect("expected arc flag")
            } else {
                let unsigned = data.strip_prefix(['+', '-']).unwrap_or(data);
                let mut rest = unsigned.trim_start_matches(digits);
                if let Some(fraction) = rest.strip_prefix('.') {
                    rest = fraction.trim_start_matches(digits);
                }
                if let Some(exponent) = rest.strip_prefix(['e', 'E']) {
                    rest = exponent
                        .strip_prefix(['+', '-'])
                        .unwrap_or(exponent)
                        .trim_start_matches(digits);
                }
                rest
            };
            let (number, tail) = data.split_at(data.len() - rest.len());
            args.push(
                number
                    .parse()
                    .unwrap_or_else(|_| panic!("invalid SVG operand near {data:?}")),
            );
            data = tail;
        }
        match command {
            'H' => args.push(pen[1]),
            'V' => args.insert(0, pen[0]),
            _ => {}
        }
        pen = if command == 'Z' {
            start
        } else {
            args[args.len() - 2..].try_into().unwrap()
        };
        if command == 'M' {
            start = pen;
        }
        let normalized = if matches!(command, 'H' | 'V') {
            'L'
        } else {
            command
        };
        segments.push((normalized, args));
        command = match command {
            'M' => 'L',
            'Z' => ' ',
            other => other,
        };
        data = data.trim_start_matches(separator);
    }
    segments
}

#[cfg(feature = "native-compact")]
fn assert_path(node: roxmltree::Node<'_, '_>, expected: &str) {
    assert_eq!(
        path_segments(node.attribute("d").unwrap()),
        path_segments(expected)
    );
}

const SEQUENCE: &str = r#"---
config:
  look: classic
  theme: default
  sequence:
    diagramMarginX: 0
    diagramMarginY: 0
    mirrorActors: true
---
sequenceDiagram
    participant Client
    participant Server
    Client->>Server: Send request
    Note over Server: Plain note
"#;

#[test]
#[cfg(feature = "parity-svg")]
fn sequence_carbon_copy_margin_rule_keeps_its_one_pixel_pen() {
    use merman::theme::{BuiltinPreset, ThemeSelection};

    fn margin_width(group: &usvg::Group) -> Option<f32> {
        group.children().iter().find_map(|node| match node {
            usvg::Node::Group(group) => margin_width(group),
            usvg::Node::Path(path) => path.stroke().and_then(|stroke| {
                let margin = usvg::Paint::Color(usvg::Color::new_rgb(179, 75, 66));
                (stroke.paint() == &margin).then(|| stroke.width().get())
            }),
            _ => None,
        })
    }

    let output = standalone(
        SEQUENCE,
        SvgRequest::default()
            .with_native_theme(ThemeSelection::preset(BuiltinPreset::CarbonCopy, None)),
    )
    .unwrap();
    let svg = usvg::Tree::from_str(
        output.svg(),
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .unwrap();
    assert_eq!(margin_width(svg.root()), Some(1.0));
}

#[cfg(feature = "native-compact")]
#[test]
#[cfg(feature = "parity-svg")]
fn sequence_typography_is_admitted_by_both_inline_contracts() {
    use merman::svg::SvgPipeline;
    use merman::theme::{BuiltinPreset, ThemeSelection};
    use merman_render::environment::RenderEnvironment;

    let parity =
        SvgRequest::default().with_native_theme(ThemeSelection::preset(BuiltinPreset::Paper, None));
    for request in [compact_request(), parity] {
        let svg = standalone(SEQUENCE, request).unwrap();
        for pipeline in [
            SvgPipeline::parity().with_static_inline_contract("static"),
            SvgPipeline::parity().with_browser_inline_contract("browser"),
        ] {
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let inline = pipeline.process_to_string(svg.svg(), &session).unwrap();
            let parsed = roxmltree::Document::parse(&inline).unwrap();
            let style = parsed.root_element().attribute("style").unwrap();
            assert!(
                style
                    .split(';')
                    .any(|property| property.trim() == "text-transform:none")
            );
        }
    }
}

#[cfg(feature = "native-compact")]
const TITLED: &str = r##"---
title: "Frontmatter #lt; title & scope"
config:
  look: classic
  theme: default
  themeVariables:
    fontFamily: "Title Root, serif"
    fontSize: 29px
    textColor: "#123456"
---
sequenceDiagram
    accTitle: Accessible name
    Client->>Server: Request
"##;

#[cfg(feature = "native-compact")]
#[cfg(feature = "parity-svg")]
const NUMBERED: &str = r##"---
config:
  look: classic
  theme: default
  themeVariables:
    signalColor: "#345678"
    sequenceNumberColor: "#DCBA98"
---
sequenceDiagram
    participant Client
    participant Server
    activate Client
    activate Client
    Client->>Server: Before numbering
    autonumber 10.01 .01
    Client->>Server: Start decimal
    opt Counting only signals
        Note over Server: This does not consume a number
        Server-->>Client: Next decimal
    end
    autonumber off
    Client->>Server: Hidden decimal
    deactivate Client
    autonumber
    Client->>Server: Continue after hidden signal
    autonumber 999999 0
    Server<<-->>Client: Restart with retained step
    deactivate Client
    autonumber 0
    Server-->>Client: Keep start and reset step
    Client->>Server: After default step
    autonumber 8
    Server-->>Client: One digit
"##;

const STANDARD_FRAMES: &str = r#"---
config:
  look: classic
  theme: default
---
sequenceDiagram
    opt Cached
        par Read
            Client->>Server: Lookup
        and Notify
            Server-->>Client: Notify
        end
        Note over Server: After parallel
    end
    critical Write
        Client->>Server: Save
    option Rollback
        break Failed
            Server-->>Client: Stop
        end
        Client->>Server: Retry
    option Audit
        Server-->>Client: Record
    end
"#;

const SELF_MESSAGES: &str = r#"---
config:
  look: classic
  theme: default
  sequence:
    rightAngles: false
    messageAlign: right
---
sequenceDiagram
    participant Client
    participant Service
    activate Client
    autonumber 11 .5
    Client->>Client: Prepare<br>loop
    Client<<-->>Client: Poll
    autonumber off
    Client->Client: Record
    deactivate Client
    Client->>Service: Transfer
"#;

#[cfg(feature = "native-compact")]
const FRAMED_RECTS: &str = r##"---
config:
  look: classic
  theme: default
  themeVariables:
    rectBkgColor: "#213243"
  sequence:
    labelBoxHeight: 4
---
sequenceDiagram
    opt Parent
        rect rgba(237, 18, 8, 0.5)
            critical Nested
                rect
                    Client->>Server: Request
                end
            option Other
                Server-->>Client: Fallback
            end
        end
    end
    rect rgb(8, 150, 70)
        Client->>Server: Second
    end
"##;

fn standalone(source: &str, request: SvgRequest) -> Result<SvgOutput, RenderError> {
    let output =
        Renderer::new().render(RenderRequest::svg(source, OperationControl::new(), request))?;
    let RenderOutput::Svg(Some(svg)) = output else {
        panic!("expected a standalone SVG");
    };
    Ok(svg)
}

fn compact_request() -> SvgRequest {
    SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact)
}

fn compact_unsupported(error: RenderError) -> &'static str {
    let RenderError::Svg(merman_render::Error::UnsupportedSvgOutputProfile { profile, reason }) =
        error
    else {
        panic!("expected an unsupported output profile, got {error:?}");
    };
    assert_eq!(profile, SvgOutputProfile::NativeCompact);
    assert!(!reason.is_empty());
    reason
}

#[test]
#[cfg(any(feature = "native-compact", feature = "parity-svg"))]
fn default_sequence_svg_matches_auto_selection() {
    for source in [SEQUENCE, STANDARD_FRAMES, SELF_MESSAGES] {
        let default = standalone(source, SvgRequest::default()).unwrap();
        #[cfg(feature = "native-compact")]
        let profile = SvgOutputProfile::NativeCompact;
        #[cfg(not(feature = "native-compact"))]
        let profile = SvgOutputProfile::MermaidV12Parity;
        let explicit =
            standalone(source, SvgRequest::default().with_output_profile(profile)).unwrap();
        assert_eq!(default.svg(), explicit.svg());
        #[cfg(feature = "parity-svg")]
        {
            let parity = standalone(
                source,
                SvgRequest::default().with_output_profile(SvgOutputProfile::MermaidV12Parity),
            )
            .unwrap();
            assert!(parity.svg().contains("<style"));
        }
    }
}

#[cfg(feature = "native-compact")]
fn assert_no_css_or_html(root: roxmltree::Node<'_, '_>) {
    assert!(
        !root
            .descendants()
            .any(|node| node.has_tag_name("foreignObject") || node.has_tag_name("style"))
    );
}

#[cfg(feature = "native-compact")]
fn positive_attribute(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
    match name {
        "stroke-width" => inherited_attr(node, name),
        _ => node.attribute(name),
    }
    .and_then(|value| value.parse::<f64>().ok())
    .is_some_and(|value| value.is_finite() && value > 0.0)
}

#[cfg(feature = "native-compact")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_sequence_projects_visible_title_separately_from_accessibility_metadata() {
    use merman::theme::{Color, ThemeCompiler, ThemeSelection};

    let source_title = TITLED.replace("    accTitle:", "    title In-source title\n    accTitle:");
    let native = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2, "extends": "paper",
                "roles": {"text.title": "#2468AC"},
                "typography": {
                    "serif": ["Display Serif", "serif"], "title_family": "serif",
                    "base_size_px": 24, "title_weight": 650
                }
            }"##,
            None,
        )
        .map(ThemeSelection::compiled)
        .unwrap();

    for (source, expected, native) in [
        (TITLED, "Frontmatter < title & scope", None),
        (source_title.as_str(), "In-source title", Some(native)),
    ] {
        let mut compact_request = compact_request();
        let mut parity_request = SvgRequest::default()
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        if let Some(theme) = &native {
            compact_request = compact_request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT);
            parity_request = parity_request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT);
        }
        let compact = standalone(source, compact_request).unwrap();
        let parity = standalone(source, parity_request).unwrap();
        let compact = roxmltree::Document::parse(compact.svg()).unwrap();
        let parity = roxmltree::Document::parse(parity.svg()).unwrap();
        let root = compact.root_element();
        let parity_root = parity.root_element();
        assert_no_css_or_html(root);
        assert_eq!(root.attribute("viewBox"), parity_root.attribute("viewBox"));

        let accessible = root
            .children()
            .find(|node| node.has_tag_name("title"))
            .unwrap();
        assert_eq!(accessible.text(), Some("Accessible name"));
        assert_eq!(
            root.attribute("aria-labelledby"),
            accessible.attribute("id")
        );
        let annotation = root.children().rfind(roxmltree::Node::is_element).unwrap();
        assert_eq!(annotation.attribute("data-scene-role"), Some("annotation"));
        let visible = annotation.first_element_child().unwrap();
        assert!(visible.has_tag_name("text"));
        assert_eq!(visible.text(), Some(expected));
        let original = parity_root
            .children()
            .find(|node| node.has_tag_name("text") && node.text() == Some(expected))
            .unwrap();
        for attribute in ["x", "y"] {
            assert_eq!(visible.attribute(attribute), original.attribute(attribute));
        }
        let anchor = if native.is_some() { "middle" } else { "start" };
        assert_eq!(inherited_attr(visible, "text-anchor"), Some(anchor));
        assert_eq!(
            inherited_attr(original, "text-anchor").unwrap_or("start"),
            anchor
        );
        assert_eq!(visible.attribute("dominant-baseline"), Some("alphabetic"));
        let [family, size, weight, fill] = if native.is_some() {
            [r#""Display Serif", serif"#, "24px", "650", "#2468AC"]
        } else {
            [r#""Title Root", serif"#, "29px", "400", "#123456"]
        };
        for (attribute, value) in [
            ("font-family", family),
            ("font-size", size),
            ("font-weight", weight),
            ("fill", fill),
        ] {
            assert_eq!(inherited_attr(visible, attribute), Some(value));
        }
    }
}

#[cfg(feature = "native-compact")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_sequence_badges_keep_parity_counter_positions_and_paint() {
    use merman::theme::{Color, ThemeCompiler, ThemeSelection};

    let forced = NUMBERED.replace(
        "  theme: default\n",
        "  theme: default\n  fontFamily: 'Badge Face, serif'\n  fontWeight: 700\n  sequence:\n    showSequenceNumbers: true\n",
    );
    let native = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2, "extends": "paper",
                "roles": {"stroke.connector": "#E3D7CB"},
                "typography": {
                    "mono": ["Badge Mono", "monospace"], "body_family": "mono",
                    "base_size_px": 24, "label_weight": 650
                }
            }"##,
            None,
        )
        .map(ThemeSelection::compiled)
        .unwrap();
    let visible: &[&str] = &[
        "10.01",
        "10.02",
        "10.04",
        "999999",
        "999999.01",
        "1000000.01",
        "8",
    ];
    let always: &[&str] = &[
        "1",
        "10.01",
        "10.02",
        "10.03",
        "10.04",
        "999999",
        "999999.01",
        "1000000.01",
        "8",
    ];
    for (source, native, expected, family, weight, badge, ink) in [
        (
            NUMBERED,
            None,
            visible,
            "sans-serif",
            "400",
            "#345678",
            "#DCBA98",
        ),
        (
            forced.as_str(),
            None,
            always,
            r#""Badge Face", serif"#,
            "700",
            "#345678",
            "#DCBA98",
        ),
        (
            NUMBERED,
            Some(native),
            visible,
            r#""Badge Mono", monospace"#,
            "650",
            "#E3D7CB",
            "#000000",
        ),
    ] {
        let mut compact_request = compact_request();
        let mut parity_request = SvgRequest::default()
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        if let Some(theme) = &native {
            compact_request = compact_request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT);
            parity_request = parity_request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT);
        }
        let compact = standalone(source, compact_request).unwrap();
        let parity = standalone(source, parity_request).unwrap();
        let compact = roxmltree::Document::parse(compact.svg()).unwrap();
        let parity = roxmltree::Document::parse(parity.svg()).unwrap();
        let root = compact.root_element();
        assert_no_css_or_html(root);

        let badges = root
            .children()
            .filter(|node| node.attribute("data-scene-role") == Some("edge"))
            .map(|group| {
                group
                    .children()
                    .filter(roxmltree::Node::is_element)
                    .collect::<Vec<_>>()
            })
            .filter(|children| children.len() > 1)
            .collect::<Vec<_>>();
        let parity_labels = parity
            .descendants()
            .filter(|node| node.attribute("class") == Some("sequenceNumber"))
            .collect::<Vec<_>>();
        let parity_centers = parity
            .descendants()
            .filter(|node| {
                node.has_tag_name("line")
                    && inherited_attr(*node, "marker-start")
                        .is_some_and(|url| url.ends_with("-sequencenumber)"))
            })
            .collect::<Vec<_>>();
        assert_eq!(badges.len(), expected.len());
        assert_eq!(parity_labels.len(), expected.len());
        assert_eq!(parity_centers.len(), expected.len());

        let active_client_left = root
            .children()
            .filter(|node| node.attribute("data-scene-role") == Some("activation"))
            .filter_map(|node| node.first_element_child())
            .map(|node| node.attribute("x").unwrap().parse::<f64>().unwrap())
            .reduce(f64::min)
            .unwrap();
        for (((items, original), center), &number) in badges
            .iter()
            .zip(parity_labels)
            .zip(parity_centers)
            .zip(expected)
        {
            let [shaft, circle, text] = items.as_slice() else {
                panic!("expected a shaft followed by its badge and number");
            };
            assert!(shaft.has_tag_name("path"));
            assert!(circle.has_tag_name("circle"));
            assert_eq!(circle.attribute("cx"), center.attribute("x1"));
            assert_eq!(circle.attribute("cy"), center.attribute("y1"));
            assert_eq!(circle.attribute("r"), Some("12"));
            assert_eq!(inherited_attr(*circle, "fill"), Some(badge));
            assert!(text.has_tag_name("text"));
            assert_eq!(text.text(), Some(number));
            assert_eq!(text.text(), original.text());
            for attribute in ["x", "y"] {
                assert_eq!(text.attribute(attribute), original.attribute(attribute));
            }
            for attribute in ["font-size", "text-anchor"] {
                assert_eq!(
                    inherited_attr(*text, attribute),
                    inherited_attr(original, attribute)
                );
            }
            assert_eq!(inherited_attr(*text, "font-family"), Some(family));
            assert_eq!(inherited_attr(*text, "font-weight"), Some(weight));
            assert_eq!(inherited_attr(*text, "fill"), Some(ink));
            if number == "10.01" {
                assert_eq!(
                    circle.attribute("cx").unwrap().parse::<f64>().unwrap(),
                    active_client_left + 1.0,
                );
            }
        }
    }
}

#[cfg(feature = "native-compact")]
#[test]
fn compact_sequence_fits_non_self_autonumber_badges_with_zero_margins() {
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};

    const SOURCE: &str = "\
---
config:
  look: classic
  theme: default
  sequence:
    width: 12
    wrapPadding: 0
    diagramMarginX: 0
    diagramMarginY: 0
    mirrorActors: false
---
sequenceDiagram
    participant A
    participant B
    autonumber 9
    A->>B: X
    B-->>A: Y
";
    let output = standalone(SOURCE, compact_request()).unwrap();
    let document = roxmltree::Document::parse(output.svg()).unwrap();
    let root = document.root_element();
    let [left, top, width, height]: [f64; 4] = root
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|value| value.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let badges = root
        .descendants()
        .filter(|node| node.has_tag_name("circle"))
        .collect::<Vec<_>>();
    assert_eq!(badges.len(), 2);
    for badge in badges {
        let [center_x, center_y, radius] =
            ["cx", "cy", "r"].map(|key| badge.attribute(key).unwrap().parse::<f64>().unwrap());
        assert!(center_x - radius >= left && center_x + radius <= left + width);
        assert!(center_y - radius >= top && center_y + radius <= top + height);
    }

    let elements = root
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    let with_element_cap = |maximum| {
        let mut request = compact_request();
        request.environment = request.environment.with_resource_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgElements, maximum)
                .unwrap(),
        );
        standalone(SOURCE, request)
    };
    assert_eq!(with_element_cap(elements).unwrap().svg(), output.svg());
    assert!(matches!(
        with_element_cap(elements - 1),
        Err(RenderError::ResourceLimitExceeded(limit))
            if limit.id == "max_svg_elements"
                && limit.maximum == (elements - 1) as u64
                && limit.actual == elements as u64
    ));
}

#[cfg(feature = "native-compact")]
#[test]
fn compact_sequence_has_visible_svg_and_locally_scoped_markers() {
    for diagram_id in ["compact-client", "compact-server"] {
        let mut request = compact_request();
        request.options.diagram_id = Some(diagram_id.to_owned());
        let svg = standalone(SEQUENCE, request).unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        let root = document.root_element();
        assert!(root.has_tag_name(("http://www.w3.org/2000/svg", "svg")));
        assert_eq!(root.attribute("id"), Some(diagram_id));
        assert_no_css_or_html(root);

        let find_text = |label: &str| {
            root.descendants()
                .find(|node| node.has_tag_name("text") && node.text() == Some(label))
                .unwrap_or_else(|| panic!("missing SVG text {label}"))
        };
        for label in ["Client", "Server", "Plain note"] {
            let rect = find_text(label)
                .parent()
                .unwrap()
                .children()
                .find(|child| child.has_tag_name("rect"))
                .unwrap_or_else(|| panic!("missing rectangle for {label}"));
            assert!(positive_attribute(rect, "width") && positive_attribute(rect, "height"));
            assert!(inherited_attr(rect, "fill").is_some_and(|fill| fill != "none"));
        }
        find_text("Send request");

        let shaft = root
            .descendants()
            .find(|node| node.has_tag_name("path") && inherited_attr(*node, "marker-end").is_some())
            .expect("expected the message shaft and its end marker");
        assert!(positive_attribute(shaft, "stroke-width"));
        let path = shaft.attribute("d").unwrap();
        let segments = path_segments(path);
        let [('M', start), ('L', end)] = segments.as_slice() else {
            panic!("expected one straight message segment, got {path}");
        };
        assert!(start[0] < end[0]);
        assert_eq!(start[1], end[1]);

        let marker_id = inherited_attr(shaft, "marker-end")
            .and_then(|url| url.strip_prefix("url(#"))
            .and_then(|url| url.strip_suffix(')'))
            .expect("expected a same-document marker reference");
        assert!(marker_id.starts_with(&format!("{diagram_id}-")));
        assert!(root.descendants().any(|node| {
            node.has_tag_name("marker")
                && node.attribute("id") == Some(marker_id)
                && node
                    .parent()
                    .is_some_and(|parent| parent.has_tag_name("defs"))
        }));
    }
}

#[cfg(feature = "native-compact")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_sequence_projects_standard_frames_in_close_order() {
    let compact = standalone(STANDARD_FRAMES, compact_request()).unwrap();
    let parity = standalone(
        STANDARD_FRAMES,
        SvgRequest::default().with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    let compact = roxmltree::Document::parse(compact.svg()).unwrap();
    let parity = roxmltree::Document::parse(parity.svg()).unwrap();
    let root = compact.root_element();
    assert_no_css_or_html(root);
    let roles = root
        .children()
        .filter_map(|node| node.attribute("data-scene-role"))
        .filter(|role| matches!(*role, "cluster" | "note"))
        .collect::<Vec<_>>();
    assert_eq!(roles, ["cluster", "note", "cluster", "cluster", "cluster"]);

    let compact_frames = root
        .children()
        .filter(|node| node.attribute("data-scene-role") == Some("cluster"))
        .collect::<Vec<_>>();
    let parity_frames = parity
        .root_element()
        .children()
        .filter(|node| node.attribute("data-et") == Some("control-structure"))
        .collect::<Vec<_>>();
    let expected: &[(&[&str], usize)] = &[
        (&["par", "[Read]", "[Notify]"], 1),
        (&["opt", "[Cached]"], 0),
        (&["break", "[Failed]"], 0),
        (&["critical", "[Write]", "[Rollback]", "[Audit]"], 2),
    ];
    assert_eq!(compact_frames.len(), expected.len());
    assert_eq!(parity_frames.len(), expected.len());
    for ((frame, parity_frame), &(labels, sections)) in
        compact_frames.into_iter().zip(parity_frames).zip(expected)
    {
        let text = frame
            .children()
            .filter(|node| node.has_tag_name("text"))
            .filter_map(|node| node.text())
            .collect::<Vec<_>>();
        assert_eq!(text, labels);
        let paths = frame
            .children()
            .filter(|node| node.has_tag_name("path"))
            .collect::<Vec<_>>();
        let lines = parity_frame
            .children()
            .filter(|node| node.has_tag_name("line"))
            .collect::<Vec<_>>();
        assert_eq!(paths.len(), 5 + sections);
        assert_eq!(lines.len(), 4 + sections);
        for (index, (path, line)) in paths.into_iter().zip(lines).enumerate() {
            let [x1, y1, x2, y2] =
                ["x1", "y1", "x2", "y2"].map(|name| line.attribute(name).unwrap());
            assert_path(path, &format!("M{x1} {y1} L{x2} {y2}"));
            assert_eq!(
                path.attribute("stroke-dasharray"),
                Some(if index < 4 { "2 2" } else { "3 3" }),
            );
        }
    }
}

#[cfg(feature = "native-compact")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_sequence_paints_rects_and_native_frames_beneath_the_actors() {
    use merman::theme::{Color, ThemeCompiler, ThemeSelection};

    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2, "extends": "paper",
                "typography": {
                    "base_size_px": 23, "label_weight": 650,
                    "body_family": "mono", "mono": ["Frame Mono", "monospace"]
                },
                "roles": {
                    "surface.container": "#A1B2C3", "stroke.border": "#603254",
                    "surface.emphasis": "#244466", "text.on_emphasis": "#F0F1F2",
                    "text.primary": "#143256"
                },
                "form": {"elevation": "flat", "container_radius": 9, "stroke_width": 3.5}
            }"##,
            None,
        )
        .map(ThemeSelection::compiled)
        .unwrap();

    for native in [None, Some(theme)] {
        let mut compact_request = compact_request();
        let mut parity_request = SvgRequest::default()
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        if let Some(theme) = &native {
            compact_request = compact_request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT);
            parity_request = parity_request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT);
        }
        let compact = standalone(FRAMED_RECTS, compact_request).unwrap();
        let parity = standalone(FRAMED_RECTS, parity_request).unwrap();
        let compact = roxmltree::Document::parse(compact.svg()).unwrap();
        let parity = roxmltree::Document::parse(parity.svg()).unwrap();
        let root = compact.root_element();
        assert_no_css_or_html(root);
        let first_group = root.children().find(|node| node.has_tag_name("g")).unwrap();
        assert_eq!(first_group.attribute("data-scene-role"), Some("depth"));
        assert_eq!(first_group.attribute("aria-hidden"), Some("true"));
        let backgrounds = first_group
            .children()
            .filter(roxmltree::Node::is_element)
            .collect::<Vec<_>>();
        let original_backgrounds = parity
            .root_element()
            .children()
            .filter(|node| {
                node.has_tag_name("rect")
                    && matches!(
                        node.attribute("class"),
                        Some("rect" | "merman-sequence-frame-surface")
                    )
            })
            .collect::<Vec<_>>();
        let expected_fills: &[&str] = if native.is_some() {
            &["#089646", "#A1B2C3", "#ED1208", "#A1B2C3", "#A1B2C3"]
        } else {
            &["#089646", "#ED1208", "#213243"]
        };
        assert_eq!(backgrounds.len(), expected_fills.len());
        assert_eq!(backgrounds.len(), original_backgrounds.len());
        for ((rect, original), &fill) in backgrounds
            .into_iter()
            .zip(original_backgrounds)
            .zip(expected_fills)
        {
            assert!(rect.has_tag_name("rect"));
            assert_eq!(inherited_attr(rect, "fill"), Some(fill));
            assert_eq!(inherited_attr(rect, "stroke"), None);
            assert_eq!(
                rect.attribute("fill-opacity"),
                (fill == "#ED1208").then_some("0.5")
            );
            for attribute in ["x", "y", "width", "height", "rx"] {
                assert_eq!(rect.attribute(attribute), original.attribute(attribute));
            }
        }

        if native.is_some() {
            let frame = root
                .children()
                .find(|node| node.attribute("data-scene-role") == Some("cluster"))
                .unwrap();
            let paths = frame
                .children()
                .filter(|node| node.has_tag_name("path"))
                .collect::<Vec<_>>();
            let [border, .., keyword_box] = paths.as_slice() else {
                panic!("expected a frame outline and keyword box");
            };
            for path in [border, keyword_box] {
                assert_eq!(inherited_attr(*path, "stroke"), Some("#603254"));
                assert_eq!(inherited_attr(*path, "stroke-width"), Some("3.5"));
            }
            assert_eq!(inherited_attr(*keyword_box, "fill"), Some("#244466"));
            for (label, fill) in [
                ("critical", "#F0F1F2"),
                ("[Nested]", "#143256"),
                ("[Other]", "#143256"),
            ] {
                let text = frame
                    .children()
                    .find(|node| node.has_tag_name("text") && node.text() == Some(label))
                    .unwrap();
                assert_eq!(inherited_attr(text, "fill"), Some(fill));
                assert_eq!(inherited_attr(text, "font-size"), Some("23px"));
                assert_eq!(inherited_attr(text, "font-weight"), Some("650"));
                assert_eq!(
                    inherited_attr(text, "font-family"),
                    Some(r#""Frame Mono", monospace"#)
                );
            }
            let original_frame = parity
                .root_element()
                .children()
                .find(|node| node.attribute("data-et") == Some("control-structure"))
                .unwrap();
            let original_points = original_frame
                .children()
                .find(|node| node.has_tag_name("polygon"))
                .unwrap()
                .attribute("points")
                .unwrap();
            let coordinates = original_points
                .split([',', ' '])
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>();
            let [x1, y1, x2, y2, x3, y3, x4, y4, x5, y5] = coordinates.as_slice() else {
                panic!("expected the five-point keyword box");
            };
            assert_path(
                *keyword_box,
                &format!("M{x1} {y1} L{x2} {y2} L{x3} {y3} L{x4} {y4} L{x5} {y5} Z"),
            );
        }
    }
}

#[cfg(feature = "native-compact")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_sequence_rejects_unresolved_rect_paint_without_falling_back() {
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};

    let source = FRAMED_RECTS.replace("#213243", "currentColor");
    assert!(
        standalone(&source, SvgRequest::default())
            .unwrap()
            .svg()
            .contains(r#"fill="currentColor""#)
    );
    let mut limited = compact_request();
    limited.environment = limited.environment.with_resource_policy(
        RenderResourcePolicy::interactive()
            .with_limit(ResourceLimitId::MaxSvgElements, 1)
            .unwrap(),
    );
    for request in [compact_request(), limited] {
        let error = standalone(&source, request).map(|_| ()).unwrap_err();
        assert_eq!(compact_unsupported(error), "unresolved-paint");
    }
}

#[cfg(feature = "native-compact")]
#[test]
fn compact_sequence_admits_an_unpainted_rect_background() {
    let source = "\
---
config:
  look: classic
  theme: default
---
sequenceDiagram
rect none
A->>B: Send
end";
    let svg = standalone(source, compact_request()).unwrap();
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    let background = document
        .root_element()
        .children()
        .find(|node| node.attribute("data-scene-role") == Some("depth"))
        .unwrap()
        .first_element_child()
        .unwrap();
    assert!(background.has_tag_name("rect"));
    assert_eq!(inherited_attr(background, "fill"), Some("none"));
    assert_eq!(inherited_attr(background, "stroke"), None);
}

#[cfg(feature = "native-compact")]
#[test]
fn compact_sequence_admits_original_presets_on_a_transparent_canvas() {
    use merman::theme::{BuiltinPreset, Color, ThemeSelection};

    for (preset, arrow_path) in [
        (BuiltinPreset::Blueprint, "M1 1 L10 5 L1 9"),
        (BuiltinPreset::Cyberpunk, "M-1 0 L10 5 L-1 10 L2 5 Z"),
    ] {
        let theme = ThemeSelection::preset(preset, None);
        let request = compact_request().with_native_theme(theme.clone());
        for request in [
            request.clone(),
            request.clone().with_background(Color::rgb(18, 52, 86)),
            request.clone().with_background(Color::rgba(18, 52, 86, 1)),
        ] {
            let error = standalone(SEQUENCE, request).map(|_| ()).unwrap_err();
            assert_eq!(compact_unsupported(error), "canvas-texture");
        }

        let transparent = Color::rgba(18, 52, 86, 0);
        for request in [
            request.with_background(transparent),
            compact_request().with_native_theme(theme.with_background(transparent)),
        ] {
            let svg = standalone(SEQUENCE, request).unwrap();
            let document = roxmltree::Document::parse(svg.svg()).unwrap();
            let root = document.root_element();
            paint::assert_transparent_scene(root);
            assert!(
                root.descendants()
                    .any(|node| node.has_tag_name("text") && node.text() == Some("Send request"))
            );
            let glyph = paint::endpoint_glyph(root);
            assert_path(glyph, arrow_path);
            let stroke = inherited_attr(glyph, "stroke").expect("expected painted arrow outline");
            assert_ne!(stroke, "none");
            if preset == BuiltinPreset::Blueprint {
                assert_eq!(inherited_attr(glyph, "fill"), Some("none"));
                assert!(
                    !root
                        .children()
                        .any(|node| node.attribute("data-scene-role") == Some("depth"))
                );
            } else {
                assert_eq!(inherited_attr(glyph, "fill"), Some(stroke));
                paint::assert_cyberpunk_shadows(root, 4);
            }
        }
    }
}

#[cfg(feature = "native-compact")]
#[test]
fn compact_sequence_transparent_canvas_rejects_blurred_elevation() {
    use merman::theme::{Color, ThemeCompiler, ThemeSelection};

    let blurred_theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"cyberpunk","form":{"elevation":"soft"}}"#,
            None,
        )
        .unwrap();
    let request = compact_request()
        .with_native_theme(ThemeSelection::compiled(blurred_theme))
        .with_background(Color::TRANSPARENT);
    let error = standalone(SEQUENCE, request).map(|_| ()).unwrap_err();
    assert_eq!(compact_unsupported(error), "sequence-elevation");
}

#[test]
fn compact_sequence_rejects_instead_of_falling_back_to_parity() {
    let (source, reason_fragment) = if cfg!(feature = "native-compact") {
        (
            "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\n    Client-xClient: Self message with unsupported marker\n",
            Some("signal-marker"),
        )
    } else {
        (SEQUENCE, None)
    };
    let error = standalone(source, compact_request())
        .map(|_| ())
        .expect_err("compact must not return parity SVG");
    let reason = compact_unsupported(error);
    if let Some(fragment) = reason_fragment {
        assert!(reason.contains(fragment), "{reason}");
    }
}

#[cfg(all(
    feature = "native-compact",
    feature = "diagram-flowchart",
    not(any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal",
        feature = "layout-shoal-flat"
    ))
))]
#[test]
fn compact_rejects_an_unsupported_family_before_checking_its_layout_backend() {
    let source = "---\nconfig:\n  layout: dagre\n---\nflowchart LR\n    A --> B";
    let parity_error = standalone(source, SvgRequest::default())
        .map(|_| ())
        .unwrap_err();
    assert!(matches!(
        parity_error,
        RenderError::Svg(merman_render::Error::MissingCapability {
            capability: merman_render::RenderCapability::LayoutDagre,
            ..
        })
    ));
    let error = standalone(source, compact_request())
        .map(|_| ())
        .unwrap_err();
    assert!(compact_unsupported(error).contains("diagram family"));
}

#[test]
fn compact_sequence_rejects_non_standalone_or_custom_pipeline() {
    let error = Renderer::new()
        .render(RenderRequest::document(
            SEQUENCE,
            OperationControl::new(),
            compact_request(),
        ))
        .map(|_| ())
        .expect_err("compact is not a retained document profile");
    let reason = compact_unsupported(error);
    assert!(reason.contains("retained document"), "{reason}");

    #[cfg(feature = "native-compact")]
    {
        use merman::svg::{StripForeignObjectPostprocessor, SvgPipeline};

        let mut request = compact_request();
        request.pipeline =
            Some(SvgPipeline::parity().with_postprocessor(StripForeignObjectPostprocessor));
        let error = standalone(SEQUENCE, request)
            .map(|_| ())
            .expect_err("compact does not admit a custom SVG postprocessor");
        compact_unsupported(error);
    }
}

#[cfg(feature = "native-compact")]
#[test]
fn compact_sequence_admits_exact_svg_bytes_but_rejects_one_less() {
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};
    use merman::theme::{BuiltinPreset, ThemeSelection};

    let framed =
        format!("{SEQUENCE}    loop Retry\n        Client->>Server: Send again\n    end\n");
    let titled_and_numbered =
        TITLED.replace("    Client->>", "    autonumber 10.01 .01\n    Client->>");
    let theme = ThemeSelection::preset(BuiltinPreset::Prism, None);
    for (source, request) in [
        (SEQUENCE, compact_request()),
        (framed.as_str(), compact_request()),
        (STANDARD_FRAMES, compact_request()),
        (FRAMED_RECTS, compact_request().with_native_theme(theme)),
        (titled_and_numbered.as_str(), compact_request()),
        (SELF_MESSAGES, compact_request()),
    ] {
        let expected = standalone(source, request.clone()).unwrap();
        let bytes = expected.svg().len();
        let with_limit = |limit| {
            let mut request = request.clone();
            request.environment = request.environment.with_resource_policy(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxSvgBytes, limit)
                    .unwrap(),
            );
            standalone(source, request)
        };

        assert_eq!(with_limit(bytes).unwrap().svg(), expected.svg());
        let error = with_limit(bytes - 1)
            .map(|_| ())
            .expect_err("the actual byte budget is one byte short");
        let RenderError::ResourceLimitExceeded(limit) = error else {
            panic!("expected the SVG byte limit, got {error:?}");
        };
        assert_eq!(limit.id, "max_svg_bytes");
        assert_eq!(limit.maximum, (bytes - 1) as u64);
        assert!(limit.actual > limit.maximum);
    }
}

#[cfg(feature = "native-compact")]
#[test]
fn native_sequence_headless_signals_omit_the_open_marker() {
    use merman::theme::{BuiltinPreset, Color, ThemeSelection};

    let source = "---\nconfig: {look: classic, theme: default}\n---\nsequenceDiagram\nA->B: Headless\nB-->A: Dotted headless\n";
    let theme = ThemeSelection::preset(BuiltinPreset::Paper, None);
    for request in [SvgRequest::default(), compact_request()] {
        let svg = standalone(
            source,
            request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT),
        )
        .unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        assert!(document.descendants().all(|node| {
            inherited_attr(node, "marker-start").is_none()
                && inherited_attr(node, "marker-end").is_none()
        }));
        assert!(
            document
                .descendants()
                .filter(|node| node.has_tag_name("marker"))
                .all(|node| {
                    let id = node.attribute("id").unwrap();
                    !id.ends_with("-arrowhead") && !id.contains("-scene-marker-")
                })
        );
    }
}

#[cfg(feature = "native-compact")]
fn native_open_theme() -> merman::theme::ThemeSelection {
    use merman::theme::{ThemeCompiler, ThemeSelection};

    ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2, "extends": "paper",
                "roles": {"stroke.connector": "#345678"},
                "form": {"stroke_width": 1, "connector_width": 3, "marker_style": "open"}
            }"##,
            None,
        )
        .map(ThemeSelection::compiled)
        .unwrap()
}

#[cfg(feature = "native-compact")]
#[test]
fn native_sequence_open_self_marker_fits_a_zero_margin_viewport() {
    use merman::theme::Color;

    let source = r#"---
config:
  look: classic
  theme: default
  sequence:
    rightAngles: true
    mirrorActors: false
    boxMargin: 0
    diagramMarginX: 0
    diagramMarginY: 0
---
sequenceDiagram
    participant A
    A->>A: Retry
"#;
    let theme = native_open_theme();
    for request in [SvgRequest::default(), compact_request()] {
        let svg = standalone(
            source,
            request
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT),
        )
        .unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        let root = document.root_element();
        let shaft = root
            .descendants()
            .find(|node| node.has_tag_name("path") && inherited_attr(*node, "marker-end").is_some())
            .unwrap();
        let path = shaft.attribute("d").unwrap();
        let segments = path_segments(path);
        let [('M', _), ('L', _), ('L', bend), ('L', end)] = segments.as_slice() else {
            panic!("expected an orthogonal self-message path, got {path}");
        };
        let end_y = end[1];
        assert_eq!(bend[1], end_y, "{path}");
        let [_, top, _, height] = paint::view_box(root);
        // The horizontal return's marker extends four glyph units plus a round cap in y.
        assert!(top + height + 1e-6 >= end_y + 4.0 * 1.2 + 1.5, "{path}");
    }
}

#[cfg(feature = "native-compact")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_sequence_self_messages_keep_prepared_geometry_and_badges() {
    use merman::theme::Color;

    let native = native_open_theme();
    let orthogonal = SELF_MESSAGES.replace("rightAngles: false", "rightAngles: true");
    for source in [SELF_MESSAGES, orthogonal.as_str()] {
        for native in [None, Some(&native)] {
            let mut compact_request = compact_request();
            let mut parity_request = SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
            if let Some(theme) = native {
                compact_request = compact_request
                    .with_native_theme(theme.clone())
                    .with_background(Color::TRANSPARENT);
                parity_request = parity_request
                    .with_native_theme(theme.clone())
                    .with_background(Color::TRANSPARENT);
            }
            let compact = standalone(source, compact_request).unwrap();
            let parity = standalone(source, parity_request).unwrap();
            let compact = roxmltree::Document::parse(compact.svg()).unwrap();
            let parity = roxmltree::Document::parse(parity.svg()).unwrap();
            let root = compact.root_element();
            assert_no_css_or_html(root);
            assert_eq!(
                root.attribute("viewBox"),
                parity.root_element().attribute("viewBox")
            );
            let edges = root
                .children()
                .filter(|group| group.attribute("data-scene-role") == Some("edge"))
                .collect::<Vec<_>>();
            let loops = parity
                .descendants()
                .filter(|node| {
                    node.has_tag_name("path") && node.attribute("data-et") == Some("message")
                })
                .collect::<Vec<_>>();
            assert_eq!(edges.len(), 4);
            assert_eq!(loops.len(), 3);
            let marker = root
                .descendants()
                .find(|node| node.has_tag_name("marker"))
                .unwrap();
            let marker_url = format!("url(#{})", marker.attribute("id").unwrap());
            let activation_edge = native.map(|_| {
                let activation = root
                    .children()
                    .find(|node| node.attribute("data-scene-role") == Some("activation"))
                    .unwrap()
                    .first_element_child()
                    .unwrap();
                let number = |name| activation.attribute(name).unwrap().parse::<f64>().unwrap();
                let stroke = inherited_attr(activation, "stroke-width")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap();
                number("x") + number("width") + stroke / 2.0
            });
            if native.is_some() {
                let full_marker = parity
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("marker")
                            && node.attribute("id").unwrap().ends_with("-arrowhead")
                    })
                    .unwrap();
                for attr in [
                    "viewBox",
                    "refX",
                    "refY",
                    "markerUnits",
                    "orient",
                    "markerWidth",
                    "markerHeight",
                    "overflow",
                ] {
                    assert_eq!(
                        marker.attribute(attr),
                        full_marker.attribute(attr),
                        "{attr}"
                    );
                }
                assert_eq!(marker.attribute("viewBox"), Some("0 0 10 10"));
                assert_eq!(marker.attribute("markerWidth"), Some("12"));
                assert_eq!(marker.attribute("overflow"), Some("visible"));
                let tip = marker.first_element_child().unwrap();
                assert_eq!(inherited_attr(tip, "fill"), Some("none"));
                assert_eq!(inherited_attr(tip, "stroke"), Some("#345678"));
                assert_eq!(inherited_attr(tip, "stroke-width"), Some("2.5"));
                assert_eq!(tip.attribute("stroke-linecap"), Some("round"));
                assert_eq!(tip.attribute("stroke-linejoin"), Some("round"));
            }
            for (index, (edge, original)) in edges.iter().zip(loops).enumerate() {
                let shaft = edge.first_element_child().unwrap();
                let reference = original.attribute("d").unwrap();
                let expected = path_segments(reference);
                let ops: Vec<_> = expected.iter().map(|(op, _)| *op).collect();
                match ops.as_slice() {
                    ['M', 'C'] => {}
                    ['M', 'L', 'L', 'L'] => {
                        assert_eq!(expected[0].1[1], expected[1].1[1], "{reference}");
                        assert_eq!(expected[1].1[0], expected[2].1[0], "{reference}");
                        assert_eq!(expected[2].1[1], expected[3].1[1], "{reference}");
                    }
                    _ => panic!("unexpected parity self-message path {reference}"),
                }
                assert_eq!(path_segments(shaft.attribute("d").unwrap()), expected);
                if let Some(contact_x) = activation_edge {
                    let start_x = expected[0].1[0];
                    let end = &expected.last().unwrap().1;
                    let end_x = end[end.len() - 2];
                    for (attr, x) in [("marker-start", start_x), ("marker-end", end_x)] {
                        if inherited_attr(original, attr).is_some() {
                            assert_eq!(x - 1.5, contact_x);
                        }
                    }
                }
                let width = if native.is_some() { "3" } else { "1.5" };
                assert_eq!(inherited_attr(shaft, "stroke-width"), Some(width));
                assert_eq!(
                    shaft.attribute("stroke-dasharray"),
                    (index == 1).then_some("3 3"),
                );
                for endpoint in ["marker-start", "marker-end"] {
                    assert_eq!(
                        inherited_attr(shaft, endpoint),
                        inherited_attr(original, endpoint).map(|_| marker_url.as_str()),
                    );
                }
                let number = ["11", "11.5"].get(index).copied();
                let circle = edge.children().find(|node| node.has_tag_name("circle"));
                let text = edge.children().find(|node| node.has_tag_name("text"));
                assert_eq!(text.and_then(|node| node.text()), number);
                assert_eq!(circle.is_some(), number.is_some());
                if let Some(text) = text {
                    let parity_number = parity
                        .descendants()
                        .find(|node| {
                            node.attribute("class") == Some("sequenceNumber")
                                && node.text() == number
                        })
                        .unwrap();
                    for attr in ["x", "y"] {
                        assert_eq!(text.attribute(attr), parity_number.attribute(attr));
                    }
                    assert_eq!(
                        inherited_attr(text, "font-size"),
                        inherited_attr(parity_number, "font-size")
                    );
                    assert_eq!(
                        circle.unwrap().attribute("cx"),
                        parity_number.attribute("x")
                    );
                }
            }
            let labels = root
                .children()
                .filter(|group| group.attribute("data-scene-role") == Some("edge-label"))
                .flat_map(|group| group.children().filter(roxmltree::Node::is_element))
                .collect::<Vec<_>>();
            let parity_labels = parity
                .descendants()
                .filter(|node| node.attribute("class") == Some("messageText"))
                .collect::<Vec<_>>();
            assert_eq!(labels.len(), 5);
            assert_eq!(labels.len(), parity_labels.len());
            for (label, parity_label) in labels.into_iter().zip(parity_labels) {
                assert_eq!(label.text(), parity_label.text());
                for attr in ["x", "y", "dominant-baseline"] {
                    assert_eq!(label.attribute(attr), parity_label.attribute(attr));
                }
                assert_eq!(
                    inherited_attr(label, "text-anchor"),
                    inherited_attr(parity_label, "text-anchor")
                );
                assert_eq!(parity_label.attribute("dy"), Some("1em"));
                assert_eq!(
                    label.attribute("dy"),
                    inherited_attr(label, "font-size").and_then(|size| size.strip_suffix("px")),
                );
            }
        }
    }
}
