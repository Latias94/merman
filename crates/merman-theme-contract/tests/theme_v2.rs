use merman_theme_contract::v2::{
    Appearance, BuiltinPreset, Color, ContrastGrade, Elevation, MAX_FAMILIES_PER_OVERRIDE,
    MAX_FAMILY_OVERRIDES, Paint, ResolvedThemeV2, THEME_FAMILY_IDS, ThemeCompiler, ThemeNotice,
};
use serde_json::{Value, json};

#[path = "support/preset_signature.rs"]
mod preset_signature;
use preset_signature::{MIN_PERCEPTUAL_OKLAB_DELTA, PaletteSignature};

#[test]
fn graphics_contrast_checks_and_fixes_roles_in_the_selected_appearance() {
    let input = br##"{
        "schema_version":2,"extends":"studio",
        "roles":{
            "stroke.connector":"#DDDDDD","stroke.border":"#DDDDDD",
            "status.info":"#DDDDDD","status.success":"#DDDDDD",
            "status.warn":"#DDDDDD","status.danger":"#DDDDDD"
        },
        "overrides":[{"families":["gantt"],"appearance":"light","roles":{"stroke.connector":"#EEEEEE"}}]
    }"##;
    let compiler = ThemeCompiler::new();
    let document = compiler.parse_json(input).unwrap();
    let appearance = Some(Appearance::Light);
    let before = compiler.compile(&document, appearance).unwrap();
    let sibling = compiler.compile(&document, Some(Appearance::Dark)).unwrap();
    let rows = before.detailed_contrast_rows();
    assert!(before.contrast_rows().iter().all(|row| rows.contains(row)));
    let roles = [
        "stroke.connector",
        "stroke.border",
        "status.info",
        "status.success",
        "status.warn",
        "status.danger",
    ];
    for role in roles {
        for target in ["canvas", "surface.node", "surface.container"] {
            let row = rows
                .iter()
                .find(|row| row.foreground == role && row.background == target)
                .unwrap();
            assert!(row.ratio < 3.0, "{role} on {target}: {}", row.ratio);
            assert!(before.notices().iter().any(|notice| matches!(
                notice,
                ThemeNotice::LowContrast { foreground, background, ratio, minimum }
                    if foreground == role && *background == target && *ratio == row.ratio && *minimum == 3.0
            )));
        }
    }
    let family_connector = r#"family_overrides["gantt"].stroke.connector"#;
    assert!(before.notices().iter().any(|notice| matches!(
        notice, ThemeNotice::LowContrast { foreground, .. } if foreground == family_connector
    )));

    let strict = compiler.clone().with_strict_contrast(true);
    assert!(strict.compile(&document, appearance).is_err());
    let after = strict
        .clone()
        .with_auto_fix_contrast(true)
        .compile(&document, appearance)
        .unwrap();
    let fixed = document
        .apply_contrast_fix(&before, &after)
        .unwrap()
        .unwrap();
    let reopened = strict.compile(&fixed, appearance).unwrap();
    assert_eq!(reopened.roles(), after.roles());
    assert_eq!(reopened.family("gantt").roles, after.family("gantt").roles);
    let reopened_sibling = compiler.compile(&fixed, Some(Appearance::Dark)).unwrap();
    assert_eq!(reopened_sibling.roles(), sibling.roles());
}

#[test]
fn auto_fix_finds_connector_ink_between_light_and_dark_backgrounds() {
    let compiler = ThemeCompiler::new().with_strict_contrast(true);
    let document = compiler
        .parse_json(
            br##"{
                "schema_version":2,
                "seed":{"canvas":"#fff","ink":"#757575","accent":"#757575"},
                "appearances":{"light":{}},
                "roles":{
                    "surface.node":"#000","surface.container":"#fff",
                    "text.muted":"#757575",
                    "stroke.connector":"#ddd","stroke.border":"#757575",
                    "status.info":"#757575","status.success":"#757575",
                    "status.warn":"#757575","status.danger":"#757575"
                }
            }"##,
        )
        .unwrap();
    let failure = compiler.compile(&document, None).unwrap_err();
    assert_eq!(failure.path(), Some("stroke.connector"));

    let fixed = compiler
        .with_auto_fix_contrast(true)
        .compile(&document, None)
        .unwrap();
    let detailed = fixed.detailed_contrast_rows();
    for background in ["canvas", "surface.node", "surface.container"] {
        let row = detailed
            .iter()
            .find(|row| row.foreground == "stroke.connector" && row.background == background)
            .unwrap();
        assert!(row.ratio >= 3.0, "{background}: {}", row.ratio);
    }
}

#[test]
fn apply_contrast_fix_preserves_passing_family_ink_when_shared_ink_changes() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(
            br##"{
                "schema_version":2,
                "seed":{"canvas":"#fff","ink":"#111","accent":"#333"},
                "appearances":{"light":{},"dark":{"seed":{"canvas":"#111","ink":"#eee","accent":"#bbb"}}},
                "roles":{
                    "canvas":"#fff","surface.node":"#fff","surface.container":"#fff",
                    "stroke.connector":"#ddd"
                },
                "overrides":[{"families":["gantt"],"roles":{
                    "canvas":"#666","surface.node":"#666","surface.container":"#666"
                }}]
            }"##,
        )
        .unwrap();
    let appearance = Some(Appearance::Light);
    let before = compiler.compile(&document, appearance).unwrap();
    let authored = Color::parse("#ddd").unwrap();
    assert_eq!(before.roles().stroke_connector, authored);
    assert_eq!(before.family("gantt").roles.stroke_connector, authored);
    let strict = compiler.clone().with_strict_contrast(true);
    let after = strict
        .clone()
        .with_auto_fix_contrast(true)
        .compile(&document, appearance)
        .unwrap();
    assert_ne!(after.roles().stroke_connector, authored);
    assert_eq!(after.family("gantt").roles.stroke_connector, authored);

    let fixed = document
        .apply_contrast_fix(&before, &after)
        .unwrap()
        .unwrap();
    let reopened = strict.compile(&fixed, appearance).unwrap();
    assert_eq!(
        reopened.roles().stroke_connector,
        after.roles().stroke_connector
    );
    assert_eq!(reopened.family("gantt").roles.stroke_connector, authored);
    for roles in [reopened.roles(), &reopened.family("gantt").roles] {
        for background in [
            roles.canvas.first_color(),
            roles.surface_node,
            roles.surface_container,
        ] {
            assert!(roles.stroke_connector.contrast(background) >= 3.0);
        }
    }
    let dark = Some(Appearance::Dark);
    let sibling = compiler.compile(&document, dark).unwrap();
    let reopened_sibling = compiler.compile(&fixed, dark).unwrap();
    assert_eq!(sibling.roles(), reopened_sibling.roles());
    assert_eq!(
        sibling.family("gantt").roles,
        reopened_sibling.family("gantt").roles
    );
}

#[test]
fn apply_contrast_fix_preserves_passing_family_data_ink_when_shared_ink_changes() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(
            br##"{
                "schema_version":2,
                "seed":{"canvas":"#fff","ink":"#111","accent":"#333"},
                "appearances":{"light":{"data":{"ink":["#ddd","#ddd","#ddd","#ddd"]}}},
                "roles":{
                    "canvas":{
                        "kind":"linear_gradient",
                        "angle_deg":0,
                        "stops":[
                            {"offset":0.0,"color":"#000"},
                            {"offset":0.5,"color":"#000"},
                            {"offset":0.5,"color":"#fff"},
                            {"offset":1.0,"color":"#fff"}
                        ]
                    }
                },
                "overrides":[{"families":["xychart"],"roles":{"canvas":"#666"}}]
            }"##,
        )
        .unwrap();
    let before = compiler
        .compile(&document, Some(Appearance::Light))
        .unwrap();
    let after = compiler
        .clone()
        .with_auto_fix_contrast(true)
        .compile(&document, Some(Appearance::Light))
        .unwrap();
    let authored_ink = Color::parse("#ddd").unwrap();
    assert_ne!(after.data().ink[0], authored_ink);
    assert_eq!(after.family("xychart").data.ink[0], authored_ink);
    let fixed = document
        .apply_contrast_fix(&before, &after)
        .unwrap()
        .unwrap();
    let fixed_json = serde_json::to_value(&fixed).unwrap();
    assert_eq!(fixed_json["overrides"].as_array().unwrap().len(), 1);
    assert_eq!(
        fixed_json["overrides"][0]["data"]["ink"],
        json!(vec!["#DDDDDD"; 4])
    );
    let reopened = compiler.compile(&fixed, Some(Appearance::Light)).unwrap();
    assert_eq!(reopened.data().ink, after.data().ink);
    assert_eq!(
        reopened.family("xychart").data.ink,
        after.family("xychart").data.ink
    );
}

