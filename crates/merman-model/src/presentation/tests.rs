use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::resources::{
    InputResourceLimitId, InputResourcePolicy, ModelComplexity, ResourceProfile,
};
use crate::{MermaidConfig, OperationControl};

use super::*;

fn frozen(
    parts: FrozenPresentationConfigParts,
) -> Result<PresentationConfig, PresentationConfigError> {
    PresentationConfig::try_from_frozen_parts_controlled(
        parts,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
}

fn authored(values: Value) -> PresentationConfig {
    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(values),
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

#[test]
fn ordinary_authored_config_owns_only_declared_values_without_source_inferences() {
    let empty = authored(json!({}));
    assert!(!empty.explicit_config_owns_path(""));
    assert!(!empty.explicit_config_owns_path("missing"));
    assert_eq!(empty, PresentationConfig::empty_object());

    let config = authored(json!({
        "theme": "dark",
        "flowchart": {"nodeSpacing": 50},
        "themeVariables": {"primaryColor": "#123456"},
        "empty": {},
        "array": [],
        "null": null,
    }));
    assert!(config.explicit_config_owns_path("flowchart.nodeSpacing"));
    assert!(config.explicit_config_owns_path("flowchart"));
    assert!(!config.explicit_config_owns_path("flowchart.rankSpacing"));
    assert!(config.explicit_config_owns_path("empty"));
    assert!(config.explicit_config_owns_path("array"));
    assert!(config.explicit_config_owns_path("null"));
    assert!(config.explicit_config_owns_path("themeVariables.primaryColor"));
    assert!(!config.explicit_config_owns_path("themeVariables.mainBkg"));
}

#[test]
fn immutable_config_clones_do_not_publish_mutations_from_a_raw_config_clone() {
    let original = authored(json!({"themeVariables": {"primaryColor": "#123456"}}));
    let frozen_clone = original.clone();
    let mut raw_clone = original.as_config().clone();
    raw_clone.set_value("themeVariables.primaryColor", json!("#abcdef"));
    assert_eq!(original, frozen_clone);
    assert_eq!(
        original.get_str("themeVariables.primaryColor"),
        Some("#123456")
    );
    assert_eq!(
        raw_clone.get_str("themeVariables.primaryColor"),
        Some("#abcdef")
    );
}

#[test]
fn equal_config_values_keep_distinct_authored_paths() {
    let values = json!({"themeVariables": {"primaryColor": "#123456"}});
    let caller = authored(values.clone());
    let framework = frozen(FrozenPresentationConfigParts::new(
        MermaidConfig::from_value(values),
    ))
    .unwrap();
    assert_eq!(caller.as_value(), framework.as_value());
    assert_ne!(caller, framework);
    assert!(caller.explicit_config_owns_path("themeVariables.primaryColor"));
    assert!(!framework.explicit_config_owns_path("themeVariables.primaryColor"));
}

#[test]
fn frozen_roundtrip_preserves_exact_paths_and_shared_storage() {
    let paths = Arc::new(
        ["", "a.", "a..b", "a/b", "é.葉"]
            .into_iter()
            .map(Arc::from)
            .collect(),
    );
    let config = frozen(
        FrozenPresentationConfigParts::new(MermaidConfig::empty_object())
            .with_explicit_config_paths(Arc::clone(&paths)),
    )
    .unwrap();
    let roundtrip = frozen(config.frozen_parts()).unwrap();
    assert_eq!(config, roundtrip);
    assert!(Arc::ptr_eq(
        &paths,
        roundtrip.shared_explicit_config_paths()
    ));
}

#[test]
fn native_theme_mask_matches_legacy_json_and_exact_ownership() {
    const THEME_KEYS: [&str; 6] = [
        "theme",
        "themeVariables",
        "darkMode",
        "fontFamily",
        "fontSize",
        "fontWeight",
    ];
    let control = OperationControl::new();
    for (root_owner, literal_empty_key) in [(false, false), (true, false), (true, true)] {
        let mut values = serde_json::from_str::<Value>(
            r#"{"secure":["theme"],"theme":null,"themeVariables":{"color":"red"},"look":"classic","fontFamily":"null","darkMode":false,"flowchart":{"theme":"nested"},"fontWeight":600,"fontSize":"12px","securityLevel":"strict","themeCSS":"trusted","theme.literal":true}"#,
        )
        .unwrap();
        if literal_empty_key {
            values[""] = Value::Null;
        }
        let mut paths = BTreeSet::from([
            Arc::from("absent.path"),
            Arc::from("flowchart.theme"),
            Arc::from("theme.literal"),
            Arc::from("themeVariables.color"),
            Arc::from("fontFamily"),
            Arc::from("fontSize.missing"),
        ]);
        if root_owner {
            paths.insert(Arc::from(""));
        }
        let source = frozen(
            FrozenPresentationConfigParts::new(MermaidConfig::from_value(values))
                .with_explicit_config_paths(Arc::new(paths)),
        )
        .unwrap();

        let masked = source
            .without_native_theme_keys_controlled(&control)
            .unwrap()
            .unwrap();
        let eager = source
            .without_root_keys_controlled(&THEME_KEYS, &control)
            .unwrap()
            .unwrap();
        for key in THEME_KEYS {
            assert!(source.get(key).is_some());
            assert!(masked.get(key).is_none());
        }
        assert_eq!(masked.get_str("flowchart.theme"), Some("nested"));
        assert_eq!(masked.get_str("look"), Some("classic"));
        assert_eq!(masked.get_str("securityLevel"), Some("strict"));
        assert_eq!(masked.get_str("themeCSS"), Some("trusted"));
        assert_eq!(masked.get("secure"), source.get("secure"));
        assert_eq!(masked.get("theme.literal"), Some(&Value::Bool(true)));
        assert_eq!(
            masked.explicit_config_owns_path("theme.literal"),
            root_owner
        );
        assert_eq!(
            masked.explicit_config_owns_path("fontFamily"),
            literal_empty_key
        );
        assert!(masked.explicit_config_owns_path("absent.path"));
        assert_eq!(masked, eager);
        assert_eq!(
            serde_json::to_vec(masked.as_value()).unwrap(),
            serde_json::to_vec(eager.as_value()).unwrap()
        );
    }
}

#[test]
fn native_theme_mask_handles_no_op_nulls_and_layout_cancellation() {
    let control = OperationControl::new();
    for values in [
        Value::Null,
        json!([{"theme": "dark"}]),
        json!({}),
        json!({"flowchart": {"theme": "dark"}, "themeCSS": "trusted"}),
    ] {
        assert!(
            authored(values)
                .without_native_theme_keys_controlled(&control)
                .unwrap()
                .is_none()
        );
    }

    let source = frozen(
        FrozenPresentationConfigParts::new(MermaidConfig::from_value(json!({
            "theme": null,
            "fontFamily": "null",
        })))
        .with_explicit_config_paths(Arc::new(BTreeSet::from([
            Arc::from("theme"),
            Arc::from("fontFamily"),
            Arc::from("fontWeight.removed"),
        ]))),
    )
    .unwrap();
    assert!(source.explicit_config_owns_path("fontWeight"));
    let masked = source
        .without_native_theme_keys_controlled(&control)
        .unwrap()
        .unwrap();
    assert!(masked.is_empty_object());
    assert_eq!(masked.explicit_config_paths().len(), 0);
    assert!(
        masked
            .without_native_theme_keys_controlled(&control)
            .unwrap()
            .is_none()
    );

    for successful_checkpoints in [0, 2] {
        let cancelled = OperationControl::new().for_phase(crate::OperationPhase::Layout);
        cancelled.cancel_after_checkpoints(successful_checkpoints);
        let error = source
            .without_native_theme_keys_controlled(&cancelled)
            .unwrap_err();
        assert_eq!(error.phase, crate::OperationPhase::Layout);
        assert_eq!(error.reason, crate::CancelReason::Requested);
    }
}

#[test]
fn native_theme_mask_shares_unchanged_paths_and_validates_only_visible_values() {
    let base = MermaidConfig::from_value(json!({
        "themeVariables": {"palette": [[["x".repeat(4096)]]]},
        "flowchart": {"row": [{"text": "雪"}]},
        "keep": false,
    }));
    let mut layered = base.clone().with_shared_sections();
    layered.set_value("flowchart.padding", json!(12));
    layered.set_value("custom", json!([0, 1]));
    layered.set_value("darkMode", json!(true));
    let paths = Arc::new(BTreeSet::from([Arc::from("flowchart.row")]));
    let source = frozen(
        FrozenPresentationConfigParts::new(layered).with_explicit_config_paths(Arc::clone(&paths)),
    )
    .unwrap();
    let control = OperationControl::new();
    let masked = source
        .without_native_theme_keys_controlled(&control)
        .unwrap()
        .unwrap();
    let eager = source
        .without_root_keys_controlled(&["themeVariables", "darkMode"], &control)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(masked.shared_explicit_config_paths(), &paths));
    assert!(source.as_config().construction_complexity().get().is_some());
    assert!(masked.as_config().construction_complexity().get().is_none());

    let freeze = |config: &PresentationConfig, policy: &InputResourcePolicy| {
        PresentationConfig::try_from_frozen_parts_controlled(
            config.frozen_parts(),
            policy,
            &control,
        )
        .unwrap()
    };
    let policy = InputResourcePolicy::default();
    let admitted = freeze(&masked, &policy).unwrap();
    assert!(admitted.as_config().shares_storage_with(masked.as_config()));
    assert!(Arc::ptr_eq(admitted.shared_explicit_config_paths(), &paths));
    assert!(std::ptr::eq(
        admitted.get("flowchart").unwrap(),
        source.get("flowchart").unwrap()
    ));
    for (limit, exact) in [
        (InputResourceLimitId::MaxModelItems, 11),
        (InputResourceLimitId::MaxModelTextBytes, 49),
        (InputResourceLimitId::MaxModelNestingDepth, 3),
    ] {
        let fitting = policy.with_limit(limit, exact).unwrap();
        assert!(freeze(&masked, &fitting).is_ok());
        assert!(freeze(&eager, &fitting).is_ok());
        assert!(freeze(&source, &fitting).is_err());
        let tight = policy.with_limit(limit, exact - 1).unwrap();
        assert_eq!(
            freeze(&masked, &tight).unwrap_err(),
            freeze(&eager, &tight).unwrap_err()
        );
    }
}

#[test]
fn exact_dotted_path_ownership_keeps_empty_segments_and_unicode_boundaries() {
    let paths = [
        "", "a", "a.", "a.b", "a..b", "a-b", "a/b", "a.b.c", "ab", "é.葉", "é",
    ];
    for owner in paths {
        let config = frozen(
            FrozenPresentationConfigParts::new(MermaidConfig::empty_object())
                .with_explicit_config_paths(Arc::new(BTreeSet::from([Arc::from(owner)]))),
        )
        .unwrap();
        for query in paths {
            let overlaps = owner.is_empty()
                || query.is_empty()
                || owner == query
                || owner
                    .strip_prefix(query)
                    .is_some_and(|suffix| suffix.starts_with('.'))
                || query
                    .strip_prefix(owner)
                    .is_some_and(|suffix| suffix.starts_with('.'));
            assert_eq!(
                config.explicit_config_owns_path(query),
                overlaps,
                "owner={owner:?}, query={query:?}"
            );
        }
    }
    let config = authored(json!({"a": {"": {"b": true}}, "literal.dot": true, "é": {"葉": 1}}));
    assert_eq!(
        config.explicit_config_paths().collect::<Vec<_>>(),
        ["a..b", "literal.dot", "é.葉"]
    );
    assert!(!config.explicit_config_owns_path("a.b"));
    assert!(!config.explicit_config_owns_path("literal-dotted"));
}

#[test]
fn descendant_ownership_skips_lexically_adjacent_siblings() {
    let long_path = format!("a..{}", "葉\u{10ffff}".repeat(512));
    for (path, sibling_count) in [("path", 256), ("é.葉", 8), (long_path.as_str(), 8)] {
        let mut siblings = (0..sibling_count)
            .map(|index| Arc::from(format!("{path}-{index:03}")))
            .collect::<BTreeSet<Arc<str>>>();
        siblings.insert(Arc::from(format!("{path}\0")));
        siblings.insert(Arc::from(format!("{path}/after")));
        let owns = |paths| {
            frozen(
                FrozenPresentationConfigParts::new(MermaidConfig::empty_object())
                    .with_explicit_config_paths(Arc::new(paths)),
            )
            .unwrap()
            .explicit_config_owns_path(path)
        };

        assert!(!owns(siblings.clone()));
        for suffix in [".", ".bar"] {
            let mut paths = siblings.clone();
            paths.insert(Arc::from(format!("{path}{suffix}")));
            assert!(owns(paths));
        }
    }
}

#[test]
fn bounded_construction_rejects_wide_values_before_traversing_their_children() {
    let policy = InputResourcePolicy::default()
        .with_limit(InputResourceLimitId::MaxModelItems, 4)
        .unwrap();
    let values = MermaidConfig::from_value(Value::Array(vec![Value::Null; 1_024]));
    let control = OperationControl::new();
    control.cancel_after_checkpoints(3);
    let result = PresentationConfig::try_from_frozen_parts_controlled(
        FrozenPresentationConfigParts::new(values),
        &policy,
        &control,
    )
    .unwrap();
    assert!(
        matches!(result, Err(PresentationConfigError::ResourceLimit(error))
        if error.limit == "max_model_items" && error.actual == 1_025)
    );
}

#[test]
fn frozen_config_respects_model_ceilings_on_the_unbounded_profile() {
    use crate::resources::ResourceProfile;

    let unbounded = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
    let freeze = |policy: &InputResourcePolicy, control: &OperationControl| {
        let values = MermaidConfig::from_value(json!({"a": ["雪", [1, 2]], "b": 0}));
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(values)
                .with_explicit_config_paths(Arc::new(BTreeSet::from([Arc::from("a")]))),
            policy,
            control,
        )
    };
    for id in [
        InputResourceLimitId::MaxModelItems,
        InputResourceLimitId::MaxModelTextBytes,
        InputResourceLimitId::MaxModelNestingDepth,
    ] {
        let explicit = unbounded.with_limit(id, 1).unwrap();
        let clamped = unbounded.meet(&InputResourcePolicy::default().with_limit(id, 1).unwrap());
        for policy in [explicit, clamped] {
            assert_eq!(policy.profile(), ResourceProfile::UnboundedForTrustedInput);
            assert!(matches!(
                freeze(&policy, &OperationControl::new()),
                Ok(Err(PresentationConfigError::ResourceLimit(error))) if error.limit == id.as_str()
            ));
        }
    }

    let cancelled = OperationControl::new();
    cancelled.cancel();
    assert!(freeze(&unbounded, &cancelled).is_err());
    let bounded = unbounded
        .with_limit(InputResourceLimitId::MaxModelItems, 1_000)
        .unwrap();
    let mut observed_cancellation = false;
    let mut observed_success = false;
    for cutoff in 0..48 {
        let run = |policy| {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(cutoff);
            freeze(policy, &control)
        };
        let expected = run(&bounded);
        observed_cancellation |= expected.is_err();
        observed_success |= matches!(expected, Ok(Ok(_)));
        assert_eq!(run(&unbounded), expected, "checkpoint {cutoff}");
    }
    assert!(observed_cancellation && observed_success);
}

