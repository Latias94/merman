use super::support::repo_root;
use assert_cmd::prelude::*;
use std::fs;
use std::process::Command;

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u16, u16)> {
    let mut offset = 2;
    while offset + 4 <= bytes.len() {
        if bytes[offset] != 0xff {
            offset += 1;
            continue;
        }
        let marker = bytes[offset + 1];
        offset += 2;
        if matches!(marker, 0xd8 | 0xd9) {
            continue;
        }
        let length = usize::from(u16::from_be_bytes([
            *bytes.get(offset)?,
            *bytes.get(offset + 1)?,
        ]));
        if length < 2 || offset.checked_add(length)? > bytes.len() {
            return None;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            let height = u16::from_be_bytes([*bytes.get(offset + 3)?, *bytes.get(offset + 4)?]);
            let width = u16::from_be_bytes([*bytes.get(offset + 5)?, *bytes.get(offset + 6)?]);
            return Some((width, height));
        }
        offset += length;
    }
    None
}

#[test]
fn cli_renders_jpg_smoke() {
    let root = repo_root();
    let fixture = root.join("fixtures").join("flowchart").join("basic.mmd");
    assert!(fixture.exists(), "fixture missing: {}", fixture.display());

    let tmp = tempfile::tempdir().expect("tempdir");
    let out = tmp.path().join("out.jpg");

    let exe = assert_cmd::cargo_bin!("merman-cli");
    Command::new(exe)
        .current_dir(&root)
        .args([
            "render",
            "--format",
            "jpg",
            "--output",
            out.to_string_lossy().as_ref(),
            fixture.to_string_lossy().as_ref(),
        ])
        .assert()
        .success();

    let bytes = fs::read(&out).expect("read jpg");
    assert!(
        bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "output is not a JPG"
    );
    assert!(bytes.ends_with(&[0xFF, 0xD9]), "output is not a JPG");
}

#[test]
fn cli_renders_jpg_with_default_out_path_for_file_input() {
    let root = repo_root();
    let fixture = root.join("fixtures").join("flowchart").join("basic.mmd");
    assert!(fixture.exists(), "fixture missing: {}", fixture.display());

    let tmp = tempfile::tempdir().expect("tempdir");
    let tmp_fixture = tmp.path().join("basic.mmd");
    fs::copy(&fixture, &tmp_fixture).expect("copy fixture");

    let expected_out = tmp_fixture.with_extension("jpg");

    let exe = assert_cmd::cargo_bin!("merman-cli");
    Command::new(exe)
        .current_dir(&root)
        .args([
            "render",
            "--format",
            "jpg",
            tmp_fixture.to_string_lossy().as_ref(),
        ])
        .assert()
        .success();

    let bytes = fs::read(&expected_out).expect("read jpg");
    assert!(
        bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "output is not a JPG"
    );
    assert!(bytes.ends_with(&[0xFF, 0xD9]), "output is not a JPG");
}

#[test]
fn cli_applies_jpeg_pixel_limits_before_encoding() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let input = tmp.path().join("input.svg");
    let out = tmp.path().join("out.jpg");
    fs::write(
        &input,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><rect width="200" height="100"/></svg>"#,
    )
    .expect("write SVG");

    let exe = assert_cmd::cargo_bin!("merman-cli");
    Command::new(exe)
        .args([
            "render",
            "--format",
            "jpg",
            "--raster-max-width",
            "20",
            "--output",
            out.to_string_lossy().as_ref(),
            input.to_string_lossy().as_ref(),
        ])
        .assert()
        .success();

    let bytes = fs::read(&out).expect("read JPEG");
    assert_eq!(jpeg_dimensions(&bytes), Some((20, 10)));
}

#[test]
fn jpeg_rejects_transparency_before_reading_stdin() {
    for background in ["transparent", "#ffffff80"] {
        let output = super::support::run_before_stdin_close_in_dir(
            &["render", "-", "--format", "jpg", "--background", background],
            None,
            std::time::Duration::from_secs(5),
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(output.stdout.is_empty());
        assert!(stderr.contains("JPEG does not support transparent backgrounds; use --format png or an opaque --background color (e.g. white)"), "{stderr}");
        assert!(!stderr.contains("matte"), "{stderr}");
    }
}

#[test]
fn jpeg_quality_controls_the_encoder_and_rejects_out_of_range_values() {
    use super::support::run_with_stdin;

    let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40"><circle cx="25" cy="20" r="19" fill="#33ccaa"/></svg>"##;
    let convert = |extra: &[&str]| {
        let mut args = vec!["render", "-", "--input-kind=svg", "--format=jpg"];
        args.extend_from_slice(extra);
        run_with_stdin(&args, source)
    };
    let default = convert(&[]);
    let low = convert(&["--jpeg-quality", "1"]);
    let normal = convert(&["--jpeg-quality", "90"]);
    for output in [&default, &low, &normal] {
        assert!(output.status.success(), "{output:?}");
        assert_eq!(jpeg_dimensions(&output.stdout), Some((60, 40)));
    }
    assert_eq!(default.stdout, normal.stdout);
    assert_ne!(default.stdout, low.stdout);
    for value in ["0", "101"] {
        let output = convert(&["--jpeg-quality", value]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--jpeg-quality"));
    }
}
