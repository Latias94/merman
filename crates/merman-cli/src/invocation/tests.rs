use super::*;
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::cli::RenderFormat;
#[cfg(feature = "ascii")]
use crate::cli::TextOutputCliArgs;
use clap::Parser;
#[cfg(any(feature = "svg", feature = "ascii"))]
use std::ffi::OsStr;

fn facts(stdin_is_terminal: bool) -> InvocationFacts {
    InvocationFacts {
        cwd: Some(PathBuf::from(".")),
        stdin_is_terminal,
        #[cfg(any(feature = "svg", feature = "ascii"))]
        stdout_is_terminal: false,
        #[cfg(any(feature = "svg", feature = "ascii"))]
        color: ColorEnvironment::default(),
    }
}

#[cfg(feature = "svg")]
#[test]
fn theme_check_infers_stdin_only_for_a_pipe() {
    let implicit = || Cli::try_parse_from(["merman-cli", "theme", "check"]).unwrap();
    assert!(matches!(
        resolve(implicit(), &facts(true)),
        Err(CliError::MissingInput {
            command: "theme check"
        })
    ));
    let explicit = Cli::try_parse_from(["merman-cli", "theme", "check", "-"]).unwrap();
    for (cli, input_facts) in [(implicit(), facts(false)), (explicit, facts(true))] {
        assert!(matches!(
            resolve(cli, &input_facts),
            Ok(ResolvedInvocation::ThemeCheck(check))
                if matches!(check.input, ResolvedInput::Stdin)
        ));
    }
}

