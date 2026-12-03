mod support;

use assert_cmd::cargo::cargo_bin;
use serde_json::Value;
use std::fs;
#[cfg(feature = "network-icons")]
use std::io::{ErrorKind, Read, Write};
#[cfg(feature = "network-icons")]
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};
#[cfg(feature = "network-icons")]
use std::thread;
#[cfg(feature = "network-icons")]
use std::time::{Duration, Instant};
use support::{exit_code, run_with_stdin, run_with_stdin_bytes, run_with_stdin_in_dir};

const SOURCE: &str = "flowchart LR\nA-->B\n";

#[cfg(not(feature = "network-icons"))]
#[test]
fn remote_icon_diagnostics_suggest_installation_or_the_matching_local_flag() {
    for (mut args, source) in [
        (vec!["render", "-"], "--icon-pack-source"),
        (
            vec!["mmdc", "-i", "-", "-o", "-"],
            "--iconPacksNamesAndUrls",
        ),
    ] {
        args.extend([source, "test#https://example.invalid/icons.json"]);
        let output = run_with_stdin(&args, SOURCE);
        let stderr = utf8(&output.stderr);
        assert_eq!(exit_code(output.status), 2, "{stderr}");
        assert!(
            stderr.contains("cargo install merman-cli --locked --features network-icons"),
            "{stderr}"
        );
        assert!(stderr.contains("prebuilt release"), "{stderr}");
        assert!(
            stderr.contains(&format!("{source} prefix#icons.json")),
            "{stderr}"
        );
    }
}

#[test]
fn primary_stdin_accepts_exact_source_limit_and_rejects_one_more_byte() {
    let limit = SOURCE.len().to_string();
    let exact = run_with_stdin(
        &[
            "parse",
            "-",
            "--resource-limit",
            &format!("max_source_bytes={limit}"),
        ],
        SOURCE,
    );
    assert!(exact.status.success(), "stderr: {:?}", exact.stderr);

    let oversized_source = format!("{SOURCE}\n");
    let oversized = run_with_stdin(
        &[
            "parse",
            "-",
            "--resource-limit",
            &format!("max_source_bytes={limit}"),
        ],
        &oversized_source,
    );
    assert_eq!(exit_code(oversized.status), 1);
    assert!(oversized.stdout.is_empty());
    let stderr = utf8(&oversized.stderr);
    assert!(
        stderr.contains(&format!("at least {} bytes", SOURCE.len() + 1)),
        "{stderr}"
    );
    assert!(stderr.contains("full input size is unknown"), "{stderr}");
    assert!(
        stderr.contains("replacing any existing max_source_bytes"),
        "{stderr}"
    );
    let (_, hint) = stderr
        .split_once("`--resource-limit ")
        .expect("retry option");
    let (retry, _) = hint.split_once('`').expect("end of retry option");
    let retried = run_with_stdin(
        &["parse", "-", "--resource-limit", retry],
        &oversized_source,
    );
    assert!(retried.status.success(), "{}", utf8(&retried.stderr));
}

#[test]
fn primary_file_length_hint_rejects_before_reading_content() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let input = tmp.path().join("diagram.mmd");
    fs::write(&input, SOURCE).expect("write source");
    let retry_option = format!("`--resource-limit max_source_bytes={}`", SOURCE.len());

    for command in ["parse", "detect", "render"] {
        let output = Command::new(cargo_bin!("merman-cli"))
            .arg(command)
            .arg(&input)
            .args(["--resource-limit", "max_source_bytes=4"])
            .output()
            .expect("run cli");

        assert_eq!(exit_code(output.status), 1, "{command}");
        assert!(output.stdout.is_empty(), "{command}");
        let stderr = utf8(&output.stderr);
        assert!(
            stderr.contains(&format!("is {} bytes", SOURCE.len())),
            "{stderr}"
        );
        assert!(stderr.contains(&retry_option), "{stderr}");
        assert!(!stderr.contains("at least"), "{stderr}");
    }
}