#[test]
fn family_data_merges_in_order_and_only_in_the_selected_appearance() {
    let compiler = ThemeCompiler::new();
    let document = compiler.parse_json(br##"{
        "schema_version": 2,
        "extends": "studio",
        "overrides": [
            {"families":["block","mindmap"],"data":{"fill":["#111","#222","#333","#444"],"fill_ink":"auto","pattern_encoding":true}},
            {"families":["block"],"appearance":"light","roles":{"canvas":"#eee"},"data":{"ink":["#111","#222","#333","#444"],"fill_ink":"#fdfdfd"}},
            {"families":["block"],"appearance":"light","data":{"fill_ink":"auto","pattern_encoding":false}}
        ]
    }"##).unwrap();
    for appearance in [Appearance::Light, Appearance::Dark] {
        let theme = compiler.compile(&document, Some(appearance)).unwrap();
        let expanded = compiler
            .compile(&document.clone().expand().unwrap(), Some(appearance))
            .unwrap();
        assert_eq!(json!(theme), json!(expanded));
        assert_eq!(theme.notices(), expanded.notices());
        let block = &theme.family("block").data;
        let mindmap = &theme.family("mindmap").data;
        assert_eq!(block.fill.len(), 4);
        assert_eq!(block.fill, mindmap.fill);
        assert_eq!(block.fill(0), Color::rgb(17, 17, 17));
        assert_eq!(block.fill_ink, mindmap.fill_ink);
        assert!(mindmap.pattern_encoding);
        assert_eq!(mindmap.ink, theme.data().ink);
        assert_ne!(block.fill, theme.data().fill);
        assert_eq!(&theme.family("state").data, theme.data());
        if appearance == Appearance::Light {
            assert!(!block.pattern_encoding);
            assert_eq!(block.ink, block.fill);
        } else {
            assert_eq!(block, mindmap);
        }
    }
}

#[test]
fn family_data_rejects_invalid_palettes_at_the_override_path() {
    let compiler = ThemeCompiler::new();
    for (data, path) in [
        (json!({"ink":vec!["#111"; 3]}), "overrides[0].data.ink"),
        (json!({"fill":vec!["#111"; 17]}), "overrides[0].data.fill"),
        (
            json!({"fill_ink":"#11223344"}),
            "overrides[0].data.fill_ink",
        ),
        (Value::Null, "overrides[0].data"),
        (json!({"extra":true}), "overrides[0].data.extra"),
    ] {
        let raw = json!({
            "schema_version":2,"extends":"studio",
            "overrides":[{"families":["block"],"data":data}]
        });
        let error = compiler
            .compile_json(raw.to_string().as_bytes(), None)
            .unwrap_err();
        assert_eq!(error.path(), Some(path), "{error}");
    }
}

#[test]
fn apply_contrast_fix_round_trips_family_ink_and_automatic_fill_ink() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(
            br##"{
        "schema_version":2,
        "extends":"studio",
        "overrides":[
            {"families":["block","mindmap"],"data":{
                "ink":["#eee","#eee","#eee","#eee"],
                "fill":["#223344","#eeeeff","#334455","#eeffee"],"fill_ink":"#fff",
                "pattern_encoding":true
            }},
            {"families":["block"],"appearance":"light","form":{"radius":8}}
        ]
    }"##,
        )
        .unwrap();
    let light = Some(Appearance::Light);
    let dark = Some(Appearance::Dark);
    let before = compiler.compile(&document, light).unwrap();
    let after = compiler
        .clone()
        .with_auto_fix_contrast(true)
        .with_strict_contrast(true)
        .compile(&document, light)
        .unwrap();
    assert_eq!(before.data(), after.data());
    assert_ne!(
        before.family("block").data.ink,
        after.family("block").data.ink
    );
    assert_ne!(
        before.family("block").data.fill_ink,
        after.family("block").data.fill_ink
    );
    let repaired = document
        .apply_contrast_fix(&before, &after)
        .unwrap()
        .unwrap();
    let encoded = serde_json::to_vec(&repaired).unwrap();
    let json: Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(json["overrides"][1]["data"]["fill_ink"], "auto");
    assert_eq!(json["overrides"][2]["families"], json!(["mindmap"]));
    assert_eq!(json["overrides"][2]["appearance"], "light");
    let reparsed = compiler.parse_json(&encoded).unwrap();
    let reopened = compiler
        .clone()
        .with_strict_contrast(true)
        .compile(&reparsed, light)
        .unwrap();
    for id in ["block", "mindmap"] {
        assert_eq!(reopened.family(id).data, after.family(id).data);
    }
    assert_eq!(
        compiler.compile(&reparsed, dark).unwrap(),
        compiler.compile(&document, dark).unwrap()
    );
}

#[test]
fn apply_contrast_fix_writes_explicit_fill_ink_when_uniform_preview_differs_from_auto() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(
            br##"{
                "schema_version":2,
                "extends":"studio",
                "form":{"chart":{"pie_opacity":1}},
                "appearances":{
                    "light":{
                        "data":{
                            "fill":["#eeb9b1","#a4d53b","#91cee8","#d5bbf0"],
                            "fill_ink":"#fff"
                        }
                    }
                }
            }"##,
        )
        .unwrap();
    let before = compiler
        .compile(&document, Some(Appearance::Light))
        .unwrap();
    let after = compiler
        .clone()
        .with_auto_fix_contrast(true)
        .compile(&document, Some(Appearance::Light))
        .unwrap();
    let expected_ink = after.data().fill_ink(0);
    assert!(after.data().fill_ink.iter().all(|&c| c == expected_ink));
    assert_ne!(expected_ink, Color::parse("#FFFFFF").unwrap());
    let fixed = document
        .apply_contrast_fix(&before, &after)
        .unwrap()
        .expect("uniform fill_ink fix must be representable with explicit FillInk::Color");
    let reopened = compiler
        .clone()
        .with_strict_contrast(true)
        .compile(&fixed, Some(Appearance::Light))
        .unwrap();
    assert_eq!(reopened.data().fill_ink, after.data().fill_ink);
    assert_eq!(
        reopened.family("pie").data.fill_ink,
        after.family("pie").data.fill_ink
    );
    assert_eq!(
        compiler
            .compile(&document, Some(Appearance::Dark))
            .unwrap()
            .data()
            .fill_ink,
        compiler
            .compile(&fixed, Some(Appearance::Dark))
            .unwrap()
            .data()
            .fill_ink
    );
}