#[test]
fn frozen_config_scheduled_cancellation_is_independent_of_cached_counts() {
    let parts = || {
        FrozenPresentationConfigParts::new(MermaidConfig::from_value(json!({
            "values": vec!["snow"; 16],
        })))
        .with_explicit_config_paths(Arc::new(BTreeSet::from([Arc::from("values")])))
    };
    let policy = InputResourcePolicy::default();
    let cold = parts();
    let warm = PresentationConfig::try_from_frozen_parts_controlled(
        parts(),
        &policy,
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
    .frozen_parts();
    let freeze_at = |parts| {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(8);
        PresentationConfig::try_from_frozen_parts_controlled(parts, &policy, &control)
    };
    let expected = freeze_at(cold);
    assert!(expected.is_err());
    assert_eq!(freeze_at(warm), expected);
}

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[test]
fn unbounded_frozen_parts_skip_the_construction_walk() {
    use crate::resources::ResourceProfile;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    let unbounded = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
    let checkpoints = [16, 256, 4_096].map(|records| {
        let base = MermaidConfig::from_value(json!({
            "flowchart": {"padding": 0},
            "themeVariables": {"records": vec![json!({"labels": ["雪", "x"]}); records]},
        }));
        let mut config = base.clone().with_shared_sections();
        config.set_value("flowchart.padding", json!(8));
        let paths = Arc::new(BTreeSet::from([Arc::from("flowchart.padding")]));
        let ticks = Arc::new(AtomicUsize::new(0));
        let started = Instant::now();
        let control = OperationControl::with_test_clock(Arc::new({
            let ticks = Arc::clone(&ticks);
            move || {
                ticks.fetch_add(1, Ordering::Relaxed);
                started
            }
        }))
        .with_deadline(Duration::from_secs(30));
        let before = ticks.load(Ordering::Relaxed);
        let frozen = PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(config)
                .with_explicit_config_paths(Arc::clone(&paths)),
            &unbounded,
            &control,
        )
        .unwrap()
        .unwrap();
        let checkpoints = ticks.load(Ordering::Relaxed) - before;
        println!("unbounded_frozen_parts records={records} checkpoints={checkpoints}");
        assert_eq!(frozen.get_path(&["flowchart", "padding"]), Some(&json!(8)));
        assert!(std::ptr::eq(
            frozen.get("themeVariables").unwrap(),
            base.get("themeVariables").unwrap()
        ));
        assert!(Arc::ptr_eq(frozen.shared_explicit_config_paths(), &paths));
        checkpoints
    });
    assert_eq!(checkpoints, [1; 3]);
}