#[test]
fn invalid_utf8_primary_input_is_a_content_failure() {
    let output = run_with_stdin_bytes(&["parse", "-"], &[b'f', 0xff, b'o']);

    assert_eq!(exit_code(output.status), 1);
    assert!(output.stdout.is_empty());
    let stderr = utf8(&output.stderr);
    assert!(stderr.contains("valid UTF-8"), "{stderr}");
    assert!(stderr.contains("offset 1"), "{stderr}");
}

#[test]
fn lint_json_projects_streaming_source_overflow_as_a_resource_diagnostic() {
    let output = run_with_stdin(
        &[
            "lint",
            "-",
            "--format",
            "json",
            "--resource-limit",
            "max_source_bytes=4",
        ],
        SOURCE,
    );

    assert_eq!(exit_code(output.status), 1);
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let payload: Value = serde_json::from_slice(&output.stdout).expect("lint JSON");
    let diagnostic = &payload["diagnostics"][0];
    assert_eq!(diagnostic["id"], "merman.resource.source_bytes_exceeded");
    assert_eq!(diagnostic["category"], "resource");
    assert_eq!(diagnostic["code_name"], "MERMAN_RESOURCE_LIMIT_EXCEEDED");
    let message = diagnostic["message"].as_str().expect("diagnostic message");
    assert!(message.contains("at least 5 bytes"), "{message}");
    assert_eq!(payload["valid"], false);

    let text = run_with_stdin(
        &["lint", "-", "--resource-limit", "max_source_bytes=4"],
        SOURCE,
    );
    assert_eq!(exit_code(text.status), 1);
    assert!(text.stderr.is_empty());
    assert!(utf8(&text.stdout).contains(message));
}

#[test]
fn configuration_file_is_bounded_at_acquisition() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config = tmp.path().join("config.json");
    fs::write(&config, "{}").expect("write exact config");

    let exact = run_with_stdin(
        &[
            "parse",
            "-",
            "--config-file",
            config.to_str().expect("UTF-8 temp path"),
            "--resource-limit",
            "max_config_bytes=2",
        ],
        SOURCE,
    );
    assert!(exact.status.success(), "stderr: {:?}", exact.stderr);

    fs::write(&config, "{ }\n").expect("write oversized config");
    let oversized = run_with_stdin(
        &[
            "parse",
            "-",
            "--config-file",
            config.to_str().expect("UTF-8 temp path"),
            "--resource-limit",
            "max_config_bytes=3",
        ],
        SOURCE,
    );
    assert_eq!(exit_code(oversized.status), 2);
    assert!(oversized.stdout.is_empty());
    let stderr = utf8(&oversized.stderr);
    assert!(stderr.contains("configuration file"), "{stderr}");
    assert!(stderr.contains("3-byte limit"), "{stderr}");
}