#[test]
fn apply_contrast_fix_keeps_fixed_fill_ink_even_when_it_matches_auto_on_the_default_canvas() {
    let compiler = ThemeCompiler::new().with_strict_contrast(true);
    let fixed_ink = Color::parse("#0F172A").unwrap();
    let host = Color::parse("#000000").unwrap();
    for family in ["flowchart", "block"] {
        let make_document = |fill_ink| {
            let data = json!({"fill": vec!["#54584AC0"; 4], "fill_ink": fill_ink});
            let mut document = json!({
                "schema_version": 2,
                "extends": "studio",
                "form": {"chart": {"pie_opacity": 1}},
                "appearances": {"light": {"seed": {"canvas": "#00000000"}}}
            });
            if family == "flowchart" {
                document["appearances"]["light"]["data"] = data;
            } else {
                document["overrides"] = json!([{"families": [family], "data": data}]);
            }
            compiler
                .parse_json(document.to_string().as_bytes())
                .unwrap()
        };
        let document = make_document("#10182B");
        let before = ThemeCompiler::new().compile(&document, None).unwrap();
        let preview = compiler
            .clone()
            .with_auto_fix_contrast(true)
            .compile(&document, None)
            .unwrap();
        let automatic = compiler.compile(&make_document("auto"), None).unwrap();
        let preview_family = preview.family(family);
        let automatic_family = automatic.family(family);
        assert_ne!(before.family(family).data.fill_ink(0), fixed_ink);
        assert_eq!(preview_family.data.fill_ink(0), fixed_ink);
        assert_eq!(automatic_family.data.fill_ink, preview_family.data.fill_ink);
        assert_ne!(
            automatic_family
                .data
                .fill_inks_for_export(&automatic_family.roles.canvas, 1.0, host)
                .unwrap()[0],
            fixed_ink
        );
        assert!(
            preview_family
                .data
                .fill_inks_for_export(&preview_family.roles.canvas, 1.0, host)
                .is_none()
        );

        let fixed = document
            .apply_contrast_fix(&before, &preview)
            .unwrap()
            .expect("fixed fill ink must round-trip as an explicit color");
        let reopened = compiler.compile(&fixed, None).unwrap();
        assert_eq!(reopened.family(family).data, preview_family.data);
        assert_eq!(
            reopened
                .family(family)
                .data
                .fill_ink_for_canvas(0, host, 1.0, Appearance::Light),
            fixed_ink
        );
    }
}

#[test]
fn canvas_polarity_notices_use_the_resolved_canvas_and_appearance() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(
            br##"{
        "schema_version":2,
        "seed":{"ink":"#777","accent":"#777"},
        "appearances":{
            "light":{"seed":{"canvas":"#151A24"}},
            "dark":{"seed":{"canvas":"#FAFBFC"}}
        },
        "overrides":[
            {"families":["gantt"],"appearance":"light","roles":{"canvas":"transparent"}},
            {"families":["requirement"],"appearance":"dark","roles":{"canvas":"#FFF"}}
        ]
    }"##,
        )
        .unwrap();
    for (appearance, family) in [
        (Appearance::Light, None),
        (Appearance::Dark, Some("requirement")),
    ] {
        let theme = compiler.compile(&document, Some(appearance)).unwrap();
        let notices = theme
            .notices()
            .iter()
            .filter_map(|notice| match notice {
                ThemeNotice::AppearancePolarityMismatch { appearance, family } => {
                    Some((*appearance, family.as_deref()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut expected = vec![(appearance, None)];
        if let Some(family) = family {
            expected.push((appearance, Some(family)));
        }
        assert_eq!(notices, expected);
    }
}

#[test]
fn builtin_presets_match_reference_colors_in_every_appearance() {
    let reference: Value =
        serde_json::from_str(include_str!("fixtures/preset-colors-v2.json")).unwrap();
    let reference = reference.as_object().unwrap();
    let compiler = ThemeCompiler::new().with_strict_contrast(true);
    let mut appearances = 0;

    assert_eq!(BuiltinPreset::ALL.len(), 21);
    for preset in BuiltinPreset::ALL {
        let document = preset.document().unwrap();
        assert_eq!(
            preset.supported_appearances(),
            document.appearances().collect::<Vec<_>>()
        );
        let implicit = compiler.compile(document, None).unwrap();
        assert_eq!(preset.default_appearance(), implicit.appearance());
        assert!(std::sync::Arc::ptr_eq(
            &compiler.compile_preset(*preset, None).unwrap(),
            &compiler
                .compile_preset(*preset, Some(preset.default_appearance()))
                .unwrap(),
        ));
        for &appearance in preset.supported_appearances() {
            appearances += 1;
            let key = format!("{preset}:{appearance}");
            let actual = compiler.compile_preset(*preset, Some(appearance)).unwrap();
            assert!(actual.notices().is_empty(), "{key}: {:?}", actual.notices());
            let expected = &reference[&key];
            assert_eq!(json!(actual.roles()), expected["roles"], "{key} roles");
            assert_eq!(json!(actual.data().ink), expected["ink"], "{key} ink");
            assert_eq!(json!(actual.data().fill), expected["fill"], "{key} fill");
            assert_eq!(
                json!(actual.data().fill_ink),
                expected["fill_ink"],
                "{key} fill ink"
            );
            assert_eq!(
                json!(actual.family("pie").data.fill_ink),
                expected["pie_fill_ink"],
                "{key} pie fill ink"
            );
        }
    }
    assert_eq!(appearances, 31);
    assert_eq!(appearances, reference.len());
}

#[test]
fn minimal_templates_expand_to_the_same_theme_in_every_preset_appearance() {
    let compiler = ThemeCompiler::new().with_strict_contrast(true);
    for &preset in BuiltinPreset::ALL {
        let template = preset.minimal_document();
        assert_eq!(
            serde_json::to_value(&template).unwrap(),
            json!({
                "$schema": "https://merman.dev/schemas/theme-v2.schema.json",
                "schema_version": 2,
                "extends": preset,
                "seed": {},
                "typography": {},
                "form": {}
            }),
        );
        let expanded = template.clone().expand().unwrap();
        assert_eq!(expanded.extends(), None);
        assert_eq!(
            preset.supported_appearances(),
            expanded.appearances().collect::<Vec<_>>()
        );
        let encoded = serde_json::to_vec(&expanded).unwrap();
        let decoded = compiler.parse_json(&encoded).unwrap();
        assert_eq!(decoded, expanded, "{preset}");
        for appearance in
            std::iter::once(None).chain(preset.supported_appearances().iter().copied().map(Some))
        {
            let expected = compiler.compile(&template, appearance).unwrap();
            let actual = compiler.compile(&decoded, appearance).unwrap();
            assert_eq!(json!(actual), json!(expected), "{preset}: {appearance:?}");
            assert_eq!(actual.notices(), expected.notices());
            assert_eq!(expected.family("flowchart").authored_features().bits(), 0);
            let builtin = compiler.compile_preset(preset, appearance).unwrap();
            assert_eq!(actual.contrast_rows(), builtin.contrast_rows(), "{preset}");
        }
    }
}

#[test]
fn expansion_keeps_layer_precedence_and_ordered_family_overrides() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(br##"{
            "schema_version": 2,
            "extends": "paper-cut",
            "id": "custom-paper",
            "default_appearance": "dark",
            "seed": {"accent": "#28619A"},
            "roles": {"text.muted": "#5A4A46"},
            "typography": {"base_size_px": 16},
            "form": {"elevation": "flat", "chart": {"line_markers": false}},
            "appearances": {
                "light": {"canvas": {"padding_px": 6}, "data": {"fill_ink": "auto"}},
                "dark": {
                    "seed": {"canvas": "#121822", "ink": "#EFF2F8", "accent": "#74ADEF"},
                    "roles": {"text.muted": "#B0C4D4"},
                    "elevation": {"kind": "glow", "color": "#2288FF", "blur": 4}
                }
            },
            "overrides": [
                {"families": ["pie"], "form": {"chart": {"pie_opacity": 0.9}}},
                {"families": ["pie"], "appearance": "light", "form": {"chart": {"pie_opacity": 0.8}}}
            ]
        }"##)
        .unwrap();
    let expanded = document.clone().expand().unwrap();
    let encoded = serde_json::to_vec(&expanded).unwrap();
    let light = compiler
        .compile_json(&encoded, Some(Appearance::Light))
        .unwrap();
    let dark = compiler.compile_json(&encoded, None).unwrap();
    assert_eq!(
        json!(light),
        json!(
            compiler
                .compile(&document, Some(Appearance::Light))
                .unwrap()
        )
    );
    assert_eq!(
        json!(dark),
        json!(compiler.compile(&document, None).unwrap())
    );

    assert_eq!(dark.id(), Some("custom-paper"));
    assert_eq!(dark.appearance(), Appearance::Dark);
    assert_eq!(json!(dark.roles().status_info), "#74ADEF");
    assert_eq!(json!(dark.roles().text_muted), "#B0C4D4");
    assert!(matches!(dark.elevation(), Elevation::Glow { .. }));
    assert_eq!(dark.family("pie").form.chart.pie_opacity, 0.9);
    assert_eq!(json!(light.roles().status_info), "#28619A");
    assert_eq!(json!(light.roles().text_muted), "#5A4A46");
    assert_eq!(light.elevation(), &Elevation::Flat);
    assert_eq!(light.canvas().padding_px, 6.0);
    assert_eq!(light.canvas().textures.len(), 1);
    assert_eq!(light.typography().base_size_px, 16.0);
    assert_eq!(light.form().chart.bar_radius, 3.0);
    assert!(!light.form().chart.line_markers);
    assert_eq!(light.family("pie").form.chart.pie_opacity, 0.8);
}

#[test]
fn extends_merges_fields_and_applies_shared_seed_to_each_appearance() {
    let compiler = ThemeCompiler::new();
    let patch = br##"{
        "schema_version": 2,
        "extends": "studio",
        "seed": { "accent": "#B42318" },
        "typography": { "base_size_px": 16 },
        "form": { "chart": { "line_markers": false } },
        "appearances": { "dark": { "seed": { "surface": "#18202F" } } }
    }"##;
    for appearance in [Appearance::Light, Appearance::Dark] {
        let base = compiler
            .compile_preset(BuiltinPreset::Studio, Some(appearance))
            .unwrap();
        let resolved = compiler.compile_json(patch, Some(appearance)).unwrap();
        assert_eq!(resolved.appearance(), appearance);
        assert_eq!(json!(resolved.roles().status_info), "#B42318");
        assert_eq!(resolved.roles().canvas, base.roles().canvas);
        assert_eq!(resolved.typography().mono, base.typography().mono);
        assert_eq!(resolved.typography().base_size_px, 16.0);
        assert_eq!(resolved.form().radius, base.form().radius);
        assert!(resolved.form().chart.gridlines);
        assert!(!resolved.form().chart.line_markers);
        assert_eq!(resolved.data().ink, base.data().ink);
    }
    let dark = compiler
        .compile_json(patch, Some(Appearance::Dark))
        .unwrap();
    assert_eq!(json!(dark.roles().surface_node), "#18202F");
}

#[test]
fn appearance_seed_and_roles_override_the_same_documents_shared_values() {
    let document = br##"{
        "schema_version": 2,
        "extends": "studio",
        "seed": { "canvas": "#FFFFFF", "accent": "#334466" },
        "roles": { "stroke.guide": "#445566" },
        "appearances": { "dark": {
            "seed": { "canvas": "#101820" },
            "roles": { "stroke.guide": "#CCDDEE" }
        } }
    }"##;
    let compiler = ThemeCompiler::new();
    let light = compiler
        .compile_json(document, Some(Appearance::Light))
        .unwrap();
    let dark = compiler
        .compile_json(document, Some(Appearance::Dark))
        .unwrap();
    assert_eq!(json!(light.roles().canvas), "#FFFFFF");
    assert_eq!(json!(dark.roles().canvas), "#101820");
    assert_eq!(json!(light.roles().stroke_guide), "#445566");
    assert_eq!(json!(dark.roles().stroke_guide), "#CCDDEE");
    assert_eq!(json!(dark.roles().status_info), "#334466");
}

#[test]
fn unassigned_surface_ink_uses_the_final_paints_and_is_opaque() {
    let document = br##"{
        "schema_version": 2,
        "appearances": { "dark": { "seed": {
            "canvas": "#00000000", "ink": "#FFFFFF", "accent": "#FFFFFF",
            "callout": "#FFFFFF"
        } } },
        "roles": { "surface.emphasis": "#FFFFFF" },
        "overrides": [
            { "families": ["sequence"], "roles": {
                "surface.callout": "#00000080", "surface.emphasis": "#00000080"
            } },
            { "families": ["flowchart"], "roles": { "text.callout": "#123456" } }
        ]
    }"##;
    let theme = ThemeCompiler::new().compile_json(document, None).unwrap();
    let roles = theme.roles();
    assert_eq!(json!(roles.canvas), "#00000000");
    assert_eq!(roles.text_callout, Color::rgb(0, 0, 0));
    assert_eq!(roles.text_on_emphasis, Color::rgb(0, 0, 0));
    let sequence = &theme.family("sequence").roles;
    assert_eq!(sequence.text_callout, Color::rgb(255, 255, 255));
    assert_eq!(sequence.text_on_emphasis, Color::rgb(255, 255, 255));
    assert_eq!(
        theme.family("flowchart").roles.text_callout,
        Color::rgb(18, 52, 86)
    );
}

