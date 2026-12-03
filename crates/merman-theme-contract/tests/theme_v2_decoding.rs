use merman_theme_contract::v2::{
    Appearance, Color, THEME_FAMILY_IDS, ThemeCompiler, ThemeDocumentV2,
};
use serde_json::json;

#[test]
fn schema_family_enum_matches_the_accepted_diagram_family_catalog() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/theme-v2.schema.json");
    let schema = match std::fs::read_to_string(path) {
        Ok(schema) => schema,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => panic!("could not read the workspace theme schema: {error}"),
    };
    let schema: serde_json::Value = serde_json::from_str(&schema).unwrap();
    let family = &schema["$defs"]["theme_family_id"];
    assert_eq!(family["enum"], family["examples"]);
    assert_eq!(family["enum"], json!(THEME_FAMILY_IDS.as_slice()));
}

#[test]
fn reordered_fields_keep_the_same_theme_and_wire_shape() {
    let ordered = br##"{
        "schema_version": 2,
        "roles": {
            "canvas": {"kind": "linear_gradient", "stops": [
                {"offset": 0, "color": "#FFFFFF"}, {"offset": 1, "color": "#EEEEEE"}
            ]},
            "surface.container": "transparent"
        },
        "form": {"elevation": "flat"},
        "appearances": {"light": {
            "seed": {"canvas": "#FFFFFF", "ink": "#222222", "accent": "#334488"},
            "data": {"fill_ink": "auto"},
            "canvas": {"textures": [{"kind": "grid", "step_px": 16}]},
            "elevation": {"kind": "glow", "color": "#123456", "blur": 2}
        }},
        "overrides": [{"families": ["flowchart"], "elevation": {
            "kind": "layered_stack", "layers": [{"dx": 1, "dy": 2, "color": "#000000"}]
        }}]
    }"##;
    let reordered = br##"{
        "overrides": [{"elevation": {
            "layers": [{"color": "#000000", "dx": 1, "dy": 2}], "kind": "layered_stack"
        }, "families": ["flowchart"]}],
        "appearances": {"light": {
            "elevation": {"blur": 2, "color": "#123456", "kind": "glow"},
            "canvas": {"textures": [{"step_px": 16, "kind": "grid"}]},
            "data": {"fill_ink": "auto"},
            "seed": {"accent": "#334488", "ink": "#222222", "canvas": "#FFFFFF"}
        }},
        "form": {"elevation": "flat"},
        "roles": {
            "surface.container": "transparent",
            "canvas": {"stops": [
                {"color": "#FFFFFF", "offset": 0}, {"color": "#EEEEEE", "offset": 1}
            ], "kind": "linear_gradient"}
        },
        "schema_version": 2
    }"##;
    let compiler = ThemeCompiler::new();
    let document = compiler.parse_json(ordered).unwrap();
    assert_eq!(document, compiler.parse_json(reordered).unwrap());
    assert_eq!(
        document,
        serde_json::from_slice::<ThemeDocumentV2>(ordered).unwrap()
    );
    let encoded = serde_json::to_vec(&document).unwrap();
    assert_eq!(document, compiler.parse_json(&encoded).unwrap());

    let wire = serde_json::to_value(compiler.compile(&document, None).unwrap()).unwrap();
    assert_eq!(wire["roles"]["canvas"]["kind"], "linear_gradient");
    assert!(wire.get("base").is_none());
    assert_eq!(
        wire["canvas"]["textures"],
        json!([{"kind": "grid", "step_px": 16.0, "major_every": 5,
            "opacity": 0.1, "major_opacity": 0.2}]),
    );
    assert_eq!(
        wire["elevation"],
        json!({"kind": "glow", "color": "#123456", "blur": 2.0, "opacity": 0.35}),
    );
    assert_eq!(
        wire["family_overrides"]["flowchart"]["elevation"],
        json!({"kind": "shadows", "layers": [
            {"dx": 1.0, "dy": 2.0, "blur": 0.0, "color": "#000000", "opacity": 1.0}
        ]}),
    );
}