#[test]
fn css_and_puppeteer_files_use_their_owned_limits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let css = tmp.path().join("style.css");
    fs::write(&css, "a{}").expect("write CSS");
    #[allow(unused_mut)]
    let mut css_args = vec![
        "render",
        "-",
        "--output",
        "-",
        "--css-file",
        css.to_str().expect("UTF-8 temp path"),
        "--resource-limit",
        "max_css_bytes=3",
    ];
    #[cfg(feature = "native-fonts")]
    css_args.extend(["--font-measurement", "deterministic"]);
    let css_exact = run_with_stdin(&css_args, SOURCE);
    assert!(css_exact.status.success(), "stderr: {:?}", css_exact.stderr);

    fs::write(&css, "a{ }").expect("write oversized CSS");
    let css_oversized = run_with_stdin(&css_args, SOURCE);
    assert_eq!(exit_code(css_oversized.status), 2);
    let stderr = utf8(&css_oversized.stderr);
    assert!(stderr.contains("CSS file"), "{stderr}");
    assert!(
        stderr.contains("--resource-limit max_css_bytes=4"),
        "{stderr}"
    );

    let puppeteer = tmp.path().join("puppeteer.json");
    fs::write(&puppeteer, "{}").expect("write Puppeteer config");
    let puppeteer_exact = run_with_stdin(
        &[
            "mmdc",
            "-i",
            "-",
            "-o",
            "-",
            "--puppeteerConfigFile",
            puppeteer.to_str().expect("UTF-8 temp path"),
            "--resource-limit",
            "max_puppeteer_config_bytes=2",
        ],
        SOURCE,
    );
    assert!(
        puppeteer_exact.status.success(),
        "stderr: {:?}",
        puppeteer_exact.stderr
    );

    fs::write(&puppeteer, "{ }\n").expect("write oversized Puppeteer config");
    let puppeteer_oversized = run_with_stdin(
        &[
            "mmdc",
            "-i",
            "-",
            "-o",
            "-",
            "--puppeteerConfigFile",
            puppeteer.to_str().expect("UTF-8 temp path"),
            "--resource-limit",
            "max_puppeteer_config_bytes=3",
        ],
        SOURCE,
    );
    assert_eq!(exit_code(puppeteer_oversized.status), 2);
    let stderr = utf8(&puppeteer_oversized.stderr);
    assert!(stderr.contains("Puppeteer configuration file"), "{stderr}");
    assert!(
        stderr.contains("--resource-limit max_puppeteer_config_bytes=4"),
        "{stderr}"
    );
}

#[test]
fn local_icon_bodies_enforce_individual_and_aggregate_limits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let first_body = icon_body("first");
    let second_body = icon_body("second");
    let first = tmp.path().join("first.json");
    let second = tmp.path().join("second.json");
    fs::write(&first, &first_body).expect("write first icon pack");
    fs::write(&second, &second_body).expect("write second icon pack");

    let exact_limit = format!("max_local_icon_body_bytes={}", first_body.len());
    let exact_aggregate = format!("max_aggregate_icon_bytes={}", first_body.len());
    let exact_source = format!("first#{}", first.display());
    let exact = run_with_stdin(
        &[
            "render",
            "-",
            "--output",
            "-",
            "--icon-pack-source",
            &exact_source,
            "--resource-limit",
            &exact_limit,
            "--resource-limit",
            &exact_aggregate,
        ],
        SOURCE,
    );
    assert!(exact.status.success(), "stderr: {:?}", exact.stderr);

    let individual_limit = format!("max_local_icon_body_bytes={}", first_body.len() - 1);
    let individual = run_with_stdin(
        &[
            "render",
            "-",
            "--output",
            "-",
            "--icon-pack-source",
            &exact_source,
            "--resource-limit",
            &individual_limit,
        ],
        SOURCE,
    );
    assert_eq!(exit_code(individual.status), 2);
    assert!(utf8(&individual.stderr).contains("max_local_icon_body_bytes"));

    let combined = first_body.len() + second_body.len();
    let second_source = format!("second#{}", second.display());
    let aggregate_limit = format!("max_aggregate_icon_bytes={}", combined - 1);
    let aggregate = run_with_stdin(
        &[
            "render",
            "-",
            "--output",
            "-",
            "--icon-pack-source",
            &exact_source,
            "--icon-pack-source",
            &second_source,
            "--resource-limit",
            &aggregate_limit,
        ],
        SOURCE,
    );
    assert_eq!(exit_code(aggregate.status), 2);
    let stderr = utf8(&aggregate.stderr);
    assert!(stderr.contains("max_aggregate_icon_bytes"), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "--resource-limit max_aggregate_icon_bytes={combined}"
        )),
        "{stderr}"
    );
    let retry = run_with_stdin(
        &[
            "render",
            "-",
            "--output",
            "-",
            "--icon-pack-source",
            &exact_source,
            "--icon-pack-source",
            &second_source,
            "--resource-limit",
            &format!("max_aggregate_icon_bytes={combined}"),
        ],
        SOURCE,
    );
    assert!(retry.status.success(), "{retry:?}");
}