#[test]
fn json_errors_keep_paths_and_source_locations() {
    let compiler = ThemeCompiler::new();
    let duplicate =
        b"{\n  \"schema_version\": 2,\n  \"form\": {\"radius\": 6, \"\\u0072adius\": 8}\n}";
    let error = compiler.compile_json(duplicate, None).unwrap_err();
    assert!(error.to_string().contains("duplicate"));
    assert!(error.line().is_some_and(|line| line == 3));
    assert!(error.path().is_some_and(|path| path.contains("form")));

    let invalid = b"{\n  \"schema_version\": 2,\n  \"extends\": \"studio\",\n  \"seed\": { \"accent\": \"#ABCDE\" }\n}";
    let error = compiler.compile_json(invalid, None).unwrap_err();
    assert_eq!(error.line(), Some(4));
    assert!(error.column().is_some_and(|column| column > 0));
    assert_eq!(error.path(), Some("seed.accent"));
}

#[test]
fn rejects_invalid_documents_and_unavailable_appearances() {
    let compiler = ThemeCompiler::new();
    for document in [
        json!({"schema_version": 1, "extends": "studio"}),
        json!({"schema_version": 2}),
        json!({"schema_version": 2, "id": "self", "extends": "self"}),
        json!({"schema_version": 2, "extends": "blueprint", "default_appearance": "light"}),
        json!({"schema_version": 2, "appearances": {"light": {"seed": {"canvas": "#FFFFFF", "ink": "#111111"}}}}),
        json!({"schema_version": 2, "extends": "studio", "mermaid": {}}),
        json!({"schema_version": 2, "extends": "studio", "form": {"radius": 25}}),
        json!({"schema_version": 2, "extends": "studio", "form": {"radius": null}}),
        json!({"schema_version": 2, "extends": "studio", "form": {"elevation": {"kind": "glow", "color": "#00FFFF", "blur": 20}}}),
    ] {
        assert!(
            compiler
                .compile_json(document.to_string().as_bytes(), None)
                .is_err(),
            "accepted {document}"
        );
    }
    assert!(
        compiler
            .compile_preset(BuiltinPreset::Blueprint, Some(Appearance::Light))
            .is_err()
    );
    assert!(
        compiler
            .with_max_bytes(10)
            .compile_json(br#"{"schema_version":2,"extends":"studio"}"#, None)
            .is_err()
    );
}

#[test]
fn a_custom_theme_reports_low_contrast_and_can_adjust_it() {
    let input = br##"{
      "schema_version": 2,
      "extends": "studio",
      "roles": { "text.muted": "#EEEEEE" }
    }"##;
    let compiler = ThemeCompiler::new();
    let original = compiler.compile_json(input, None).unwrap();
    assert!(original.notices().iter().any(|notice| matches!(notice,
        ThemeNotice::LowContrast { foreground, .. } if foreground == "text.muted"
    )));
    assert!(
        compiler
            .clone()
            .with_strict_contrast(true)
            .compile_json(input, None)
            .is_err()
    );
    let fixed = compiler
        .with_strict_contrast(true)
        .with_auto_fix_contrast(true)
        .compile_json(input, None)
        .unwrap();
    assert!(fixed.notices().iter().any(|notice| matches!(notice,
        ThemeNotice::ContrastAdjusted { foreground, .. } if foreground == "text.muted"
    )));
    assert_ne!(original.roles().text_muted, fixed.roles().text_muted);
}

