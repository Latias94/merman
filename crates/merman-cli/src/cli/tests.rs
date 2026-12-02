use super::*;

#[cfg(feature = "native-fonts")]
#[test]
fn font_byte_sizes_accept_positive_integers_and_check_overflow() {
    for (size, bytes) in [
        ("42", 42),
        ("2KiB", 2048),
        ("2k", 2048),
        ("2kB", 2048),
        ("2KIB", 2048),
        ("1M", 1 << 20),
        ("1mb", 1 << 20),
        ("256MiB", 256 << 20),
        ("1miB", 1 << 20),
        ("1g", 1 << 30),
        ("1GB", 1 << 30),
        ("1GiB", 1 << 30),
    ] {
        assert_eq!(parse_font_max_bytes(size), Ok(bytes));
    }
    assert_eq!(
        parse_font_max_bytes(&usize::MAX.to_string()),
        Ok(usize::MAX)
    );
    for size in ["", "0", "0MiB", "-1", "+1", "1.5MiB", "1 MiB", "1TB", "MiB"] {
        assert!(parse_font_max_bytes(size).is_err(), "{size:?}");
    }
    assert!(parse_font_max_bytes(&format!("{}0", usize::MAX)).is_err());
    assert!(parse_font_max_bytes(&format!("{}MiB", (usize::MAX >> 20) + 1)).is_err());
}

#[cfg(feature = "svg")]
#[test]
fn mmdc_dimensions_follow_the_pinned_parse_int_contract() {
    for (value, expected) in [
        ("800", 800.0),
        ("800.5", 800.0),
        ("800px", 800.0),
        ("1e308", 1.0),
    ] {
        let cli =
            Cli::try_parse_from(["merman-cli", "mmdc", "-i", "-", "-o", "-", "--width", value])
                .expect("mmdc dimension should parse");
        let RawCommand::Mmdc(args) = cli.command else {
            panic!("expected mmdc command");
        };
        assert_eq!(args.render.container_width, expected);
    }

    for value in ["0", "-1", "pixels"] {
        assert!(
            Cli::try_parse_from([
                "merman-cli",
                "mmdc",
                "-i",
                "-",
                "-o",
                "-",
                "--height",
                value,
            ])
            .is_err(),
            "invalid mmdc dimension must be rejected: {value}"
        );
    }
}

#[cfg(feature = "pdf")]
#[test]
fn documented_pdf_budget_flags_are_accepted() {
    for args in [
        [
            "merman-cli",
            "render",
            "-",
            "--format",
            "pdf",
            "--pdf-max-filter-pixels",
            "1",
        ]
        .as_slice(),
        [
            "merman-cli",
            "render",
            "-",
            "--format",
            "pdf",
            "--pdf-filter-unbounded",
        ]
        .as_slice(),
    ] {
        assert!(
            Cli::try_parse_from(args).is_ok(),
            "documented PDF flag must parse: {args:?}"
        );
    }
}

#[cfg(all(feature = "parallel-markdown", any(feature = "png", feature = "jpeg")))]
#[test]
fn unified_scheduling_weight_limit_is_accepted() {
    #[cfg(feature = "png")]
    let format = "png";
    #[cfg(all(not(feature = "png"), feature = "jpeg"))]
    let format = "jpg";
    let args = [
        "merman-cli",
        "batch",
        "input.md",
        "--format",
        format,
        "--resource-limit",
        "max_scheduling_weight_bytes=1048576",
    ];
    assert!(
        Cli::try_parse_from(args).is_ok(),
        "unified scheduling weight must parse"
    );
}