#[cfg(all(any(unix, windows), any(feature = "svg", feature = "ascii")))]
fn non_unicode_path(prefix: &str) -> PathBuf {
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.push(0xff);
        std::ffi::OsString::from_vec(bytes)
    };
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        let units: Vec<_> = prefix.encode_utf16().chain([0xd800]).collect();
        std::ffi::OsString::from_wide(&units)
    };
    PathBuf::from(name)
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn native_appearance_requires_a_native_theme() {
    for (command, input) in [
        ("render", "missing.mmd"),
        #[cfg(feature = "markdown")]
        ("batch", "missing.md"),
    ] {
        let resolve_options = |options: &[&str]| {
            let cli = Cli::try_parse_from(
                ["merman-cli", command, input]
                    .into_iter()
                    .chain(options.iter().copied()),
            )
            .expect("parse native theme options");
            resolve(cli, &facts(true))
        };
        for options in [
            ["--appearance", "dark"].as_slice(),
            ["--theme", "default", "--appearance", "dark"].as_slice(),
        ] {
            let result = resolve_options(options);
            assert!(
                matches!(&result, Err(CliError::InvalidInput(message)) if message.contains("--appearance requires --theme")),
                "{command} {options:?}: {result:?}"
            );
        }
        for options in [
            [].as_slice(),
            ["--theme", "default"].as_slice(),
            ["--theme", "studio", "--appearance", "dark"].as_slice(),
            ["--theme", "theme.json", "--appearance", "dark"].as_slice(),
            ["--theme", "-", "--appearance", "dark"].as_slice(),
        ] {
            let result = resolve_options(options);
            assert!(result.is_ok(), "{command} {options:?}: {result:?}");
        }
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn native_theme_paths_use_the_invocation_directory_and_remain_protected() {
    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path();
    std::fs::create_dir(cwd.join("themes")).unwrap();
    let names = [
        PathBuf::from(cwd.file_name().unwrap()),
        Path::new("themes").join("saved-theme"),
        // Apple filesystems validate UTF-8 names before the CLI can read them.
        #[cfg(any(all(unix, not(target_vendor = "apple")), windows))]
        non_unicode_path("saved-theme-"),
    ];
    let document = merman::theme::BuiltinPreset::Studio.json();
    let mut facts = facts(true);
    facts.cwd = Some(cwd.to_path_buf());
    let context = crate::runtime::RunContext::for_test(
        Box::new(std::io::empty()),
        crate::runtime::SharedWriter::new(std::io::sink()),
        crate::runtime::SharedWriter::new(std::io::sink()),
    );

    for relative in names {
        let path = cwd.join(&relative);
        std::fs::write(&path, document).unwrap();
        let args = ["merman-cli", "render", "-", "--theme"].map(OsStr::new);
        let args = args.into_iter().chain([relative.as_os_str()]);
        let cli = Cli::try_parse_from(args.clone()).unwrap();
        let resolved = resolve(cli, &facts).unwrap();
        let (invocation, _) = crate::output::preflight(resolved, cwd, &context)
            .unwrap()
            .into_parts();
        let ResolvedInvocation::Render(render) = invocation else {
            panic!("expected the native render invocation");
        };
        assert!(matches!(
            &render.common.theme.theme,
            Some(crate::theme::ThemeInput::Document(ResolvedInput::File(file))) if file == &path
        ));
        assert!(
            crate::theme::prepare(
                &render.common.theme,
                &mut std::io::empty(),
                context.operation_control()
            )
            .unwrap()
            .is_some()
        );

        let cli = Cli::try_parse_from(args.chain([OsStr::new("--output"), relative.as_os_str()]))
            .unwrap();
        let resolved = resolve(cli, &facts).unwrap();
        assert!(matches!(
            crate::output::preflight(resolved, cwd, &context),
            Err(CliError::InvalidOutput(message)) if message.contains("theme document input")
        ));
        assert_eq!(std::fs::read(&path).unwrap(), document.as_bytes());
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn native_theme_explicit_paths_report_auxiliary_file_errors() {
    use crate::error::InputRole;
    use crate::input::InputReadError;

    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path();
    std::fs::create_dir(cwd.join("themes")).unwrap();
    let cases = [
        (PathBuf::from("missing-theme.JSON"), false),
        (PathBuf::from("themes/missing-theme"), false),
        (PathBuf::from("./missing-theme"), false),
        (cwd.join("missing-theme"), false),
        #[cfg(any(unix, windows))]
        (non_unicode_path("missing-theme-"), false),
        (PathBuf::from("."), true),
        (PathBuf::from(".."), true),
        (PathBuf::from("themes/"), true),
    ];
    let mut facts = facts(true);
    facts.cwd = Some(cwd.to_path_buf());
    let context = crate::runtime::RunContext::for_test(
        Box::new(std::io::empty()),
        crate::runtime::SharedWriter::new(std::io::sink()),
        crate::runtime::SharedWriter::new(std::io::sink()),
    );

    for (path, is_directory) in cases {
        let args = ["merman-cli", "render", "-", "--theme"].map(OsStr::new);
        let cli = Cli::try_parse_from(args.into_iter().chain([path.as_os_str()])).unwrap();
        let resolved = resolve(cli, &facts).unwrap();
        let Err(error) = crate::output::preflight(resolved, cwd, &context) else {
            panic!("preflight accepted {path:?}");
        };
        assert!(
            matches!(
                (is_directory, &error),
                (
                    true,
                    CliError::Input {
                        role: InputRole::Auxiliary,
                        error,
                    }
                ) if matches!(error.as_ref(), InputReadError::NotRegularFile { .. })
            ) || matches!(
                (is_directory, &error),
                (
                    false,
                    CliError::Input {
                        role: InputRole::Auxiliary,
                        error,
                    }
                ) if matches!(error.as_ref(), InputReadError::NotFound { .. })
            ),
            "{path:?}: {error}"
        );
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn native_theme_bare_name_lookup_follows_invocation_validation() {
    let directory = tempfile::tempdir().unwrap();
    let mut facts = facts(true);
    facts.cwd = Some(directory.path().to_path_buf());
    for &(extra, expected) in &[
        (&[][..], "expected a Theme v2 JSON file"),
        (
            &["--output", "unrecognized.extension"][..],
            "cannot infer a compiled output format",
        ),
        #[cfg(feature = "system-timezone")]
        (
            &["--system-timezone", "--fixed-local-offset-minutes", "60"][..],
            "--system-timezone cannot be combined with --fixed-local-offset-minutes",
        ),
    ] {
        let args = ["merman-cli", "render", "-", "--theme", "missing-theme"];
        let cli = Cli::try_parse_from(args.into_iter().chain(extra.iter().copied())).unwrap();
        assert!(
            matches!(
                resolve(cli, &facts),
                Err(CliError::InvalidInput(message)) if message.contains(expected)
            ),
            "{extra:?}"
        );
    }

    #[cfg(feature = "markdown")]
    {
        let cli =
            Cli::try_parse_from(["merman-cli", "batch", "-", "--theme", "missing-theme"]).unwrap();
        assert!(matches!(
            resolve(cli, &facts),
            Err(CliError::InvalidInput(message)) if message.contains("batch stdin requires --stdin-file-name and --output-dir")
        ));
    }
}

#[cfg(feature = "svg")]
#[test]
fn mmdc_accepts_kebab_case_config_and_svg_id() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "mmdc",
        "-i",
        "-",
        "--config-file",
        "diagram.json",
        "--svg-id",
        "diagram-id",
    ])
    .unwrap();
    let RawCommand::Mmdc(args) = cli.command else {
        panic!("expected mmdc arguments");
    };
    assert_eq!(
        args.parse.config_file.as_deref(),
        Some(Path::new("diagram.json"))
    );
    assert_eq!(args.render.svg_id.as_deref(), Some("diagram-id"));
}

#[cfg(feature = "rustdoc")]
#[test]
fn rustdoc_accepts_short_config_and_quiet_options() {
    let cli =
        Cli::try_parse_from(["merman-cli", "rustdoc", "check", "-q", "-c", "docs.toml"]).unwrap();
    let RawCommand::Rustdoc(rustdoc) = cli.command else {
        panic!("expected rustdoc check arguments");
    };
    let RustdocArgs {
        command: RustdocCommand::Check(args),
    } = *rustdoc
    else {
        panic!("expected rustdoc check arguments");
    };
    assert_eq!(args.config, Path::new("docs.toml"));
    assert!(args.quiet);
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn native_format_requires_explicit_selection_for_an_unknown_suffix() {
    let path = Some(Path::new("diagram.svg.tmp"));
    let format = RenderFormat::default();
    assert_eq!(infer_native_format(path, Some(format)).unwrap(), format);
    let error = infer_native_format(path, None).unwrap_err().to_string();
    assert!(
        error.contains("cannot infer a compiled output format"),
        "{error}"
    );
    assert!(error.contains("--format <FORMAT>"), "{error}");
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn native_format_recognizes_known_suffixes_even_when_unavailable() {
    use clap::ValueEnum;

    let requested = RenderFormat::default();
    let requested_name = requested.to_possible_value().unwrap();
    for (suffix, format, feature, available) in [
        ("SvG", "svg", "svg", cfg!(feature = "svg")),
        ("PNG", "png", "png", cfg!(feature = "png")),
        ("jpg", "jpg", "jpeg", cfg!(feature = "jpeg")),
        ("JPEG", "jpg", "jpeg", cfg!(feature = "jpeg")),
        ("pdf", "pdf", "pdf", cfg!(feature = "pdf")),
        ("txt", "ascii", "ascii", cfg!(feature = "ascii")),
        ("ascii", "ascii", "ascii", cfg!(feature = "ascii")),
        ("unicode", "unicode", "ascii", cfg!(feature = "ascii")),
    ] {
        let path = PathBuf::from(format!("diagram.{suffix}"));
        let inference = infer_native_format(Some(&path), None);
        if available {
            assert_eq!(
                inference.unwrap().to_possible_value().unwrap().get_name(),
                format,
                "{path:?}"
            );
        } else {
            let error = inference.unwrap_err().to_string();
            assert!(
                error.contains(&format!("without the `{feature}` feature")),
                "{error}"
            );
            assert!(error.contains("--format <FORMAT>"), "{error}");
        }
        let explicit = infer_native_format(Some(&path), Some(requested));
        if requested_name.get_name() == format {
            assert_eq!(explicit.unwrap(), requested);
        } else {
            let error = explicit.unwrap_err().to_string();
            assert!(error.contains("conflicts with output path"), "{error}");
        }
    }
}

#[cfg(all(any(unix, windows), any(feature = "svg", feature = "ascii")))]
#[test]
fn native_format_distinguishes_non_unicode_suffixes_from_no_suffix() {
    let with_suffix = non_unicode_path("diagram.");
    assert!(
        with_suffix
            .extension()
            .is_some_and(|suffix| suffix.to_str().is_none())
    );
    assert!(matches!(
        infer_native_format(Some(&with_suffix), None),
        Err(CliError::InvalidInput(message)) if message.contains("cannot infer a compiled output format")
    ));
    let format = RenderFormat::default();
    assert_eq!(
        infer_native_format(Some(&with_suffix), Some(format)).unwrap(),
        format
    );
    let without_suffix = non_unicode_path("diagram-");
    assert_eq!(
        infer_native_format(Some(&without_suffix), None).unwrap(),
        format
    );
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
#[test]
fn binary_output_requires_a_file_or_redirected_stdout() {
    let cases: &[(&[&str], &str)] = &[
        #[cfg(feature = "png")]
        (&["render", "-", "--format", "png"], "png"),
        #[cfg(feature = "png")]
        (&["mmdc", "-i", "-", "--outputFormat", "png"], "png"),
        #[cfg(feature = "jpeg")]
        (&["render", "-", "--format", "jpg"], "jpg"),
        #[cfg(feature = "pdf")]
        (&["render", "-", "--format", "pdf"], "pdf"),
        #[cfg(feature = "pdf")]
        (&["mmdc", "-i", "-", "--outputFormat", "pdf"], "pdf"),
    ];
    let mut terminal = facts(false);
    terminal.stdout_is_terminal = true;
    for &(args, extension) in cases {
        let invocation = |path: &str| {
            Cli::try_parse_from(
                ["merman-cli"]
                    .into_iter()
                    .chain(args.iter().copied())
                    .chain(["--output", path]),
            )
            .unwrap()
        };
        let error = resolve(invocation("-"), &terminal).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("binary {extension} output to a terminal"))
        );
        assert!(resolve(invocation("-"), &facts(false)).is_ok());
        assert!(resolve(invocation(&format!("diagram.{extension}")), &terminal).is_ok());
    }

    let svg = Cli::try_parse_from(["merman-cli", "render", "-", "--output", "-"]).unwrap();
    assert!(resolve(svg, &terminal).is_ok());
}

#[cfg(feature = "ascii")]
#[test]
fn native_text_formats_share_txt_and_identify_conflicting_extensions() {
    let txt = Some(Path::new("out.txt"));
    assert_eq!(infer_native_format(txt, None).unwrap(), RenderFormat::Ascii);
    assert_eq!(
        infer_native_format(txt, Some(RenderFormat::Unicode)).unwrap(),
        RenderFormat::Unicode
    );

    let error =
        infer_native_format(Some(Path::new("out.ASCII")), Some(RenderFormat::Unicode)).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("--format unicode"), "{message}");
    assert!(message.contains("out.ASCII"), "{message}");
}

#[cfg(feature = "ascii")]
fn color_facts(
    stdout_is_terminal: bool,
    no_color: bool,
    force_color: bool,
    colorterm: Option<&str>,
    term: Option<&str>,
) -> InvocationFacts {
    InvocationFacts {
        cwd: Some(PathBuf::from(".")),
        stdin_is_terminal: false,
        stdout_is_terminal,
        color: ColorEnvironment {
            no_color,
            force_color,
            colorterm: colorterm.map(str::to_owned),
            term: term.map(str::to_owned),
            windows_vt: false,
            wt_session: false,
        },
    }
}

#[cfg(feature = "ascii")]
#[test]
fn auto_text_color_honors_no_color_before_force_color() {
    let facts = color_facts(true, true, true, Some("truecolor"), Some("xterm-256color"));

    assert_eq!(
        resolve_auto_text_color(&facts, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Plain
    );
}

#[cfg(feature = "ascii")]
#[test]
fn auto_text_color_force_bypasses_destination_and_tty_checks() {
    let truecolor = color_facts(false, false, true, Some("24BIT"), Some("dumb"));
    assert_eq!(
        resolve_auto_text_color(
            &truecolor,
            &ResolvedDestination::File(PathBuf::from("diagram.txt"))
        ),
        crate::cli::TextColorMode::Truecolor
    );

    let fallback = color_facts(false, false, true, None, Some("dumb"));
    assert_eq!(
        resolve_auto_text_color(&fallback, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Ansi256
    );
}

#[cfg(feature = "ascii")]
#[test]
fn auto_text_color_requires_terminal_stdout_without_force() {
    let capable = color_facts(
        true,
        false,
        false,
        Some("truecolor"),
        Some("xterm-256color"),
    );

    assert_eq!(
        resolve_auto_text_color(
            &capable,
            &ResolvedDestination::File(PathBuf::from("diagram.txt"))
        ),
        crate::cli::TextColorMode::Plain
    );

    let piped = color_facts(
        false,
        false,
        false,
        Some("truecolor"),
        Some("xterm-256color"),
    );
    assert_eq!(
        resolve_auto_text_color(&piped, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Plain
    );
}

#[cfg(feature = "ascii")]
#[test]
fn auto_text_color_distinguishes_terminal_capabilities() {
    for (colorterm, term, expected) in [
        (
            Some("TRUECOLOR"),
            Some("screen"),
            crate::cli::TextColorMode::Truecolor,
        ),
        (
            None,
            Some("xterm-256color"),
            crate::cli::TextColorMode::Ansi256,
        ),
        (None, Some("xterm"), crate::cli::TextColorMode::Ansi16),
        (None, Some("dumb"), crate::cli::TextColorMode::Plain),
        (None, None, crate::cli::TextColorMode::Plain),
    ] {
        let facts = color_facts(true, false, false, colorterm, term);
        assert_eq!(
            resolve_auto_text_color(&facts, &ResolvedDestination::Stdout),
            expected,
            "unexpected mode for COLORTERM={colorterm:?}, TERM={term:?}"
        );
    }
}

#[cfg(feature = "ascii")]
#[test]
fn auto_text_color_detects_windows_vt_and_wt_session_without_term() {
    let wt_tty = InvocationFacts {
        cwd: Some(PathBuf::from(".")),
        stdin_is_terminal: false,
        stdout_is_terminal: true,
        color: ColorEnvironment {
            windows_vt: true,
            wt_session: true,
            ..ColorEnvironment::default()
        },
    };
    assert_eq!(
        resolve_auto_text_color(&wt_tty, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Truecolor
    );

    let conpty_tty = InvocationFacts {
        color: ColorEnvironment {
            windows_vt: true,
            wt_session: false,
            ..ColorEnvironment::default()
        },
        ..wt_tty.clone()
    };
    assert_eq!(
        resolve_auto_text_color(&conpty_tty, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Ansi256
    );

    let legacy_console = InvocationFacts {
        color: ColorEnvironment {
            windows_vt: false,
            wt_session: true,
            ..ColorEnvironment::default()
        },
        ..wt_tty.clone()
    };
    assert_eq!(
        resolve_auto_text_color(&legacy_console, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Plain
    );

    let redirected_wt = InvocationFacts {
        stdout_is_terminal: false,
        ..wt_tty.clone()
    };
    assert_eq!(
        resolve_auto_text_color(&redirected_wt, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Plain
    );

    let dumb_wt = InvocationFacts {
        color: ColorEnvironment {
            term: Some("dumb".to_owned()),
            windows_vt: true,
            wt_session: true,
            ..ColorEnvironment::default()
        },
        ..wt_tty
    };
    assert_eq!(
        resolve_auto_text_color(&dumb_wt, &ResolvedDestination::Stdout),
        crate::cli::TextColorMode::Plain
    );
}

#[cfg(feature = "ascii")]
#[test]
fn text_output_options_resolve_auto_during_invocation_normalization() {
    let facts = color_facts(true, false, false, None, Some("xterm"));
    let args = TextOutputCliArgs {
        ascii_color: Some(crate::cli::TextColorMode::Auto),
        ..TextOutputCliArgs::default()
    };

    let resolved = resolve_text_output_options(
        RenderFormat::Ascii,
        &args,
        &ResolvedDestination::Stdout,
        &facts,
    )
    .expect("resolve text options");

    assert_eq!(resolved.color_mode, merman::ascii::AsciiColorMode::Ansi16);
}

#[cfg(feature = "ascii")]
#[test]
fn report_output_normalizes_auto_color_to_plain_for_every_host_context() {
    let args = TextOutputCliArgs {
        ascii_color: Some(crate::cli::TextColorMode::Auto),
        ascii_report: true,
        ..TextOutputCliArgs::default()
    };
    let cases = [
        (
            ResolvedDestination::Stdout,
            color_facts(
                true,
                false,
                false,
                Some("truecolor"),
                Some("xterm-256color"),
            ),
        ),
        (
            ResolvedDestination::Stdout,
            color_facts(false, false, false, None, Some("xterm")),
        ),
        (
            ResolvedDestination::File(PathBuf::from("report.json")),
            color_facts(true, false, true, Some("truecolor"), Some("xterm-256color")),
        ),
        (
            ResolvedDestination::Stdout,
            color_facts(true, true, false, Some("truecolor"), Some("dumb")),
        ),
    ];

    for (destination, facts) in cases {
        let resolved =
            resolve_text_output_options(RenderFormat::Unicode, &args, &destination, &facts)
                .expect("report auto color should normalize to plain");
        assert_eq!(resolved.color_mode, merman::ascii::AsciiColorMode::Plain);
    }
}

#[cfg(feature = "ascii")]
#[test]
fn report_output_rejects_every_explicit_styled_encoding() {
    for color_mode in [
        crate::cli::TextColorMode::Ansi16,
        crate::cli::TextColorMode::Ansi256,
        crate::cli::TextColorMode::Truecolor,
        crate::cli::TextColorMode::Html,
    ] {
        let args = TextOutputCliArgs {
            ascii_color: Some(color_mode),
            ascii_report: true,
            ..TextOutputCliArgs::default()
        };
        let error = resolve_text_output_options(
            RenderFormat::Ascii,
            &args,
            &ResolvedDestination::Stdout,
            &color_facts(true, false, false, Some("truecolor"), Some("xterm")),
        )
        .expect_err("styled report output must fail during invocation normalization");

        assert!(matches!(error, CliError::AsciiReportRequiresPlain));
    }
}

#[cfg(feature = "ascii")]
#[test]
fn text_output_options_resolve_cjk_width_profile() {
    let args = TextOutputCliArgs {
        ascii_width_profile: Some(crate::cli::TextWidthProfile::Cjk),
        ..TextOutputCliArgs::default()
    };

    let resolved = resolve_text_output_options(
        RenderFormat::Unicode,
        &args,
        &ResolvedDestination::Stdout,
        &facts(false),
    )
    .expect("resolve text options");

    assert_eq!(
        resolved.terminal_width_profile,
        merman::ascii::TerminalWidthProfile::Cjk
    );
}

#[cfg(feature = "ascii")]
#[test]
fn cli_node_padding_and_graph_spacing_resolve_independently() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "render",
        "-",
        "-f",
        "unicode",
        "--ascii-layout-profile",
        "compact",
        "--ascii-node-padding-y",
        "0",
        "--ascii-node-padding",
        "2",
        "--ascii-node-padding-x",
        "3",
        "--ascii-graph-padding-x",
        "5",
        "--ascii-graph-padding-y",
        "0",
    ])
    .expect("CLI accepts independent zero padding");
    let ResolvedInvocation::Render(render) =
        resolve(cli, &facts(false)).expect("resolve graph spacing")
    else {
        panic!("expected render invocation");
    };
    let options = match render.output {
        ResolvedOutput::Text(text) => text.options,
        #[cfg(any(feature = "svg", feature = "png", feature = "jpeg", feature = "pdf"))]
        _ => panic!("expected text options"),
    };
    assert_eq!(
        options.layout_profile,
        merman::ascii::AsciiLayoutProfile::Compact
    );
    assert_eq!(options.box_border_padding, 2);
    assert_eq!(options.node_padding_x, Some(3));
    assert_eq!(options.node_padding_y, Some(0));
    assert_eq!(options.graph_padding_x, 5);
    assert_eq!(options.graph_padding_y, 0);
}

#[cfg(all(feature = "ascii", feature = "svg"))]
#[test]
fn graph_spacing_flags_require_text_output() {
    for flag in [
        "--ascii-node-padding",
        "--ascii-node-padding-x",
        "--ascii-node-padding-y",
        "--ascii-graph-padding-x",
        "--ascii-graph-padding-y",
    ] {
        let cli = Cli::try_parse_from(["merman-cli", "render", "-", "-f", "svg", flag, "0"])
            .expect("parse explicit zero spacing");
        let error = resolve(cli, &facts(false)).expect_err("SVG cannot ignore text spacing");
        assert!(
            error
                .to_string()
                .contains("text output options require --format ascii or --format unicode"),
            "{flag}: {error}"
        );
    }
}

#[cfg(feature = "ascii")]
#[test]
fn text_output_options_resolve_viewport_and_compact_profile() {
    let args = TextOutputCliArgs {
        ascii_max_width: Some(80),
        ascii_overflow: crate::cli::TextOverflowPolicy::Fallback,
        ascii_trim_trailing_spaces: true,
        ascii_layout_profile: crate::cli::TextLayoutProfile::Compact,
        ..TextOutputCliArgs::default()
    };
    let viewport = resolve_text_viewport_options(&args).expect("resolve viewport");
    assert_eq!(viewport.max_width, Some(80));
    assert_eq!(viewport.overflow, merman::ascii::OverflowPolicy::Fallback);
    assert_eq!(
        viewport.trim,
        merman::ascii::AsciiTrimPolicy::TrimTrailingSpaces
    );
    let options = resolve_text_output_options(
        RenderFormat::Ascii,
        &args,
        &ResolvedDestination::Stdout,
        &facts(false),
    )
    .expect("resolve compact options");
    assert_eq!(
        options.layout_profile,
        merman::ascii::AsciiLayoutProfile::Compact
    );
}

#[cfg(all(feature = "ascii", feature = "svg"))]
#[test]
fn explicit_text_modes_require_text_output_even_at_defaults() {
    let args = ["merman-cli", "render", "-", "-f", "svg"];
    let cli = Cli::try_parse_from(args).expect("parse without text options");
    assert!(resolve(cli, &facts(false)).is_ok());

    for (flag, mode) in [
        ("--ascii-overflow", "allow"),
        ("--ascii-layout-profile", "canonical"),
        ("--ascii-layout-profile", "compact"),
        ("--ascii-graph-presentation", "strict"),
        ("--ascii-graph-routing-space", "expand"),
    ] {
        let cli = Cli::try_parse_from(args.into_iter().chain([flag, mode]))
            .expect("parse with an explicit text mode");
        let error = resolve(cli, &facts(false)).expect_err("SVG cannot ignore a text mode");
        assert!(
            error
                .to_string()
                .contains("text output options require --format ascii or --format unicode"),
            "{flag}={mode}: {error}"
        );
    }
}

#[test]
fn content_commands_resolve_one_canonical_resource_policy() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "parse",
        "-",
        "--resource-profile",
        "constrained",
        "--resource-limit",
        "max_source_bytes=17",
        "--resource-limit",
        "max_config_bytes=29",
    ])
    .expect("parse resource options");

    let ResolvedInvocation::Parse(resolved) =
        resolve(cli, &facts(false)).expect("resolve resource policy")
    else {
        panic!("expected parse invocation");
    };

    assert_eq!(
        resolved.resources.profile(),
        merman::model::resources::ResourceProfile::Constrained
    );
    assert_eq!(
        resolved
            .resources
            .input_policy()
            .value(merman::model::resources::InputResourceLimitId::MaxSourceBytes),
        Some(17)
    );
    assert_eq!(resolved.resources.files().config_bytes, Some(29));
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn render_common_owns_the_resolved_resource_policy() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "render",
        "-",
        "--resource-profile",
        "interactive",
        "--resource-limit",
        "max_source_bytes=31",
    ])
    .expect("parse render resource options");

    let ResolvedInvocation::Render(resolved) =
        resolve(cli, &facts(false)).expect("resolve render resources")
    else {
        panic!("expected render invocation");
    };

    assert_eq!(
        resolved.common.resources.profile(),
        merman::model::resources::ResourceProfile::Interactive
    );
    assert_eq!(
        resolved
            .common
            .resources
            .input_policy()
            .value(merman::model::resources::InputResourceLimitId::MaxSourceBytes),
        Some(31)
    );
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[test]
fn render_resolves_the_host_operation_timeout() {
    let cli = Cli::try_parse_from(["merman-cli", "render", "-", "--operation-timeout-ms", "37"])
        .expect("parse operation timeout");

    let ResolvedInvocation::Render(resolved) =
        resolve(cli, &facts(false)).expect("resolve operation timeout")
    else {
        panic!("expected render invocation");
    };

    assert_eq!(
        resolved.common.operation_timeout,
        Some(Duration::from_millis(37))
    );
}

#[cfg(feature = "svg")]
#[test]
fn render_resolves_opt_in_native_math_fallback() {
    use merman::svg::NativeMathFallbackPolicy;

    for (extra, expected) in [
        (&[][..], NativeMathFallbackPolicy::Strict),
        (
            &["--native-math-fallback", "drop"][..],
            NativeMathFallbackPolicy::Drop,
        ),
        (
            &["--native-math-fallback", "strict"][..],
            NativeMathFallbackPolicy::Strict,
        ),
        (
            &["--native-math-fallback", "source-text"][..],
            NativeMathFallbackPolicy::FallbackToSourceText,
        ),
    ] {
        let cli = Cli::try_parse_from(
            ["merman-cli", "render", "-"]
                .into_iter()
                .chain(extra.iter().copied()),
        )
        .unwrap();
        let ResolvedInvocation::Render(render) = resolve(cli, &facts(false)).unwrap() else {
            panic!("expected render invocation");
        };
        assert_eq!(render.common.render.native_math_fallback, expected);
    }
    assert!(
        Cli::try_parse_from([
            "merman-cli",
            "render",
            "-",
            "--native-math-fallback",
            "unknown"
        ])
        .is_err()
    );
    let mmdc = Cli::try_parse_from([
        "merman-cli",
        "mmdc",
        "-i",
        "-",
        "-o",
        "-",
        "--native-math-fallback",
        "drop",
    ])
    .unwrap();
    let ResolvedInvocation::Mmdc(mmdc) = resolve(mmdc, &facts(false)).unwrap() else {
        panic!("expected mmdc invocation");
    };
    assert_eq!(
        mmdc.common.render.native_math_fallback,
        NativeMathFallbackPolicy::Drop
    );
    #[cfg(feature = "markdown")]
    {
        let batch = Cli::try_parse_from([
            "merman-cli",
            "batch",
            "input.md",
            "--native-math-fallback",
            "drop",
        ])
        .unwrap();
        let ResolvedInvocation::Batch(batch) = resolve(batch, &facts(false)).unwrap() else {
            panic!("expected batch invocation");
        };
        assert_eq!(
            batch.common.render.native_math_fallback,
            NativeMathFallbackPolicy::Drop
        );
    }
    #[cfg(feature = "ascii")]
    for (format, policy) in [
        ("ascii", "source-text"),
        ("unicode", "strict"),
        ("ascii", "drop"),
    ] {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "render",
            "-",
            "--format",
            format,
            "--native-math-fallback",
            policy,
        ])
        .unwrap();
        let error = resolve(cli, &facts(false)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("SVG renderer options are not valid with text output"),
            "{format}/{policy}: {error}"
        );
    }
}

#[cfg(feature = "svg")]
#[test]
fn layout_resolves_the_same_host_operation_timeout() {
    let cli = Cli::try_parse_from(["merman-cli", "layout", "-", "--operation-timeout-ms", "39"])
        .expect("parse layout operation timeout");

    let ResolvedInvocation::Layout(resolved) =
        resolve(cli, &facts(false)).expect("resolve layout operation timeout")
    else {
        panic!("expected layout invocation");
    };

    assert_eq!(resolved.operation_timeout, Some(Duration::from_millis(39)));
}

#[cfg(feature = "svg")]
#[test]
fn layout_cli_theme_overrides_config_file_while_allowing_source_theme_override() {
    let directory = tempfile::tempdir().unwrap();
    let config_path = directory.path().join("config.json");
    std::fs::write(&config_path, r#"{"theme":"forest"}"#).unwrap();

    let layout_cli = Cli::try_parse_from([
        OsStr::new("merman-cli"),
        OsStr::new("layout"),
        OsStr::new("-"),
        OsStr::new("--theme"),
        OsStr::new("base"),
        OsStr::new("--config-file"),
        config_path.as_os_str(),
    ])
    .expect("parse layout options");
    let ResolvedInvocation::Layout(layout) =
        resolve(layout_cli, &facts(false)).expect("resolve layout options")
    else {
        panic!("expected layout invocation");
    };
    assert_eq!(layout.parse.theme.as_deref(), Some("base"));
    assert_eq!(
        layout.parse.theme_precedence,
        Some(merman::theme::ThemePrecedence::Source)
    );

    let parse_cli = Cli::try_parse_from([
        OsStr::new("merman-cli"),
        OsStr::new("parse"),
        OsStr::new("-"),
        OsStr::new("--theme"),
        OsStr::new("base"),
        OsStr::new("--config-file"),
        config_path.as_os_str(),
    ])
    .expect("parse parse options");
    let ResolvedInvocation::Parse(parsed) =
        resolve(parse_cli, &facts(false)).expect("resolve parse options")
    else {
        panic!("expected parse invocation");
    };

    let control = merman::OperationControl::new();
    let layout_site_config =
        crate::config::site_config_for_resolved(&layout.parse, &layout.resources, &control)
            .expect("resolve layout site config");
    let parse_site_config = crate::config::site_config_for(&parsed.parse, &parsed.resources)
        .expect("resolve parse site config");

    assert_eq!(layout_site_config.get_str("theme"), Some("base"));
    assert_eq!(layout_site_config.as_value(), parse_site_config.as_value());

    let engine = merman::MermaidEngine::new().with_site_config(
        merman::SourcePresentationConfig::from_config(layout_site_config),
    );
    let default_metadata = engine
        .parse_metadata_sync("flowchart TD\nA-->B\n")
        .expect("parse diagram without source theme");
    assert_eq!(
        default_metadata.effective_config.get_str("theme"),
        Some("base")
    );

    let source_override_metadata = engine
        .parse_metadata_sync("%%{init: {\"theme\": \"dark\"}}%%\nflowchart TD\nA-->B\n")
        .expect("parse diagram with source theme");
    assert_eq!(
        source_override_metadata.effective_config.get_str("theme"),
        Some("dark")
    );
}

#[cfg(feature = "markdown")]
#[test]
fn batch_resolves_one_deadline_for_the_complete_generation() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "batch",
        "input.md",
        "--operation-timeout-ms",
        "41",
    ])
    .expect("parse batch operation timeout");

    let ResolvedInvocation::Batch(resolved) =
        resolve(cli, &facts(false)).expect("resolve batch operation timeout")
    else {
        panic!("expected batch invocation");
    };

    assert_eq!(
        resolved.common.operation_timeout,
        Some(Duration::from_millis(41))
    );
}