#[test]
fn family_contrast_reports_inherited_notices_once() {
    let shared = json!({
        "schema_version": 2,
        "extends": "studio",
        "roles": {"text.muted": "#EEEEEE"}
    });
    let mut overridden = shared.clone();
    overridden["overrides"] = json!([
        {"families": ["flowchart"], "form": {"radius": 12}},
        {"families": ["state"], "typography": {"base_size_px": 18}}
    ]);
    for auto_fix in [false, true] {
        let compiler = ThemeCompiler::new().with_auto_fix_contrast(auto_fix);
        let shared = compiler
            .compile_json(shared.to_string().as_bytes(), None)
            .unwrap();
        let overridden = compiler
            .compile_json(overridden.to_string().as_bytes(), None)
            .unwrap();
        assert_eq!(shared.notices().len(), if auto_fix { 1 } else { 2 });
        assert_eq!(overridden.notices(), shared.notices());
        for family in ["flowchart", "state"] {
            assert_eq!(overridden.family(family).roles, *shared.roles());
            assert_eq!(overridden.family(family).data, *shared.data());
        }
        assert_eq!(overridden.family("flowchart").form.radius, 12.0);
        assert_eq!(overridden.family("state").typography.base_size_px, 18.0);
    }
}

#[test]
fn family_contrast_recomputes_adjustments_and_keeps_authored_titles() {
    let document = br##"{
        "schema_version": 2,
        "extends": "studio",
        "roles": {
            "canvas": "#FFFFFF", "surface.node": "#FFFFFF", "surface.container": "#FFFFFF",
            "text.primary": "#EEEEEE", "text.title": "#CCCCCC"
        },
        "overrides": [
            {"families": ["flowchart"], "roles": {
                "canvas": "#000000", "surface.node": "#000000", "surface.container": "#000000"
            }},
            {"families": ["class"], "roles": {
                "surface.callout": "#713F12", "text.title": "#112233"
            }}
        ]
    }"##;
    let resolved = ThemeCompiler::new()
        .with_auto_fix_contrast(true)
        .compile_json(document, None)
        .unwrap();
    let flowchart = &resolved.family("flowchart").roles;
    assert_eq!(flowchart.text_primary, Color::rgb(238, 238, 238));
    assert_eq!(flowchart.text_title, Color::rgb(204, 204, 204));
    assert_ne!(flowchart.text_primary, resolved.roles().text_primary);
    assert_ne!(flowchart.text_title, resolved.roles().text_title);

    let class = &resolved.family("class").roles;
    assert_eq!(class.text_title, Color::rgb(17, 34, 51));
    assert_eq!(class.text_primary, resolved.roles().text_primary);
    assert_ne!(class.text_callout, resolved.roles().text_callout);
    assert!(resolved.notices().iter().any(|notice| matches!(notice,
        ThemeNotice::ContrastAdjusted { foreground, color }
            if foreground == "family_overrides[\"class\"].text.callout"
                && *color == class.text_callout
    )));
    assert!(!resolved.notices().iter().any(|notice| matches!(notice,
        ThemeNotice::ContrastAdjusted { foreground, .. }
            if foreground == "family_overrides[\"class\"].text.primary"
    )));
}

#[test]
fn family_contrast_reports_changed_inputs_even_at_the_same_ratio() {
    let mut document = json!({
        "schema_version": 2,
        "extends": "studio",
        "roles": {"text.callout": "#00000000"},
        "overrides": [{"families": ["sequence"], "roles": {"surface.callout": "#FFFFFF"}}]
    });
    let compiler = ThemeCompiler::new();
    let resolved = compiler
        .compile_json(document.to_string().as_bytes(), None)
        .unwrap();
    let inherited_fail = json!({
        "kind": "low_contrast", "foreground": "text.callout", "background": "surface.callout",
        "ratio": 1.0, "minimum": 4.5
    });
    let mut family_fail = inherited_fail.clone();
    family_fail["foreground"] = json!("family_overrides[\"sequence\"].text.callout");
    assert_eq!(
        json!(resolved.notices()),
        json!([inherited_fail, family_fail])
    );

    let strict = compiler.with_strict_contrast(true);
    let error = strict
        .compile_json(document.to_string().as_bytes(), None)
        .unwrap_err();
    assert_eq!(error.path(), Some("text.callout"));
    document.as_object_mut().unwrap().remove("roles");
    document["overrides"][0]["roles"]["text.callout"] = json!("#FFFFFF");
    let error = strict
        .compile_json(document.to_string().as_bytes(), None)
        .unwrap_err();
    assert_eq!(
        error.path(),
        Some("family_overrides[\"sequence\"].text.callout")
    );
    assert_eq!((error.line(), error.column()), (None, None));
}

#[test]
fn family_contrast_uses_pie_slice_opacity_even_without_a_stored_override() {
    let mut document = json!({
        "schema_version": 2,
        "extends": "studio",
        "form": {"chart": {"pie_opacity": 0.65}},
        "appearances": {"light": {"data": {
            "fill": ["#444444", "#444444", "#444444", "#444444"], "fill_ink": "#FFFFFF"
        }}}
    });
    let compiler = ThemeCompiler::new();
    let foreground = "family_overrides[\"pie\"].data.fill_ink[0]";
    for explicit in [false, true] {
        if explicit {
            document["form"]["chart"]["pie_opacity"] = json!(1.0);
            document["overrides"] = json!([
                {"families": ["pie"], "form": {"chart": {"pie_opacity": 0.65}}}
            ]);
        }
        let text = document.to_string();
        let resolved = compiler.compile_json(text.as_bytes(), None).unwrap();
        assert!(low_contrast(&resolved, foreground, "pie.data.fill") < 4.5);
        assert_eq!(
            resolved.family("pie").data.fill_ink,
            resolved.data().fill_ink
        );
        assert_eq!(json!(resolved).get("family_overrides").is_some(), explicit);
        let strict = compiler.clone().with_strict_contrast(true);
        assert_eq!(
            strict
                .compile_json(text.as_bytes(), None)
                .unwrap_err()
                .path(),
            Some(foreground)
        );
        let fixed = strict
            .with_auto_fix_contrast(true)
            .compile_json(text.as_bytes(), None)
            .unwrap();
        assert_eq!(fixed.data().fill_ink(0), Color::rgb(255, 255, 255));
        assert_ne!(
            fixed.family("pie").data.fill_ink(0),
            fixed.data().fill_ink(0)
        );
        assert!(fixed.notices().iter().any(|notice| matches!(notice,
            ThemeNotice::ContrastAdjusted { foreground: name, color }
                if name == foreground && *color == fixed.family("pie").data.fill_ink(0)
        )));
    }

    document["overrides"][0]["form"]["chart"]["pie_opacity"] = json!(1.0);
    document["appearances"]["light"]["data"]["fill"][0] = json!("#FFFFFF");
    for auto_fix in [false, true] {
        let resolved = compiler
            .clone()
            .with_auto_fix_contrast(auto_fix)
            .compile_json(document.to_string().as_bytes(), None)
            .unwrap();
        assert_eq!(resolved.notices().len(), 1);
        assert_eq!(
            json!(resolved.notices())[0]["foreground"],
            "data.fill_ink[0]"
        );
        assert_eq!(
            resolved.family("pie").data.fill_ink,
            resolved.data().fill_ink
        );
    }
}

#[test]
fn contrast_checks_between_canvas_stops_and_through_translucent_surfaces() {
    let input = br##"{
        "schema_version": 2,
        "extends": "studio",
        "roles": {
            "canvas": {"kind": "linear_gradient", "angle_deg": 90, "stops": [
                {"offset": 0, "color": "#FF0000"}, {"offset": 1, "color": "#008A00"}
            ]},
            "surface.node": "#00000040",
            "text.primary": "#000000",
            "text.muted": "#000000",
            "text.title": "#000000"
        },
        "form": {"chart": {"pie_opacity": 0.8}},
        "appearances": {"light": {"data": {
            "ink": ["#000000", "#000000", "#000000", "#000000"],
            "fill": ["#00000050", "#FFFFFF", "#FFFFFF", "#FFFFFF"],
            "fill_ink": "#000000"
        }}}
    }"##;
    let compiler = ThemeCompiler::new();
    let theme = compiler.compile_json(input, None).unwrap();
    let ratio = low_contrast(&theme, "text.primary", "canvas");
    assert!((ratio - 2.75317).abs() < 0.001, "{ratio}");
    let shaded_ratio = low_contrast(&theme, "text.primary", "surface.node");
    assert!((shaded_ratio - 1.97468).abs() < 0.001, "{shaded_ratio}");
    let rows = theme.contrast_rows();
    assert_eq!(rows[0].ratio, ratio);
    assert_eq!(rows[1].ratio, shaded_ratio);
    let pie_row = rows
        .iter()
        .find(|row| row.background == "pie.data.fill")
        .unwrap();
    assert_eq!(pie_row.ratio, shaded_ratio);
    assert_eq!(
        low_contrast(
            &theme,
            "family_overrides[\"pie\"].data.fill_ink[0]",
            "pie.data.fill"
        ),
        shaded_ratio
    );

    let error = compiler
        .with_strict_contrast(true)
        .compile_json(input, None)
        .unwrap_err();
    assert_eq!(error.path(), Some("text.primary"));
    assert_eq!((error.line(), error.column()), (None, None));
    assert_eq!(
        error.to_string(),
        "text.primary on canvas has 2.75:1 contrast, below 4.5:1"
    );
}