#[test]
fn bare_local_icon_pack_uses_its_embedded_prefix() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let icon_path = tmp.path().join("@host-icons.json");
    fs::write(
        &icon_path,
        r#"{"prefix":"embedded","icons":{"cloud":{"body":"<path data-bare-pack=\"yes\"/>"}}}"#,
    )
    .expect("write bare local icon pack");

    let output = run_with_stdin_in_dir(
        &[
            "render",
            "-",
            "--output",
            "-",
            "--icon-pack",
            "./@host-icons.json",
        ],
        "flowchart TD\nA@{ icon: \"embedded:cloud\", label: \"Cloud\" }\n",
        Some(tmp.path()),
    );

    assert!(output.status.success(), "stderr: {}", utf8(&output.stderr));
    assert!(
        utf8(&output.stdout).contains("data-bare-pack=\"yes\""),
        "the renderer must resolve the JSON prefix instead of deriving one from the filename"
    );
}

#[test]
fn icon_count_is_rejected_before_opening_sources() {
    let output = run_with_stdin(
        &[
            "render",
            "missing.mmd",
            "--icon-pack-source",
            "one#missing-one.json",
            "--icon-pack-source",
            "two#missing-two.json",
            "--resource-limit",
            "max_icon_packs=1",
        ],
        "",
    );

    assert_eq!(exit_code(output.status), 2);
    let stderr = utf8(&output.stderr);
    assert!(stderr.contains("max_icon_packs"), "{stderr}");
    assert!(!stderr.contains("missing.mmd"), "{stderr}");
    assert!(!stderr.contains("missing-one.json"), "{stderr}");
}

#[cfg(feature = "network-icons")]
#[test]
fn network_authorization_is_two_stage_and_diagnostics_are_sanitized() {
    let private_url = "private#http://127.0.0.1:9/secret/path?token=do-not-print";
    let denied = run_with_stdin(
        &[
            "render",
            "-",
            "--output",
            "-",
            "--icon-pack-source",
            private_url,
            "--allow-network",
        ],
        SOURCE,
    );
    assert_eq!(exit_code(denied.status), 2);
    let denied_stderr = utf8(&denied.stderr);
    assert!(denied_stderr.contains("private network authorization"));
    assert!(!denied_stderr.contains("secret/path"), "{denied_stderr}");
    assert!(!denied_stderr.contains("do-not-print"), "{denied_stderr}");

    let credentials = "private#http://user:password@127.0.0.1:9/secret/path?token=do-not-print";
    let credential_error = run_with_stdin(
        &[
            "render",
            "-",
            "--output",
            "-",
            "--icon-pack-source",
            credentials,
            "--allow-network",
            "--allow-private-network",
        ],
        SOURCE,
    );
    assert_eq!(exit_code(credential_error.status), 2);
    let credential_stderr = utf8(&credential_error.stderr);
    assert!(credential_stderr.contains("credentials are not allowed"));
    for secret in ["user", "password", "secret/path", "do-not-print"] {
        assert!(!credential_stderr.contains(secret), "{credential_stderr}");
    }
}

#[cfg(feature = "network-icons")]
#[test]
fn remote_icon_body_stream_stops_at_limit_plus_one() {
    let body = icon_body("remote");
    let (url, server) = serve_body_once(body.as_bytes(), HttpBodyFraming::Chunked);
    let source = format!("remote#{url}/secret-path?token=do-not-print");
    let limit = format!("max_remote_icon_body_bytes={}", body.len() - 1);
    #[allow(unused_mut)]
    let mut args = vec![
        "render",
        "-",
        "--output",
        "-",
        "--icon-pack-source",
        &source,
        "--allow-network",
        "--allow-private-network",
        "--resource-limit",
        &limit,
    ];
    // Network-resource fixtures measure HTTP admission, without unrelated host discovery.
    #[cfg(feature = "native-fonts")]
    args.extend(["--font-measurement", "deterministic"]);
    let output = run_with_stdin(&args, SOURCE);
    join_fixture(server);

    assert_eq!(exit_code(output.status), 2);
    let stderr = utf8(&output.stderr);
    assert!(stderr.contains("body limit"), "{stderr}");
    assert!(!stderr.contains("secret-path"), "{stderr}");
    assert!(!stderr.contains("do-not-print"), "{stderr}");
}