#[cfg(feature = "svg")]
#[test]
fn mmdc_resolves_the_same_host_operation_timeout() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "mmdc",
        "-i",
        "-",
        "-o",
        "-",
        "--operation-timeout-ms",
        "43",
    ])
    .expect("parse mmdc operation timeout");

    let ResolvedInvocation::Mmdc(resolved) =
        resolve(cli, &facts(false)).expect("resolve mmdc operation timeout")
    else {
        panic!("expected mmdc invocation");
    };

    assert_eq!(
        resolved.common.operation_timeout,
        Some(Duration::from_millis(43))
    );
}

#[cfg(feature = "rustdoc")]
#[test]
fn rustdoc_resolves_the_same_host_operation_timeout() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "rustdoc",
        "check",
        "--operation-timeout-ms",
        "47",
    ])
    .expect("parse Rustdoc operation timeout");

    let ResolvedInvocation::Rustdoc(resolved) =
        resolve(cli, &facts(false)).expect("resolve Rustdoc operation timeout")
    else {
        panic!("expected Rustdoc invocation");
    };

    assert_eq!(resolved.operation_timeout, Some(Duration::from_millis(47)));
}

#[test]
fn resource_overrides_reject_unknown_and_duplicate_stable_ids() {
    let unknown = Cli::try_parse_from([
        "merman-cli",
        "parse",
        "-",
        "--resource-limit",
        "future_limit=1",
    ])
    .expect("parse unknown resource id");
    let error = resolve(unknown, &facts(false)).expect_err("unknown id must fail");
    assert!(
        error.to_string().contains("future_limit"),
        "unexpected error: {error}"
    );

    let duplicate = Cli::try_parse_from([
        "merman-cli",
        "parse",
        "definitely-missing.mmd",
        "--resource-limit",
        "max_source_bytes=17",
        "--resource-limit",
        "max_source_bytes=23",
    ])
    .expect("parse duplicate resource ids");
    let error = resolve(duplicate, &facts(false)).expect_err("duplicate id must fail");
    assert!(
        error.to_string().contains("max_source_bytes")
            && error.to_string().contains("specified more than once"),
        "unexpected error: {error}"
    );
}