#[test]
fn translucent_pie_slices_and_shared_fills_use_their_own_contrasting_ink() {
    let input = json!({
        "schema_version": 2,
        "extends": "studio",
        "form": {"chart": {"pie_opacity": 0.65}},
        "appearances": {"light": {"data": {
            "fill": ["#444444", "#444444", "#444444", "#444444"],
            "fill_ink": "auto"
        }}},
        "overrides": [{"families": ["mindmap"], "form": {"chart": {"pie_opacity": 0.8}}}]
    });
    let theme = ThemeCompiler::new()
        .with_strict_contrast(true)
        .compile_json(input.to_string().as_bytes(), None)
        .unwrap();
    let pie = theme.family("pie");
    let mindmap = theme.family("mindmap");
    let pie_background = pie
        .data
        .fill(0)
        .composite(pie.roles.canvas.first_color(), 0.65);
    assert!(pie.data.fill_ink(0).contrast(pie_background) >= 4.5);
    assert!(mindmap.data.fill_ink(0).contrast(mindmap.data.fill(0)) >= 4.5);
    assert_eq!(theme.data().fill_ink(0), mindmap.data.fill_ink(0));
    assert_ne!(pie.data.fill_ink(0), mindmap.data.fill_ink(0));
}

#[test]
fn automatic_pie_ink_uses_the_entire_canvas_gradient() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
              "schema_version": 2,
              "extends": "studio",
              "form": {"chart": {"pie_opacity": 0.65}},
              "roles": {"canvas": {"kind": "linear_gradient", "stops": [
                {"offset": 0, "color": "#FFFFFF"}, {"offset": 1, "color": "#000000"}
              ]}},
              "appearances": {"light": {"data": {
                "fill": ["#2C2C2C", "#2C2C2C", "#2C2C2C", "#2C2C2C"],
                "fill_ink": "auto"
              }}}
            }"##,
            None,
        )
        .unwrap();
    let pie = theme.family("pie");
    assert_eq!(pie.data.fill_ink(0), Color::rgb(255, 255, 255));
    assert!(
        Paint::Solid(pie.data.fill_ink(0)).minimum_contrast_over(
            &Paint::Solid(pie.data.fill(0)),
            pie.form.chart.pie_opacity,
            Some(&pie.roles.canvas),
            theme.appearance(),
        ) >= 4.5
    );
    assert!(!theme.notices().iter().any(|notice| matches!(
        notice,
        ThemeNotice::LowContrast {
            background: "pie.data.fill",
            ..
        }
    )));
}

#[test]
fn a_transparent_seed_accent_falls_back_to_readable_title_ink() {
    let theme = ThemeCompiler::new()
        .with_strict_contrast(true)
        .compile_json(
            br##"{"schema_version":2,"extends":"studio","seed":{"accent":"#0000","info":"#2563EB"}}"##,
            None,
        )
        .unwrap();
    assert_eq!(theme.roles().text_title, theme.roles().text_primary);
}

#[test]
fn derived_title_accent_requires_contrast_on_the_container() {
    let accent = Color::rgb(118, 118, 118);
    let canvas = Color::rgb(255, 255, 255);
    let container = Color::rgb(214, 214, 214);
    assert!(accent.contrast(canvas) >= 4.5 && accent.contrast(container) < 4.5);
    let theme = ThemeCompiler::new()
        .with_strict_contrast(true)
        .compile_json(
            br##"{
                "schema_version":2,"extends":"studio",
                "seed":{"accent":"#767676"},
                "roles":{"canvas":"#FFFFFF","surface.container":"#D6D6D6","stroke.border":"#555555"},
                "overrides":[{"families":["flowchart"],"roles":{"surface.container":"#FFFFFF"}}]
            }"##,
            Some(Appearance::Light),
        )
        .unwrap();
    assert_eq!(theme.roles().text_title, theme.roles().text_primary);
    assert_eq!(theme.family("flowchart").roles.text_title, accent);
}

#[test]
fn derived_title_uses_the_resolved_canvas_and_keeps_authored_titles() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version":2,
                "appearances":{"light":{"seed":{"canvas":"#00000000","accent":"#000000","ink":"#FFFFFF"}}},
                "roles":{"canvas":"#000000"},
                "overrides":[
                    {"families":["flowchart"],"roles":{"canvas":"#FFFFFF"}},
                    {"families":["pie"],"roles":{"text.title":"#FF8800"}}
                ]
            }"##,
            None,
        )
        .unwrap();
    assert_eq!(theme.roles().text_title, Color::rgb(255, 255, 255));
    assert_eq!(
        theme.family("flowchart").roles.text_title,
        Color::rgb(0, 0, 0)
    );
    assert_eq!(
        theme.family("pie").roles.text_title,
        Color::rgb(255, 136, 0)
    );
}

#[test]
fn contrast_accounts_for_transparent_stop_color_before_compositing() {
    let gradient = serde_json::from_value::<Paint>(json!({
        "kind": "linear_gradient",
        "stops": [
            {"offset": 0.2, "color": "#00000000"},
            {"offset": 0.8, "color": "#818181CC", "opacity": 0.9}
        ]
    }))
    .unwrap();
    assert_eq!(gradient.first_color().channels()[3], 0);
    // Both stops composite to #818181. Halfway, the lighter stop's opacity and RGB are both halved.
    let ratio = Paint::Solid(Color::rgb(0, 0, 0)).minimum_contrast_over(
        &gradient,
        1.0,
        Some(&Paint::Solid(Color::rgb(129, 129, 129))),
        Appearance::Light,
    );
    assert!((ratio - 3.869905).abs() < 0.001, "{ratio}");
}

#[test]
fn a_solid_and_a_continuous_gradient_can_cross_at_equal_luminance() {
    let solid = Paint::Solid(Color::rgb(117, 117, 117));
    let gradient = |first, last| {
        serde_json::from_value::<Paint>(json!({"kind": "linear_gradient", "stops": [
            {"offset": first, "color": "#000000"}, {"offset": last, "color": "#FFFFFF"}
        ]}))
        .unwrap()
    };
    let continuous = gradient(0.0, 1.0);
    assert_eq!(
        solid.minimum_contrast_over(&continuous, 1.0, None, Appearance::Light),
        1.0
    );
    assert_eq!(
        continuous.minimum_contrast_over(&solid, 1.0, None, Appearance::Light),
        1.0
    );

    let hard_stop = gradient(0.5, 0.5);
    let ratio = solid.minimum_contrast_over(&hard_stop, 1.0, None, Appearance::Light);
    assert!((ratio - 4.557768).abs() < 0.001, "{ratio}");
}