#[test]
fn shared_construction_count_preserves_first_failure_with_a_tighter_budget() {
    let json = json!({"early": "太长", "middle": [{"nested": [1]}], "later": [0, 1, 2, 3]});
    let config = MermaidConfig::from_value(json.clone());
    let paths = Arc::new(BTreeSet::from([Arc::from("middle.nested")]));
    let trusted = InputResourcePolicy::default();
    let freeze = |values, policy: &InputResourcePolicy| {
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(values)
                .with_explicit_config_paths(Arc::clone(&paths)),
            policy,
            &OperationControl::new(),
        )
        .unwrap()
    };
    assert!(freeze(config.clone(), &trusted).is_ok());
    assert!(config.construction_complexity().get().is_some());

    for (limit, boundaries) in [
        (InputResourceLimitId::MaxModelItems, [3, 11]),
        (InputResourceLimitId::MaxModelTextBytes, [6, 28]),
        (InputResourceLimitId::MaxModelNestingDepth, [1, 2]),
    ] {
        for value in boundaries {
            let policy = trusted.with_limit(limit, value).unwrap();
            let cold = freeze(MermaidConfig::from_value(json.clone()), &policy);
            let warm = freeze(config.clone(), &policy);
            assert_eq!(warm.unwrap_err(), cold.unwrap_err());
        }
    }
}