#[test]
fn removed_source_limit_alias_is_not_parsed() {
    assert!(Cli::try_parse_from(["merman-cli", "parse", "-", "--max-source-bytes", "23"]).is_err());
}

#[cfg(all(
    feature = "parallel-markdown",
    any(feature = "png", feature = "jpeg", feature = "pdf")
))]
#[test]
fn removed_encoding_budget_aliases_are_not_parsed() {
    for option in [
        "--encoding-parallel-budget-mib",
        "--encoding-memory-budget-mib",
    ] {
        assert!(
            Cli::try_parse_from(["merman-cli", "batch", "input.md", option, "7"]).is_err(),
            "{option} must be replaced by --resource-limit"
        );
    }
}

#[cfg(feature = "parallel-markdown")]
#[test]
fn batch_jobs_use_the_profile_default_and_maximum() {
    let defaulted = Cli::try_parse_from([
        "merman-cli",
        "batch",
        "input.md",
        "--resource-profile",
        "constrained",
    ])
    .expect("parse constrained batch");
    let ResolvedInvocation::Batch(defaulted) =
        resolve(defaulted, &facts(false)).expect("resolve constrained batch")
    else {
        panic!("expected batch invocation");
    };
    assert_eq!(defaulted.jobs, 1);

    let exact = Cli::try_parse_from([
        "merman-cli",
        "batch",
        "input.md",
        "--resource-profile",
        "constrained",
        "--jobs",
        "2",
    ])
    .expect("parse jobs at profile maximum");
    let ResolvedInvocation::Batch(exact) =
        resolve(exact, &facts(false)).expect("profile maximum should be accepted")
    else {
        panic!("expected batch invocation");
    };
    assert_eq!(exact.jobs, 2);

    let excessive = Cli::try_parse_from([
        "merman-cli",
        "batch",
        "input.md",
        "--resource-profile",
        "constrained",
        "--jobs",
        "3",
    ])
    .expect("parse excessive jobs");
    let error = resolve(excessive, &facts(false)).expect_err("profile maximum must apply");
    assert!(
        error.to_string().contains("resolved maximum of 2"),
        "unexpected error: {error}"
    );
}