fn low_contrast(theme: &ResolvedThemeV2, foreground: &str, background: &str) -> f64 {
    theme
        .notices()
        .iter()
        .find_map(|notice| match notice {
            ThemeNotice::LowContrast {
                foreground: fg,
                background: bg,
                ratio,
                ..
            } if fg == foreground && *bg == background => Some(*ratio),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing contrast notice for {foreground} on {background}"))
}

#[test]
fn family_overrides_apply_in_order_to_the_selected_appearance() {
    let input = br##"{
      "schema_version": 2,
      "extends": "studio",
      "overrides": [
        {"families": ["flowchart", "state"], "form": {"radius": 10}},
        {"families": ["flowchart"], "appearance": "dark", "form": {"radius": 14}}
      ]
    }"##;
    let compiler = ThemeCompiler::new();
    let light = compiler
        .compile_json(input, Some(Appearance::Light))
        .unwrap();
    let dark = compiler
        .compile_json(input, Some(Appearance::Dark))
        .unwrap();
    assert_eq!(light.family("flowchart").form.radius, 10.0);
    assert_eq!(dark.family("flowchart").form.radius, 14.0);
    assert_eq!(dark.family("state").form.radius, 10.0);
    assert_eq!(dark.family("sequence").form.radius, dark.form().radius);
}

#[test]
fn builtin_presets_use_portable_font_stacks() {
    const GENERIC_FAMILIES: &[&str] = &["sans-serif", "serif", "monospace"];
    const MACOS_ONLY_FIRST: &[&str] = &[
        "Avenir",
        "Avenir Next",
        "Avenir Next Condensed",
        "Menlo",
        "Helvetica Neue",
        "SF Pro",
        "SF Mono",
    ];
    for &preset in BuiltinPreset::ALL {
        let value: Value = serde_json::from_str(preset.json()).unwrap();
        let Some(typo) = value.get("typography").and_then(Value::as_object) else {
            continue;
        };
        for slot in ["sans", "mono", "serif"] {
            let Some(stack) = typo.get(slot).and_then(Value::as_array) else {
                continue;
            };
            assert!(
                stack.len() >= 2,
                "{preset}: typography.{slot} needs at least 2 entries"
            );
            let first = stack.first().and_then(Value::as_str).unwrap();
            assert_ne!(
                first, "system-ui",
                "{preset}: typography.{slot} must not put system-ui first"
            );
            assert!(
                !MACOS_ONLY_FIRST.contains(&first),
                "{preset}: typography.{slot} must not put macOS-only `{first}` first"
            );
            let last = stack.last().and_then(Value::as_str).unwrap();
            assert!(
                GENERIC_FAMILIES.contains(&last),
                "{preset}: typography.{slot} must end with a generic CSS family"
            );
        }
    }
}

#[test]
fn builtin_presets_are_perceptually_distinct_in_oklab() {
    let compiler = ThemeCompiler::new().with_strict_contrast(true);
    let mut signatures = Vec::new();
    for &preset in BuiltinPreset::ALL {
        let raw: Value = serde_json::from_str(preset.json()).unwrap();
        for &mode in preset.supported_appearances() {
            let resolved = compiler.compile_preset(preset, Some(mode)).unwrap();
            let accent = raw["appearances"][mode.as_str()]["seed"]["accent"]
                .as_str()
                .and_then(|hex| Color::parse(hex).ok())
                .unwrap_or(resolved.roles().status_info);
            signatures.push((
                format!("{preset}:{mode}"),
                mode,
                PaletteSignature::new(&resolved, accent),
            ));
        }
    }
    for i in 0..signatures.len() {
        for j in (i + 1)..signatures.len() {
            let (tag_a, mode_a, palette_a) = &signatures[i];
            let (tag_b, mode_b, palette_b) = &signatures[j];
            if mode_a != mode_b {
                continue;
            }
            let avg_delta = palette_a.distance(palette_b);
            assert!(
                avg_delta >= MIN_PERCEPTUAL_OKLAB_DELTA,
                "{tag_a} vs {tag_b} avg OKLab delta = {avg_delta:.4} < {MIN_PERCEPTUAL_OKLAB_DELTA}"
            );
        }
    }
}

const MACHADO_PROTANOPIA: [[f64; 3]; 3] = [
    [0.152286, 1.052583, -0.204868],
    [0.114503, 0.786281, 0.099216],
    [-0.003882, -0.048116, 1.051998],
];
const MACHADO_DEUTERANOPIA: [[f64; 3]; 3] = [
    [0.367322, 0.860646, -0.227968],
    [0.280085, 0.672501, 0.047413],
    [-0.011820, 0.042940, 0.968881],
];
const MACHADO_TRITANOPIA: [[f64; 3]; 3] = [
    [1.255528, -0.076749, -0.178779],
    [-0.078411, 0.930809, 0.147602],
    [0.004733, 0.691367, 0.303900],
];

fn simulate_cvd(color: Color, matrix: [[f64; 3]; 3]) -> Color {
    let [red, green, blue, _] = color.channels();
    let rgb = [red, green, blue].map(|byte| {
        let channel = f64::from(byte) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    let [red, green, blue] = matrix.map(|row| {
        let linear = row
            .into_iter()
            .zip(rgb)
            .map(|(weight, channel)| weight * channel)
            .sum::<f64>()
            .clamp(0.0, 1.0);
        let srgb = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        (255.0 * srgb).round() as u8
    });
    Color::rgb(red, green, blue)
}

fn assert_categorical_separation(colors: &[Color], minimum: f64, context: &str) {
    for (index, &left) in colors.iter().enumerate() {
        for (offset, &right) in colors[index + 1..].iter().enumerate() {
            let distance = left.oklab_distance(right);
            assert!(
                distance >= minimum,
                "{context}: slots {index} and {} are only {distance:.4} apart",
                index + offset + 1
            );
        }
    }
}

#[test]
fn refined_dark_preset_fills_stay_separated_under_deuteranopia() {
    let compiler = ThemeCompiler::new();
    for preset in [
        BuiltinPreset::Gruvbox,
        BuiltinPreset::Lacquer,
        BuiltinPreset::Monograph,
        BuiltinPreset::Paper,
        BuiltinPreset::Prism,
        BuiltinPreset::Studio,
        BuiltinPreset::Tokyo,
    ] {
        let resolved = compiler
            .compile_preset(preset, Some(Appearance::Dark))
            .unwrap();
        let fills = &resolved.data().fill[..6];
        assert_categorical_separation(fills, 0.050, preset.as_str());
        let deuteranopia = fills
            .iter()
            .map(|&color| simulate_cvd(color, MACHADO_DEUTERANOPIA))
            .collect::<Vec<_>>();
        assert_categorical_separation(&deuteranopia, 0.048, preset.as_str());
    }
}

#[test]
fn prism_keeps_all_eight_fills_and_inks_separated_under_cvd() {
    let compiler = ThemeCompiler::new();
    for &appearance in BuiltinPreset::Prism.supported_appearances() {
        let resolved = compiler
            .compile_preset(BuiltinPreset::Prism, Some(appearance))
            .unwrap();
        for (track, colors) in [
            ("fill", &resolved.data().fill),
            ("ink", &resolved.data().ink),
        ] {
            assert_eq!(colors.len(), 8);
            for (name, matrix) in [
                ("protanopia", MACHADO_PROTANOPIA),
                ("deuteranopia", MACHADO_DEUTERANOPIA),
                ("tritanopia", MACHADO_TRITANOPIA),
            ] {
                let simulated = colors
                    .iter()
                    .map(|&color| simulate_cvd(color, matrix))
                    .collect::<Vec<_>>();
                assert_categorical_separation(
                    &simulated,
                    0.040,
                    &format!("prism:{appearance} {track} in {name}"),
                );
            }
        }
    }
}

#[test]
fn contrast_grade_handles_aaa_aa_warning_translucent_and_gradient_canvases() {
    let compiler = ThemeCompiler::new();
    // High-contrast monochrome light document reaches AAA (even with translucent white canvas
    // composited over light backdrop and linear gradient canvas!).
    let aaa_doc = br##"{
        "schema_version": 2,
        "appearances": {
            "light": {
                "seed": {"canvas": "#FFFFFFE0", "ink": "#000000", "accent": "#000000", "surface": "#FFFFFF", "callout": "#FFFFFF"},
                "roles": {
                    "canvas": {"kind": "linear_gradient", "angle_deg": 90, "stops": [{"offset": 0, "color": "#FFFFFF"}, {"offset": 1, "color": "#F8FAFC"}]},
                    "surface.container": "#F8FAFC",
                    "surface.emphasis": "#F1F5F9",
                    "text.primary": "#000000",
                    "text.muted": "#111827",
                    "text.title": "#000000",
                    "text.callout": "#000000",
                    "text.on_emphasis": "#000000"
                },
                "data": {
                    "ink": ["#000000", "#111827", "#1F2937", "#0F172A"],
                    "fill": ["#FFFFFF", "#F8FAFC", "#F1F5F9", "#E2E8F0"],
                    "fill_ink": "#000000"
                }
            }
        }
    }"##;
    let aaa = compiler
        .compile_json(aaa_doc, Some(Appearance::Light))
        .unwrap();
    assert_eq!(aaa.contrast_grade(), ContrastGrade::Aaa);

    // Lowering text.muted to #595959 (~7.0 on white, <7.0 on #F8FAFC) drops AAA to AA without warning.
    let aa_doc = br##"{
        "schema_version": 2,
        "extends": "studio",
        "roles": {"text.muted": "#595959"}
    }"##;
    let aa = compiler
        .compile_json(aa_doc, Some(Appearance::Light))
        .unwrap();
    assert_eq!(aa.contrast_grade(), ContrastGrade::Aa);

    // Low-contrast text triggers Warning.
    let warn_doc = br##"{
        "schema_version": 2,
        "extends": "studio",
        "roles": {"text.primary": "#EEEEEE"}
    }"##;
    let warn = compiler
        .compile_json(warn_doc, Some(Appearance::Light))
        .unwrap();
    assert_eq!(warn.contrast_grade(), ContrastGrade::Warning);
}