#[test]
fn layered_construction_preserves_first_failure_and_exact_limits() {
    let base = MermaidConfig::from_value(json!({
        "early": "中文",
        "flowchart": {"padding": 8, "label": "ok"},
        "later": [0, 1, 2],
    }));
    let changes = json!({"flowchart": {"label": "a longer label"}, "custom": {"x": [[42]]}});
    let mut layered = base.clone().with_shared_sections();
    let mut flat = base.clone();
    layered.deep_merge(&changes);
    flat.deep_merge(&changes);

    let freeze = |values, policy: &InputResourcePolicy| {
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(values),
            policy,
            &OperationControl::new(),
        )
        .unwrap()
    };
    for limit in [
        InputResourceLimitId::MaxModelItems,
        InputResourceLimitId::MaxModelTextBytes,
        InputResourceLimitId::MaxModelNestingDepth,
    ] {
        for ceiling in 1..=80 {
            let policy = InputResourcePolicy::default()
                .with_limit(limit, ceiling)
                .unwrap();
            let layered = freeze(layered.clone(), &policy);
            let flat = freeze(flat.clone(), &policy);
            assert_eq!(layered.err(), flat.err(), "{limit:?} at {ceiling}");
        }
    }
}

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[test]
fn base_section_complexity_curve() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    let policy = InputResourcePolicy::default()
        .with_limit(InputResourceLimitId::MaxModelItems, 25_000)
        .unwrap()
        .with_limit(InputResourceLimitId::MaxModelTextBytes, 200_000)
        .unwrap()
        .with_limit(InputResourceLimitId::MaxModelNestingDepth, 6)
        .unwrap();
    for records in [16, 256, 4096] {
        let source = json!({
            "flowchart": {"padding": 0},
            "theme": "neutral",
            "themeVariables": {"records": vec![json!({"labels": ["雪", "x"]}); records]},
        });
        let base = MermaidConfig::from_value(source.clone());
        let clock_calls = Arc::new(AtomicUsize::new(0));
        let now = Instant::now();
        let control = OperationControl::with_test_clock(Arc::new({
            let clock_calls = Arc::clone(&clock_calls);
            move || {
                clock_calls.fetch_add(1, Ordering::Relaxed);
                now
            }
        }))
        .with_deadline(Duration::from_secs(30));
        let mut expected = source;
        let mut visits = Vec::new();
        for padding in 1..=8 {
            let mut config = base.clone().with_shared_sections();
            config.set_value("flowchart.padding", json!(padding));
            let before = clock_calls.load(Ordering::Relaxed);
            let frozen = PresentationConfig::try_from_frozen_parts_controlled(
                FrozenPresentationConfigParts::new(config),
                &policy,
                &control,
            )
            .unwrap()
            .unwrap();
            visits.push(clock_calls.load(Ordering::Relaxed) - before);
            expected["flowchart"]["padding"] = json!(padding);
            assert_eq!(frozen.as_value(), &expected);
        }
        println!("base_section_complexity_curve records={records} checkpoints={visits:?}");
        assert!(visits[0] > records);
        assert!(visits[1..].iter().all(|&checkpoints| checkpoints < 32));
    }
}