#[cfg(feature = "network-icons")]
#[test]
fn remote_icon_json_errors_do_not_echo_url_secrets() {
    let (url, server) = serve_body_once(b"not valid icon JSON", HttpBodyFraming::ContentLength);
    let source = format!("remote#{url}/secret-path?token=do-not-print#fragment-do-not-print");
    #[allow(unused_mut)]
    let mut args = vec![
        "render",
        "-",
        "--output",
        "-",
        "--icon-pack-source",
        &source,
        "--allow-network",
        "--allow-private-network",
    ];
    // Network-resource fixtures measure HTTP admission, without unrelated host discovery.
    #[cfg(feature = "native-fonts")]
    args.extend(["--font-measurement", "deterministic"]);
    let output = run_with_stdin(&args, SOURCE);
    join_fixture(server);

    assert_eq!(exit_code(output.status), 2);
    let stderr = utf8(&output.stderr);
    assert!(stderr.contains("Invalid icon pack JSON"), "{stderr}");
    for secret in ["secret-path", "do-not-print", "fragment-do-not-print"] {
        assert!(!stderr.contains(secret), "{stderr}");
    }
}

#[test]
fn malformed_named_remote_source_does_not_echo_the_argument() {
    let secret = "https://user:password@example.invalid/secret?token=hidden#fragment";
    let output = run_with_stdin(
        &["render", "-", "--output", "-", "--icon-pack-source", secret],
        SOURCE,
    );

    assert_eq!(exit_code(output.status), 2);
    let stderr = utf8(&output.stderr);
    for secret in ["user", "password", "secret", "hidden", "fragment"] {
        assert!(!stderr.contains(secret), "{stderr}");
    }
}

#[test]
fn markdown_chart_staging_and_scheduler_budgets_reject_workloads() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let markdown = tmp.path().join("input.md");
    fs::write(
        &markdown,
        "```mermaid\nflowchart LR\nA-->B\n```\n\n```mermaid\nflowchart LR\nB-->C\n```\n",
    )
    .expect("write Markdown");

    let chart_output = run_command_in(
        tmp.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "chart-out",
            "--resource-limit",
            "max_markdown_charts=1",
        ],
    );
    assert_eq!(exit_code(chart_output.status), 1);
    assert!(utf8(&chart_output.stderr).contains("max_markdown_charts"));

    fs::write(&markdown, "```mermaid\nflowchart LR\nA-->B\n```\n")
        .expect("write single chart Markdown");
    let staged_output = run_command_in(
        tmp.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "staged-out",
            "--resource-limit",
            "max_staged_bytes=1",
        ],
    );
    assert_eq!(exit_code(staged_output.status), 1);
    assert!(utf8(&staged_output.stderr).contains("max_staged_bytes"));
    assert!(!tmp.path().join("staged-out/input-1.svg").exists());

    let raster_output = run_with_stdin_in_dir(
        &[
            "render",
            "-",
            "--format",
            "png",
            "--output",
            "out.png",
            "--resource-limit",
            "max_scheduling_weight_bytes=1",
        ],
        SOURCE,
        Some(tmp.path()),
    );
    assert_eq!(exit_code(raster_output.status), 1);
    assert!(utf8(&raster_output.stderr).contains("max_scheduling_weight_bytes"));
    assert!(!tmp.path().join("out.png").exists());
}

#[test]
fn jobs_and_resource_override_errors_precede_input_acquisition() {
    for args in [
        [
            "batch",
            "missing.md",
            "--jobs",
            "3",
            "--resource-limit",
            "max_jobs=2",
        ]
        .as_slice(),
        [
            "parse",
            "missing.mmd",
            "--resource-limit",
            "max_source_bytes=4",
            "--resource-limit",
            "max_source_bytes=5",
        ]
        .as_slice(),
        [
            "parse",
            "missing.mmd",
            "--resource-limit",
            "unknown_limit=1",
        ]
        .as_slice(),
    ] {
        let output = run_with_stdin(args, "");
        assert_eq!(exit_code(output.status), 2, "args: {args:?}");
        assert!(output.stdout.is_empty());
        let stderr = utf8(&output.stderr);
        assert!(!stderr.contains("doesn't exist"), "{stderr}");
    }
}