#[test]
fn apply_contrast_fix_scopes_changes_and_respects_override_capacity() {
    let compiler = ThemeCompiler::new();
    let fixer = ThemeCompiler::new().with_auto_fix_contrast(true);

    // Top-level low-contrast role is fixed in light while preserving dark's authored value.
    let raw = br##"{
        "schema_version": 2,
        "extends": "studio",
        "roles": {"text.primary": "#EEEEEE"}
    }"##;
    let document = compiler.parse_json(raw).unwrap();
    let before = compiler
        .compile(&document, Some(Appearance::Light))
        .unwrap();
    let after = fixer.compile(&document, Some(Appearance::Light)).unwrap();
    let fixed_doc = document
        .apply_contrast_fix(&before, &after)
        .unwrap()
        .expect("contrast fix should fit");
    let fixed_json = serde_json::to_value(&fixed_doc).unwrap();
    assert!(fixed_json.get("roles").is_none());
    assert_eq!(
        fixed_json["appearances"]["dark"]["roles"]["text.primary"],
        "#EEEEEE"
    );
    let recompiled = compiler
        .compile(&fixed_doc, Some(Appearance::Light))
        .unwrap();
    assert_ne!(recompiled.contrast_grade(), ContrastGrade::Warning);

    // At capacity (32 overrides) with a shared last writer on a paired theme, decline cleanly.
    let mut full_overrides: Vec<Value> = (0..(MAX_FAMILY_OVERRIDES - 2))
        .map(|_| json!({"families": ["flowchart"], "appearance": "dark", "form": {"radius": 5}}))
        .collect();
    full_overrides.push(json!({"families": ["flowchart"], "appearance": "light", "roles": {"text.primary": "#222222"}}));
    full_overrides.push(json!({"families": ["flowchart"], "roles": {"text.primary": "#FFFFFF"}}));
    assert_eq!(full_overrides.len(), MAX_FAMILY_OVERRIDES);
    let full_raw = serde_json::to_vec(&json!({
        "schema_version": 2,
        "extends": "studio",
        "overrides": full_overrides,
    }))
    .unwrap();
    let full_doc = compiler.parse_json(&full_raw).unwrap();
    let full_before = compiler
        .compile(&full_doc, Some(Appearance::Light))
        .unwrap();
    let full_after = fixer.compile(&full_doc, Some(Appearance::Light)).unwrap();
    assert_eq!(
        full_doc
            .apply_contrast_fix(&full_before, &full_after)
            .unwrap(),
        None
    );

    // All 34 families share one appearance-scoped override in the last slot.
    let all_families = THEME_FAMILY_IDS;
    assert_eq!(all_families.len(), MAX_FAMILIES_PER_OVERRIDE);
    let mut near_full: Vec<Value> = (0..(MAX_FAMILY_OVERRIDES - 2))
        .map(|_| json!({"families": ["flowchart"], "appearance": "dark", "form": {"radius": 5}}))
        .collect();
    near_full
        .push(json!({"families": all_families.as_slice(), "roles": {"text.primary": "#FFFFFF"}}));
    let near_raw = serde_json::to_vec(&json!({
        "schema_version": 2,
        "extends": "studio",
        "overrides": near_full,
    }))
    .unwrap();
    let near_doc = compiler.parse_json(&near_raw).unwrap();
    let near_before = compiler
        .compile(&near_doc, Some(Appearance::Light))
        .unwrap();
    let near_after = fixer.compile(&near_doc, Some(Appearance::Light)).unwrap();
    let near_fixed = near_doc
        .apply_contrast_fix(&near_before, &near_after)
        .unwrap()
        .expect("34 families share one final slot");
    let near_fixed_json = serde_json::to_value(&near_fixed).unwrap();
    assert_eq!(
        near_fixed_json["overrides"].as_array().unwrap().len(),
        MAX_FAMILY_OVERRIDES
    );
}

#[test]
fn apply_contrast_fix_preserves_sibling_explicit_override_and_auto_derived_family_roles() {
    let compiler = ThemeCompiler::new();
    let fixer = ThemeCompiler::new().with_auto_fix_contrast(true);

    // 1. Sibling explicit dark role override must NOT be overwritten when demoting shared top-level role.
    let sibling_raw = serde_json::to_vec(&json!({
        "schema_version": 2,
        "extends": "studio",
        "roles": { "text.primary": "#EEEEEE" },
        "appearances": {
            "dark": { "roles": { "text.primary": "#F8FAFC" } }
        }
    }))
    .unwrap();
    let sibling_doc = compiler.parse_json(&sibling_raw).unwrap();
    let before = compiler
        .compile(&sibling_doc, Some(Appearance::Light))
        .unwrap();
    let after = fixer
        .compile(&sibling_doc, Some(Appearance::Light))
        .unwrap();
    let fixed = sibling_doc
        .apply_contrast_fix(&before, &after)
        .unwrap()
        .expect("light fix should produce a document");
    let fixed_json = serde_json::to_value(&fixed).unwrap();
    assert_eq!(
        fixed_json["appearances"]["dark"]["roles"]["text.primary"], "#F8FAFC",
        "sibling appearance's explicit override must be preserved"
    );

    // 2. Unchanged auto-derived family role (e.g. text.on_emphasis from dark surface.emphasis
    // override) must NOT be spuriously pinned when only base text.primary is contrast-adjusted.
    let family_raw = serde_json::to_vec(&json!({
        "schema_version": 2,
        "extends": "studio",
        "roles": { "text.primary": "#EEEEEE" },
        "overrides": [
            {
                "families": ["flowchart"],
                "appearance": "light",
                "roles": { "surface.emphasis": "#101828" }
            }
        ]
    }))
    .unwrap();
    let family_doc = compiler.parse_json(&family_raw).unwrap();
    let fam_before = compiler
        .compile(&family_doc, Some(Appearance::Light))
        .unwrap();
    let fam_after = fixer.compile(&family_doc, Some(Appearance::Light)).unwrap();
    assert_eq!(
        fam_before.family("flowchart").roles.text_on_emphasis,
        fam_after.family("flowchart").roles.text_on_emphasis,
        "auto-derived family text.on_emphasis should remain unchanged across base fix"
    );
    assert_ne!(
        fam_after.family("flowchart").roles.text_on_emphasis,
        fam_after.roles().text_on_emphasis,
        "family text.on_emphasis must differ from base so the non-pinning guard is exercised"
    );
    let fam_fixed = family_doc
        .apply_contrast_fix(&fam_before, &fam_after)
        .unwrap()
        .expect("light base text.primary fix should produce a document");
    let fam_fixed_json = serde_json::to_value(&fam_fixed).unwrap();
    assert_eq!(fam_fixed_json["overrides"].as_array().unwrap().len(), 1);
    assert!(
        fam_fixed_json["overrides"][0]["roles"]
            .get("text.on_emphasis")
            .is_none(),
        "untouched auto-derived family role should not be spuriously pinned: {}",
        fam_fixed_json["overrides"][0]
    );
}