#[cfg(feature = "parallel-markdown")]
#[test]
fn scheduling_weight_uses_the_unified_resource_override() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "batch",
        "input.md",
        "--resource-limit",
        "max_scheduling_weight_bytes=7340032",
    ])
    .expect("parse scheduling weight");

    let ResolvedInvocation::Batch(resolved) =
        resolve(cli, &facts(false)).expect("resolve scheduling weight")
    else {
        panic!("expected batch invocation");
    };

    assert_eq!(
        resolved.common.resources.batch().scheduling_weight_bytes,
        Some(7 * 1024 * 1024)
    );
}

#[test]
fn native_content_commands_require_explicit_terminal_input() {
    let assert_missing = |command: &'static str| {
        let cli = Cli::try_parse_from(["merman-cli", command]).expect("parse command");
        let error = resolve(cli, &facts(true)).expect_err("terminal input should be explicit");
        assert!(
            matches!(
                error,
                CliError::MissingInput {
                    command: missing_command
                } if missing_command == command
            ),
            "unexpected error for {command}: {error}"
        );
    };

    for command in ["detect", "parse"] {
        assert_missing(command);
    }
    #[cfg(feature = "svg")]
    assert_missing("layout");
    #[cfg(feature = "analysis")]
    assert_missing("lint");
    #[cfg(feature = "fixes")]
    assert_missing("fix");
}

#[test]
fn native_content_commands_use_non_terminal_stdin_when_omitted() {
    for command in ["detect", "parse"] {
        let cli = Cli::try_parse_from(["merman-cli", command]).expect("parse command");
        resolve(cli, &facts(false)).expect("piped stdin should be selected");
    }
}

#[cfg(all(
    feature = "system-clock",
    feature = "system-timezone",
    feature = "system-random"
))]
#[test]
fn native_runtime_accepts_fixed_overrides() {
    let cli = Cli::try_parse_from([
        "merman-cli",
        "parse",
        "-",
        "--runtime",
        "native",
        "--fixed-local-offset-minutes",
        "480",
    ])
    .expect("parse command");
    resolve(cli, &facts(false)).expect("fixed values may override native adapters");
}