#[test]
fn shared_base_counts_preserve_admission_after_replacement_and_mutation() {
    let mut source = json!({
        "themeVariables": {"layers": [["雪", "past a byte limit"]]},
        "flowchart": {"padding": 0},
        "theme": "neutral",
        "extra": [0, 1, 2, 3, 4],
    });
    let mut base = MermaidConfig::from_value(source.clone());
    let fork = |base: &MermaidConfig, key| {
        let mut config = base.clone().with_shared_sections();
        config.set_value(key, json!({"padding": 8}));
        config.set_value("added", json!("root addition"));
        config
    };
    let freeze = |values, policy: &InputResourcePolicy, control: &OperationControl| {
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(values),
            policy,
            control,
        )
    };
    let policy = InputResourcePolicy::default();
    assert!(matches!(
        freeze(fork(&base, "flowchart"), &policy, &OperationControl::new()),
        Ok(Ok(_))
    ));

    let check = |base: &MermaidConfig, source: &Value, replaced| {
        let mut flat = source.clone();
        flat[replaced] = json!({"padding": 8});
        flat["added"] = json!("root addition");
        for (limit, range_end) in [
            (InputResourceLimitId::MaxModelItems, 24),
            (InputResourceLimitId::MaxModelTextBytes, 128),
            (InputResourceLimitId::MaxModelNestingDepth, 6),
        ] {
            for ceiling in 1..=range_end {
                let policy = policy.with_limit(limit, ceiling).unwrap();
                let cold = freeze(
                    MermaidConfig::from_value(flat.clone()),
                    &policy,
                    &OperationControl::new(),
                );
                let warm = freeze(fork(base, replaced), &policy, &OperationControl::new());
                assert_eq!(warm, cold, "replace {replaced}, {limit:?} at {ceiling}");
            }
        }
        for after in 0..96 {
            let cold_base = MermaidConfig::from_value(source.clone());
            let freeze_at = |base| {
                let control = OperationControl::new();
                control.cancel_after_checkpoints(after);
                freeze(fork(base, replaced), &policy, &control)
            };
            assert_eq!(freeze_at(base), freeze_at(&cold_base), "checkpoint {after}");
        }
    };
    check(&base, &source, "extra");

    source["themeVariables"] = json!({"different": [0, 1]});
    *base.as_value_mut() = source.clone();
    check(&base, &source, "theme");
}