#[test]
fn solid_roles_keep_canonical_hex_in_authored_and_resolved_documents() {
    let input = json!({
        "schema_version": 2,
        "roles": {
            "canvas": "transparent",
            "surface.node": "transparent",
            "surface.container": "#aabbcc",
            "surface.callout": "#102030ff",
            "surface.emphasis": "#fedcba7f",
            "stroke.border": "#586b80",
            "stroke.connector": "#55667788",
            "stroke.guide": "#11223300"
        },
        "appearances": {"light": {
            "seed": {"canvas": "#FFFFFF", "ink": "#222222", "accent": "#334488"},
            "roles": {"surface.container": "transparent"}
        }},
        "overrides": [{"families": ["flowchart"], "roles": {"stroke.guide": "transparent"}}]
    });
    let compiler = ThemeCompiler::new();
    let document = compiler.parse_json(input.to_string().as_bytes()).unwrap();
    let serialized = serde_json::to_value(&document).unwrap();
    let resolved = serde_json::to_value(compiler.compile(&document, None).unwrap()).unwrap();
    let roles = [
        ("canvas", "#00000000"),
        ("surface.node", "#00000000"),
        ("surface.container", "#AABBCC"),
        ("surface.callout", "#102030"),
        ("surface.emphasis", "#FEDCBA7F"),
        ("stroke.border", "#586B80"),
        ("stroke.connector", "#55667788"),
        ("stroke.guide", "#11223300"),
    ];
    for (role, hex) in roles {
        assert_eq!(serialized["roles"][role], hex, "{role}");
        let resolved_hex = if role == "surface.container" {
            "#00000000"
        } else {
            hex
        };
        assert_eq!(resolved["roles"][role], resolved_hex, "{role}");
    }
    assert_eq!(
        serialized["appearances"]["light"]["roles"],
        json!({"surface.container": "#00000000"}),
    );
    assert_eq!(
        serialized["overrides"][0]["roles"],
        json!({"stroke.guide": "#00000000"}),
    );
    assert_eq!(
        resolved["family_overrides"]["flowchart"]["roles"]["stroke.guide"],
        "#00000000",
    );
    assert_eq!(
        compiler
            .parse_json(serialized.to_string().as_bytes())
            .unwrap(),
        document,
    );
}

#[test]
fn non_canvas_gradients_are_rejected_at_the_role_in_every_layer() {
    let compiler = ThemeCompiler::new();
    for role in [
        "surface.node",
        "surface.container",
        "surface.callout",
        "surface.emphasis",
        "stroke.border",
        "stroke.connector",
        "stroke.guide",
    ] {
        for (pointer, layer) in [
            ("", "roles"),
            ("/appearances/dark", "appearances.dark.roles"),
            ("/overrides/0", "overrides[0].roles"),
        ] {
            let mut input = json!({
                "schema_version": 2,
                "appearances": {
                    "light": {"seed": {"canvas": "#FFFFFF", "ink": "#222222", "accent": "#334488"}},
                    "dark": {"seed": {"canvas": "#111111", "ink": "#EEEEEE", "accent": "#99BBFF"}}
                },
                "overrides": [{"families": ["flowchart"], "appearance": "dark"}]
            });
            input.pointer_mut(pointer).unwrap()["roles"] = json!({(role): {
                "kind": "linear_gradient", "stops": [
                    {"offset": 0, "color": "#FFFFFF"}, {"offset": 1, "color": "#000000"}
                ]
            }});
            let error = compiler
                .compile_json(input.to_string().as_bytes(), Some(Appearance::Light))
                .unwrap_err();
            let path = format!("{layer}.{role}");
            assert_eq!(error.path(), Some(path.as_str()), "{error}");
            assert!(
                error.to_string().contains("only canvas supports gradients"),
                "{error}"
            );
        }
    }
}

#[cfg(not(feature = "presets"))]
#[test]
fn expansion_uses_the_compiler_error_when_presets_are_disabled() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(br#"{"schema_version":2,"extends":"studio"}"#)
        .unwrap();
    let compile_error = compiler.compile(&document, None).unwrap_err();
    let expand_error = document.expand().unwrap_err();
    assert_eq!(expand_error.path(), Some("extends"));
    assert_eq!(expand_error.to_string(), compile_error.to_string());
}

