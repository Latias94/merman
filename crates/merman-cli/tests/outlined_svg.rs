#![cfg(feature = "outlined-svg")]

mod support;

use std::time::Duration;
use support::{run_before_stdin_close_in_dir, run_with_stdin};

#[cfg(all(feature = "diagram-er", feature = "layout-dagre"))]
const ISSUE_521_ER: &str = include_str!("../../merman-render/tests/fixtures/issue_521_er.mmd");

#[cfg(all(feature = "diagram-er", feature = "layout-dagre", feature = "png"))]
fn top_left_rgba_from_outlined_svg(svg: &str) -> [u8; 4] {
    let output = run_with_stdin(
        &[
            "render",
            "-",
            "--input-kind",
            "svg",
            "-f",
            "png",
            "--font-system",
            "off",
        ],
        svg,
    );
    assert!(
        output.status.success(),
        "rasterizing outlined SVG failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&output.stdout));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().expect("valid PNG header");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("PNG buffer size")];
    let info = reader.next_frame(&mut buf).expect("PNG frame");
    assert_eq!(info.color_type, png::ColorType::Rgba);
    [buf[0], buf[1], buf[2], buf[3]]
}

#[cfg(all(feature = "diagram-er", feature = "layout-dagre"))]
#[test]
fn cli_outlined_er_preserves_matte_and_uses_native_fonts() {
    let font = support::repo_root().join("crates/merman-export/assets/fonts/Cousine-Regular.ttf");
    let output = run_with_stdin(
        &[
            "render",
            "-",
            "-f",
            "svg",
            "--svg-outlines",
            "--svg-pipeline",
            "resvg-safe",
            "--svg-id",
            "inventory",
            "--background",
            "#123456",
            "--font-file",
            font.to_str().unwrap(),
            "--font-system",
            "off",
        ],
        ISSUE_521_ER,
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("native measurement faces: Cousine-Regular"),
        "{stderr}"
    );
    let svg = String::from_utf8(output.stdout).unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document.root_element();
    assert_eq!(root.attribute("id"), Some("inventory"));
    assert!(root.attribute("viewBox").unwrap().starts_with("0 0 "));
    assert!(
        !root.children().any(|node| {
            node.has_tag_name("rect")
                && node.attribute("width") == Some("100%")
                && node.attribute("height") == Some("100%")
        }),
        "explicit --background should come from the root SVG canvas once without an extra matte rect"
    );
    let first_painted = root
        .descendants()
        .find(|node| {
            (node.has_tag_name("path") || node.has_tag_name("rect"))
                && !node
                    .ancestors()
                    .any(|ancestor| ancestor.has_tag_name("defs"))
        })
        .expect("outlined SVG must contain painted geometry");
    assert_eq!(
        first_painted.attribute("fill"),
        Some("#123456"),
        "root canvas backdrop should be painted first with #123456"
    );
    #[cfg(feature = "png")]
    assert_eq!(
        top_left_rgba_from_outlined_svg(&svg),
        [0x12, 0x34, 0x56, 0xff],
        "explicit --background must be visible in the final outlined SVG"
    );
    assert!(!svg.contains("<foreignObject") && !svg.contains("<text"));
}

#[cfg(all(feature = "diagram-er", feature = "layout-dagre"))]
#[test]
fn cli_outlined_studio_theme_honors_transparent_and_opaque_background_overrides() {
    let font = support::repo_root().join("crates/merman-export/assets/fonts/Cousine-Regular.ttf");

    let transparent_output = run_with_stdin(
        &[
            "render",
            "-",
            "-f",
            "svg",
            "--svg-outlines",
            "--theme",
            "studio",
            "--background",
            "transparent",
            "--font-file",
            font.to_str().unwrap(),
            "--font-system",
            "off",
        ],
        ISSUE_521_ER,
    );
    assert!(
        transparent_output.status.success(),
        "{}",
        String::from_utf8_lossy(&transparent_output.stderr)
    );
    let transparent_svg = String::from_utf8(transparent_output.stdout).unwrap();
    let _ = roxmltree::Document::parse(&transparent_svg).unwrap();
    #[cfg(feature = "png")]
    assert_eq!(
        top_left_rgba_from_outlined_svg(&transparent_svg),
        [0, 0, 0, 0],
        "transparent --background must override the Studio theme canvas"
    );

    let opaque_output = run_with_stdin(
        &[
            "render",
            "-",
            "-f",
            "svg",
            "--svg-outlines",
            "--theme",
            "studio",
            "--background",
            "#123456",
            "--font-file",
            font.to_str().unwrap(),
            "--font-system",
            "off",
        ],
        ISSUE_521_ER,
    );
    assert!(
        opaque_output.status.success(),
        "{}",
        String::from_utf8_lossy(&opaque_output.stderr)
    );
    let opaque_svg = String::from_utf8(opaque_output.stdout).unwrap();
    let opaque_doc = roxmltree::Document::parse(&opaque_svg).unwrap();
    let opaque_root = opaque_doc.root_element();
    assert!(
        !opaque_root.children().any(|node| {
            node.has_tag_name("rect")
                && node.attribute("width") == Some("100%")
                && node.attribute("height") == Some("100%")
        }),
        "explicit --background with --theme studio should not emit a duplicate matte rect"
    );
    let first_studio_painted = opaque_root
        .descendants()
        .find(|node| {
            (node.has_tag_name("path") || node.has_tag_name("rect"))
                && !node
                    .ancestors()
                    .any(|ancestor| ancestor.has_tag_name("defs"))
        })
        .expect("outlined Studio SVG must contain painted geometry");
    assert_eq!(
        first_studio_painted.attribute("fill"),
        Some("#123456"),
        "explicit --background must replace the Studio canvas paint"
    );
    #[cfg(feature = "png")]
    assert_eq!(
        top_left_rgba_from_outlined_svg(&opaque_svg),
        [0x12, 0x34, 0x56, 0xff],
        "explicit --background must override the Studio theme canvas visibly"
    );
}

#[test]
fn cli_rejects_incompatible_outlined_svg_options() {
    for pipeline in ["parity", "readable", "static"] {
        let output = run_with_stdin(
            &["render", "-", "--svg-outlines", "--svg-pipeline", pipeline],
            "",
        );
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("--svg-outlines requires --svg-pipeline resvg-safe")
        );
    }
    let formats: &[&str] = &[
        #[cfg(feature = "png")]
        "png",
        #[cfg(feature = "jpeg")]
        "jpg",
        #[cfg(feature = "pdf")]
        "pdf",
    ];
    for format in formats {
        let output = run_with_stdin(&["render", "-", "--svg-outlines", "-f", format], "");
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("--svg-outlines requires --format svg")
        );
    }

    for (args, expected) in [
        (
            &[
                "render",
                "-",
                "--svg-outlines",
                "--font-measurement",
                "deterministic",
                "--font-system",
                "off",
            ][..],
            "--svg-outlines requires shared native text measurement",
        ),
        (
            &[
                "render",
                "-",
                "--svg-outlines",
                "--font-measurement",
                "deterministic",
            ][..],
            "--svg-outlines requires shared native text measurement",
        ),
        (
            &["render", "-", "--svg-outlines", "--font-system", "off"][..],
            "--svg-outlines with --font-system off requires explicit fonts",
        ),
    ] {
        let output = run_before_stdin_close_in_dir(args, None, Duration::from_secs(5));
        assert!(
            !output.status.success(),
            "expected {args:?} to fail before reading input"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "expected stderr for {args:?} to contain `{expected}`, got:\n{stderr}"
        );
    }
}

#[test]
fn cli_capabilities_reports_outlined_svg_support() {
    let output = run_with_stdin(&["capabilities", "--json"], "");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["outlined_svg"], serde_json::Value::Bool(true));
}