#[test]
fn forked_construction_reuses_override_counts_without_changing_admission() {
    fn site_config() -> MermaidConfig {
        let base = MermaidConfig::from_value(json!({"themeVariables": {}}));
        let mut config = base.clone().with_shared_sections();
        config.set_value(
            "themeVariables",
            json!({"accent": ["blue", {"deep": "green"}], "padding": 4}),
        );
        config
    }

    fn request_config(site: &MermaidConfig) -> MermaidConfig {
        let mut fork = site.clone();
        fork.set_value("flowchart.padding", json!(8));
        fork
    }

    let freeze = |values, policy: &InputResourcePolicy, control: &OperationControl| {
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(values),
            policy,
            control,
        )
        .map(|result| result.map(|config| config.as_value().clone()))
    };
    let site = site_config();
    let policy = InputResourcePolicy::default();
    let expected = freeze(request_config(&site), &policy, &OperationControl::new());
    assert!(matches!(expected, Ok(Ok(_))));
    assert!(site.construction_complexity().get().is_none());
    let (_, mut entries) = site.section_entries().unwrap();
    let (key, section) = entries.next_section().unwrap();
    assert_eq!(key, "themeVariables");
    assert_eq!(
        entries.cached_complexity(section),
        Some(ModelComplexity::new(5, 26, 3))
    );
    assert_eq!(
        freeze(request_config(&site), &policy, &OperationControl::new()),
        expected
    );

    for (limit, end) in [
        (InputResourceLimitId::MaxModelItems, 12),
        (InputResourceLimitId::MaxModelTextBytes, 80),
        (InputResourceLimitId::MaxModelNestingDepth, 4),
    ] {
        for ceiling in 1..=end {
            let policy = policy.with_limit(limit, ceiling).unwrap();
            let warm = freeze(request_config(&site), &policy, &OperationControl::new());
            let cold = freeze(
                request_config(&site_config()),
                &policy,
                &OperationControl::new(),
            );
            assert_eq!(warm, cold, "{limit:?} at {ceiling}");
        }
    }
    for after in 0..48 {
        let run = |site| {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(after);
            freeze(request_config(site), &policy, &control)
        };
        assert_eq!(run(&site), run(&site_config()), "checkpoint {after}");
    }

    let mut changed = site.clone();
    changed.set_value("themeVariables.padding", json!(9));
    let (_, mut entries) = changed.section_entries().unwrap();
    let (_, section) = entries.next_section().unwrap();
    assert!(entries.cached_complexity(section).is_none());
}