#[test]
fn duplicate_keys_keep_the_sdk_diagnostic_and_track_nested_objects() {
    let compiler = ThemeCompiler::new();
    let error = compiler
        .parse_json(b"{\n  \"schema_version\": 2,\n  \"schema_version\": 2\n}")
        .unwrap_err();
    assert_eq!(error.path(), Some("."));
    assert_eq!((error.line(), error.column()), (Some(3), Some(18)));
    assert_eq!(
        error.to_string(),
        "duplicate key `schema_version` at line 3 column 18"
    );

    for (input, path, key) in [
        (
            r#""roles":{"canvas":{"stops":[{"offset":0,"\u006fffset":1}],"kind":"linear_gradient"}}"#,
            "roles.canvas.stops[0]",
            "offset",
        ),
        (
            r##""roles":{"surface.node":"transparent","surface.node":"#112233"}"##,
            "roles",
            "surface.node",
        ),
        (
            r#""appearances":{"light":{"canvas":{"textures":[{"step_px":16,"kind":"grid","kind":"dots"}]}}}"#,
            "appearances.light.canvas.textures[0]",
            "kind",
        ),
        (
            r#""form":{"elevation":{"layers":[{"dx":1,"dx":2}],"kind":"layered_stack"}}"#,
            "form.elevation.layers[0]",
            "dx",
        ),
    ] {
        let input = format!(r#"{{"schema_version":2,{input}}}"#);
        let error = compiler.parse_json(input.as_bytes()).unwrap_err();
        assert_eq!(error.path(), Some(path), "{error}");
        assert!(
            error
                .to_string()
                .starts_with(&format!("duplicate key `{key}`")),
            "{error}"
        );
    }
}

#[test]
fn malformed_nested_values_keep_original_paths_and_coordinates() {
    let compiler = ThemeCompiler::new();
    for (input, path, column) in [
        (r#""extends": ]"#, "extends", 14),
        (
            r#""roles":{"canvas":{"stops":[{"offset": ?}],"kind":"linear_gradient"}}"#,
            "roles.canvas.stops[0].offset",
            42,
        ),
        (
            r#""form":{"elevation":{"layers":[{"dx":1,"dy": !}],"kind":"layered_stack"}}"#,
            "form.elevation.layers[0].dy",
            48,
        ),
    ] {
        let input = format!("{{\n  \"schema_version\": 2,\n  {input}\n}}");
        let error = compiler.parse_json(input.as_bytes()).unwrap_err();
        assert_eq!(error.path(), Some(path), "{error}");
        assert_eq!((error.line(), error.column()), (Some(3), Some(column)));
        assert!(error.to_string().starts_with("expected value"), "{error}");
    }
}

#[test]
fn tagged_objects_reject_extras_nulls_and_missing_required_fields() {
    let compiler = ThemeCompiler::new();
    for (texture, message) in [
        (
            r#"{"kind":"grid","step_px":16,"unexpected":true}"#,
            "unknown field `unexpected`",
        ),
        (
            r#"{"kind":"grid","step_px":16,"radius_px":1}"#,
            "unknown field `radius_px`",
        ),
        (
            r#"{"kind":"none","opacity":0.2}"#,
            "unknown field `opacity`",
        ),
        (
            r#"{"color":null,"step_px":16,"kind":"grid"}"#,
            "invalid type: null",
        ),
        (r#"{"kind":"radial_wash"}"#, "missing field `color`"),
    ] {
        let input = format!(
            r#"{{"schema_version":2,"appearances":{{"light":{{"canvas":{{"textures":[{texture}]}}}}}}}}"#
        );
        let error = compiler.parse_json(input.as_bytes()).unwrap_err();
        assert!(error.to_string().starts_with(message), "{input}: {error}");
    }
    for (effect, message) in [
        (
            r#"{"layers":[],"opacity":0.2,"kind":"layered_stack"}"#,
            "unknown field `opacity`",
        ),
        (
            r#"{"layers":null,"kind":"layered_stack"}"#,
            "invalid type: null",
        ),
        (
            r##"{"kind":"glow","color":"#123456"}"##,
            "missing field `blur`",
        ),
    ] {
        let input = format!(r#"{{"schema_version":2,"form":{{"elevation":{effect}}}}}"#);
        let error = compiler.parse_json(input.as_bytes()).unwrap_err();
        assert!(error.to_string().starts_with(message), "{input}: {error}");
    }
}

#[test]
fn explicit_null_is_not_an_omitted_solid_role() {
    let error = ThemeCompiler::new()
        .parse_json(br#"{"schema_version":2,"roles":{"stroke.guide":null}}"#)
        .unwrap_err();
    assert_eq!(error.path(), Some("roles.stroke.guide"));
    assert!(error.to_string().contains("invalid type: null"), "{error}");
}

#[test]
fn document_fields_require_json_objects_at_the_schema_paths() {
    let compiler = ThemeCompiler::new();
    for (input, path) in [
        (json!(["", 2, "x", "X", "", "custom", "studio"]), "."),
        (
            json!({"schema_version": 2, "extends": "studio", "form": []}),
            "form",
        ),
        (
            json!({"schema_version": 2, "form": {"chart": [true]}}),
            "form.chart",
        ),
        (
            json!({"schema_version": 2, "appearances": {"light": {"seed": []}}}),
            "appearances.light.seed",
        ),
        (
            json!({"schema_version": 2, "overrides": [[["pie"]]]}),
            "overrides[0]",
        ),
        (
            json!({"schema_version": 2, "roles": {"canvas": {
                "kind": "linear_gradient", "stops": [[0, "#FFFFFF"], [1, "#000000"]]
            }}}),
            "roles.canvas.stops[0]",
        ),
        (
            json!({"schema_version": 2, "form": {"elevation": {
                "kind": "layered_stack", "layers": [[1, 2, 0, "#000000"]]
            }}}),
            "form.elevation.layers[0]",
        ),
    ] {
        let encoded = input.to_string();
        assert!(
            serde_json::from_str::<ThemeDocumentV2>(&encoded).is_err(),
            "{input}"
        );
        let error = compiler.parse_json(encoded.as_bytes()).unwrap_err();
        assert_eq!(error.path(), Some(path), "{input}: {error}");
        assert!(
            error.to_string().contains("expected a JSON object"),
            "{error}"
        );
        assert_eq!(error.line(), Some(1));
    }
}

#[test]
fn document_enums_require_strings_at_the_schema_paths() {
    let compiler = ThemeCompiler::new();
    for (field, spelling, path) in [
        (
            r#""default_appearance": VALUE"#,
            "dark",
            "default_appearance",
        ),
        (r#""category": VALUE"#, "reading", "category"),
        (
            r#""typography": {"body_family": VALUE}"#,
            "sans",
            "typography.body_family",
        ),
        (
            r#""typography": {"title_family": VALUE}"#,
            "serif",
            "typography.title_family",
        ),
        (
            r#""typography": {"code_family": VALUE}"#,
            "mono",
            "typography.code_family",
        ),
        (r#""form": {"density": VALUE}"#, "compact", "form.density"),
        (
            r#""form": {"edge_style": VALUE}"#,
            "orthogonal",
            "form.edge_style",
        ),
        (
            r#""form": {"marker_style": VALUE}"#,
            "open",
            "form.marker_style",
        ),
        (
            r#""form": {"edge_label_bg": VALUE}"#,
            "transparent",
            "form.edge_label_bg",
        ),
        (
            r#""overrides": [{"families": ["flowchart"], "appearance": VALUE}]"#,
            "light",
            "overrides[0].appearance",
        ),
        (
            r##""roles": {"canvas": {"kind": VALUE, "stops": [
                {"offset": 0, "color": "#FFFFFF"}, {"offset": 1, "color": "#EEEEEE"}
            ]}}"##,
            "linear_gradient",
            "roles.canvas.kind",
        ),
    ] {
        let document = |value: &str| {
            let field = field.replace("VALUE", value);
            format!("{{\n  \"schema_version\": 2,\n  {field}\n}}")
        };
        let valid = document(&json!(spelling).to_string());
        assert_eq!(
            compiler.parse_json(valid.as_bytes()).unwrap(),
            serde_json::from_str::<ThemeDocumentV2>(&valid).unwrap()
        );

        let invalid = document(&json!({(spelling): null}).to_string());
        assert!(serde_json::from_str::<ThemeDocumentV2>(&invalid).is_err());
        assert!(
            serde_json::from_value::<ThemeDocumentV2>(serde_json::from_str(&invalid).unwrap())
                .is_err()
        );
        let error = compiler.parse_json(invalid.as_bytes()).unwrap_err();
        assert_eq!(error.path(), Some(path), "{error}");
        assert_eq!(error.line(), Some(3));
        assert!(error.to_string().contains("expected a string"), "{error}");
    }
}

#[test]
fn unknown_enum_spelling_keeps_the_source_diagnostic() {
    let error = ThemeCompiler::new()
        .parse_json(
            b"{\n  \"schema_version\": 2,\n  \"typography\": {\"title_family\": \"SERIF\"}\n}",
        )
        .unwrap_err();
    assert_eq!(error.path(), Some("typography.title_family"));
    assert_eq!((error.line(), error.column()), (Some(3), Some(40)));
    assert_eq!(
        error.to_string(),
        "unknown variant `SERIF`, expected one of `sans`, `serif`, `mono` at line 3 column 40"
    );
}

#[test]
fn role_and_family_typos_point_to_the_authored_field() {
    let compiler = ThemeCompiler::new();
    for (location, document) in [
        (
            "roles",
            r##"{"schema_version":2,"roles":{"text.titel":"#abc"}}"##,
        ),
        (
            "appearances.light.roles",
            r##"{"schema_version":2,"appearances":{"light":{"roles":{"text.titel":"#abc"}}}}"##,
        ),
        (
            "overrides[0].roles",
            r##"{"schema_version":2,"overrides":[{"families":["sequence"],"roles":{"text.titel":"#abc"}}]}"##,
        ),
    ] {
        let error = compiler.parse_json(document.as_bytes()).unwrap_err();
        assert_eq!(
            error.path(),
            Some(format!("{location}.text.titel").as_str())
        );
        assert_eq!(error.line(), Some(1));
        assert!(
            error.to_string().contains("Did you mean `text.title`?"),
            "{error}"
        );
    }

    let error = compiler
        .compile_json(
            br##"{
        "schema_version":2,"seed":{"canvas":"#fff","ink":"#111","accent":"#246"},
        "appearances":{"light":{}},
        "overrides":[{"families":["gantt","sequnce"]}]
    }"##,
            None,
        )
        .unwrap_err();
    assert_eq!(error.path(), Some("overrides[0].families[1]"));
    assert!(error.to_string().contains("Did you mean `sequence`?"));
}

#[test]
fn standalone_appearances_inherit_shared_seed_colors() {
    let compiler = ThemeCompiler::new();
    let input = br##"{
        "schema_version":2,
        "seed":{"canvas":"transparent","ink":"#123","accent":"#2266AAff"},
        "appearances":{"light":{},"dark":{"seed":{"ink":"#EeEf","accent":"#9cf"}}}
    }"##;
    let document = compiler.parse_json(input).unwrap();
    assert_eq!(
        compiler.available_appearances(&document).unwrap(),
        [Appearance::Light, Appearance::Dark]
    );
    for (appearance, ink, info) in [
        (Appearance::Light, "#112233", "#2266AA"),
        (Appearance::Dark, "#EEEEEE", "#99CCFF"),
    ] {
        let theme = compiler.compile(&document, Some(appearance)).unwrap();
        assert_eq!(theme.roles().canvas.first_color(), Color::TRANSPARENT);
        assert_eq!(theme.roles().text_primary.to_string(), ink);
        assert_eq!(theme.roles().status_info.to_string(), info);
    }

    let missing = br##"{
        "schema_version":2,"seed":{"canvas":"transparent","ink":"#123"},
        "appearances":{"light":{"seed":{"accent":"#2266AA"}},"dark":{}}
    }"##;
    let error = compiler
        .compile_json(missing, Some(Appearance::Dark))
        .unwrap_err();
    assert_eq!(error.path(), Some("appearances.dark.seed"));
}

#[test]
fn tagged_object_kinds_accept_strings_and_reject_integer_tags() {
    let compiler = ThemeCompiler::new();

    for texture in [
        r#"{"kind":"none"}"#,
        r#"{"kind":"grid","step_px":16}"#,
        r#"{"kind":"dots","step_px":12,"radius_px":1.5}"#,
        r#"{"kind":"ruled","line_height_px":24}"#,
        r#"{"kind":"fibers","angle_deg":45,"cross":true}"#,
        r#"{"kind":"scanlines","step_px":4}"#,
        r##"{"kind":"radial_wash","color":"#123456"}"##,
    ] {
        let input = format!(
            r#"{{"schema_version":2,"appearances":{{"light":{{"canvas":{{"textures":[{texture}]}}}}}}}}"#
        );
        let document = compiler.parse_json(input.as_bytes()).unwrap();
        assert_eq!(
            document,
            serde_json::from_str::<ThemeDocumentV2>(&input).unwrap()
        );
        let encoded = serde_json::to_vec(&document).unwrap();
        assert_eq!(document, compiler.parse_json(&encoded).unwrap());
    }

    for effect in [
        r##"{"kind":"layered_stack","layers":[{"dx":1,"dy":2,"color":"#000000"}]}"##,
        r##"{"kind":"glow","color":"#123456","blur":2}"##,
    ] {
        let input = format!(r#"{{"schema_version":2,"form":{{"elevation":{effect}}}}}"#);
        let document = compiler.parse_json(input.as_bytes()).unwrap();
        assert_eq!(
            document,
            serde_json::from_str::<ThemeDocumentV2>(&input).unwrap()
        );
        let encoded = serde_json::to_vec(&document).unwrap();
        assert_eq!(document, compiler.parse_json(&encoded).unwrap());
    }

    for (input, path) in [
        (
            r#"{"schema_version":2,"appearances":{"light":{"canvas":{"textures":[{"kind":0}]}}}}"#,
            "appearances.light.canvas.textures[0].kind",
        ),
        (
            r#"{"schema_version":2,"appearances":{"light":{"canvas":{"textures":[{"kind":1,"step_px":16}]}}}}"#,
            "appearances.light.canvas.textures[0].kind",
        ),
        (
            r#"{"schema_version":2,"appearances":{"light":{"canvas":{"textures":[{"kind":{"grid":null},"step_px":16}]}}}}"#,
            "appearances.light.canvas.textures[0].kind",
        ),
        (
            r##"{"schema_version":2,"form":{"elevation":{"kind":0,"layers":[{"dx":1,"dy":2,"color":"#000000"}]}}}"##,
            "form.elevation.kind",
        ),
        (
            r##"{"schema_version":2,"form":{"elevation":{"kind":1,"color":"#123456","blur":2}}}"##,
            "form.elevation.kind",
        ),
        (
            r##"{"schema_version":2,"appearances":{"light":{"elevation":{"kind":1,"color":"#123456","blur":2}}}}"##,
            "appearances.light.elevation.kind",
        ),
        (
            r##"{"schema_version":2,"overrides":[{"families":["flowchart"],"elevation":{"kind":0,"layers":[{"dx":1,"dy":2,"color":"#000000"}]}}]}"##,
            "overrides[0].elevation.kind",
        ),
        (
            r##"{"schema_version":2,"form":{"elevation":{"kind":{"glow":null},"color":"#123456","blur":2}}}"##,
            "form.elevation.kind",
        ),
    ] {
        assert!(
            serde_json::from_str::<ThemeDocumentV2>(input).is_err(),
            "{input}"
        );
        assert!(
            serde_json::from_value::<ThemeDocumentV2>(serde_json::from_str(input).unwrap())
                .is_err(),
            "{input}"
        );
        let error = compiler.parse_json(input.as_bytes()).unwrap_err();
        assert_eq!(error.path(), Some(path), "{input}: {error}");
        assert!(
            error.to_string().contains("expected a string"),
            "{input}: {error}"
        );
    }
}

#[test]
fn trailing_input_is_rejected_after_a_valid_document() {
    let error = ThemeCompiler::new()
        .parse_json(b"{\"schema_version\": 2}\n[]")
        .unwrap_err();
    assert_eq!(error.path(), Some("."));
    assert_eq!((error.line(), error.column()), (Some(2), Some(1)));
    assert!(error.to_string().starts_with("trailing characters"));
}