#[test]
fn superseded_resource_flags_are_rejected() {
    let output = run_with_stdin(&["parse", "-", "--max-source-bytes", "4"], SOURCE);
    assert_eq!(exit_code(output.status), 2, "flag: --max-source-bytes");
    let stderr = utf8(&output.stderr);
    assert!(stderr.contains("--max-source-bytes"), "{stderr}");
    assert!(
        stderr.contains("--resource-limit max_source_bytes=BYTES"),
        "{stderr}"
    );

    for flag in [
        "--encoding-parallel-budget-mib",
        "--encoding-memory-budget-mib",
    ] {
        let output = run_with_stdin(&["parse", "-", flag, "4"], SOURCE);
        assert_eq!(exit_code(output.status), 2, "parse flag: {flag}");
        let stderr = utf8(&output.stderr);
        assert!(stderr.contains(flag), "{stderr}");
        assert!(stderr.contains("raster/PDF rendering commands"), "{stderr}");
        assert!(!stderr.contains("--resource-limit"), "{stderr}");

        let output = run_with_stdin(&["render", "-", flag, "4"], SOURCE);
        assert_eq!(exit_code(output.status), 2, "render flag: {flag}");
        let stderr = utf8(&output.stderr);
        assert!(stderr.contains(flag), "{stderr}");
        assert!(
            stderr.contains("--resource-limit max_scheduling_weight_bytes=BYTES"),
            "{stderr}"
        );
    }
}

fn icon_body(prefix: &str) -> String {
    format!(r#"{{"prefix":"{prefix}","icons":{{"cloud":{{"body":"<path/>"}}}}}}"#)
}

#[cfg(feature = "network-icons")]
#[derive(Clone, Copy)]
enum HttpBodyFraming {
    ContentLength,
    Chunked,
}

#[cfg(feature = "network-icons")]
fn serve_body_once(
    body: &[u8],
    framing: HttpBodyFraming,
) -> (String, thread::JoinHandle<Result<(), String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind HTTP fixture");
    let address = listener.local_addr().expect("fixture address");
    let body = body.to_vec();
    listener
        .set_nonblocking(true)
        .expect("make HTTP fixture listener nonblocking");
    let server = thread::spawn(move || -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err("timed out waiting for HTTP fixture request".to_owned());
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(format!("accept HTTP fixture request: {error}")),
            }
        };
        stream
            .set_nonblocking(false)
            .map_err(|error| format!("make HTTP fixture stream blocking: {error}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|error| format!("set HTTP fixture timeout: {error}"))?;
        let mut request = [0_u8; 2048];
        stream
            .read(&mut request)
            .map_err(|error| format!("read HTTP fixture request: {error}"))?;
        let response = match framing {
            HttpBodyFraming::ContentLength => format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                String::from_utf8_lossy(&body)
            ),
            HttpBodyFraming::Chunked => format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:X}\r\n{}\r\n0\r\n\r\n",
                body.len(),
                String::from_utf8_lossy(&body)
            ),
        };
        match stream.write_all(response.as_bytes()) {
            Ok(()) => Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(format!("write HTTP fixture response: {error}")),
        }
    });
    (format!("http://{address}"), server)
}

#[cfg(feature = "network-icons")]
fn join_fixture(server: thread::JoinHandle<Result<(), String>>) {
    server
        .join()
        .expect("HTTP fixture thread")
        .expect("HTTP fixture completion");
}

fn run_command_in(directory: &Path, args: &[&str]) -> Output {
    Command::new(cargo_bin!("merman-cli"))
        .current_dir(directory)
        .args(args)
        .output()
        .expect("run cli")
}

fn utf8(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8 process output")
}