#[test]
fn cached_construction_count_is_invalidated_by_value_mutation() {
    let mut original = MermaidConfig::from_value(json!({"a": "b"}));
    let policy = InputResourcePolicy::default()
        .with_limit(InputResourceLimitId::MaxModelTextBytes, 3)
        .unwrap();
    let freeze = |values, control: &OperationControl| {
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(values),
            &policy,
            control,
        )
    };
    assert!(
        freeze(original.clone(), &OperationControl::new())
            .unwrap()
            .is_ok()
    );
    let control = OperationControl::new();
    control.cancel();
    assert!(freeze(original.clone(), &control).is_err());

    let mut updated = original.clone();
    updated.set_value("a", json!("long"));
    assert!(updated.construction_complexity().get().is_none());
    assert!(original.construction_complexity().get().is_some());
    assert!(freeze(updated, &OperationControl::new()).unwrap().is_err());

    original.as_value_mut()["a"] = json!("long");
    assert!(original.construction_complexity().get().is_none());
    assert!(freeze(original, &OperationControl::new()).unwrap().is_err());
}

#[test]
fn bounded_construction_checks_cancellation_and_all_retained_declarations() {
    let cancelled = OperationControl::new();
    cancelled.cancel();
    assert!(
        PresentationConfig::from_config_controlled(
            MermaidConfig::empty_object(),
            &InputResourcePolicy::default(),
            &cancelled,
        )
        .is_err()
    );
    assert!(
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(MermaidConfig::empty_object()),
            &InputResourcePolicy::default(),
            &cancelled,
        )
        .is_err()
    );
    let policy = InputResourcePolicy::default()
        .with_limit(InputResourceLimitId::MaxModelTextBytes, 8)
        .unwrap();
    let parts = FrozenPresentationConfigParts::new(MermaidConfig::empty_object())
        .with_explicit_config_paths(Arc::new(BTreeSet::from([Arc::from("long.declared.path")])));
    let result = PresentationConfig::try_from_frozen_parts_controlled(
        parts,
        &policy,
        &OperationControl::new(),
    )
    .unwrap();
    assert!(
        matches!(result, Err(PresentationConfigError::ResourceLimit(error)) if error.limit == "max_model_text_bytes")
    );
}

#[test]
fn deep_frozen_values_keep_iterative_clone_equality_and_drop() {
    let mut value = json!("leaf");
    for _ in 0..2_048 {
        value = Value::Object(Map::from_iter([("node".to_string(), value)]));
    }
    let config = PresentationConfig::try_from_frozen_parts_controlled(
        FrozenPresentationConfigParts::new(MermaidConfig::from_value(value)),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    let cloned = config.clone();
    assert_eq!(config, cloned);
    let json_clone = config
        .clone_value_bounded_controlled(usize::MAX, usize::MAX, &OperationControl::new())
        .unwrap()
        .unwrap();
    drop(config);
    drop(cloned);
    crate::json::drop_value_nonrecursive(json_clone);
}
