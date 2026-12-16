use super::*;
use merman_model::CancelReason;
use std::fmt::Write as _;

#[test]
fn bare_class_names_require_class_name_tokens() {
    let prefix = "classDiagram\nAnimal <|-- Duck\nclass Animal {\n  +String name\n}\n";
    for statement in ["@@@@", "class Bad@Name", "Bad^Name", "Foo!Bar"] {
        let source = format!("{prefix}{statement}\n");
        assert!(parse_class_model(&source).is_err(), "{statement}");
    }
    let source = format!(
        "{prefix}Animal\nclass `User@Host` {{\n  +String @name\n}}\nAnimal --> `User@Host` : @home\n"
    );
    assert!(parse_class_model(&source).is_ok());
}

#[test]
fn ignored_statement_actions_are_collected_only_on_demand() {
    let source = "classDiagram\r\nFirst\r\nSecond\r\n";
    let control = OperationControl::new();
    let lex = || ClassSyntax::lex(source, &control).unwrap();
    assert_eq!(
        lex()
            .into_actions(false, &control)
            .unwrap()
            .unwrap()
            .count(),
        0
    );

    let spans = lex()
        .into_actions(true, &control)
        .unwrap()
        .unwrap()
        .map(|action| {
            let ClassAction::WarnIgnoredStatement { span } = action else {
                panic!("only ignored statements were authored");
            };
            &source[span.start..span.end]
        })
        .collect::<Vec<_>>();
    assert_eq!(spans, ["First", "Second"]);
}

#[test]
fn class_model_replay_keeps_warning_prefix_and_grammar_priority() {
    let source = "classDiagram\r\nFirst\r\nclass C {\r\nmethod)\r\n}\r\nSecond\r\n";
    let config = MermaidConfig::empty_object();
    let control = OperationControl::new();
    let mut warnings = Vec::new();

    let result = ClassSyntax::lex(source, &control)
        .unwrap()
        .into_model(&config, "classDiagram", Some(&mut warnings), &control)
        .unwrap();
    assert!(matches!(
        result,
        Err(ClassModelError::Db(message)) if message == "Invalid class method signature"
    ));
    assert_eq!(warnings.len(), 1);
    let span = warnings[0].span.unwrap();
    assert_eq!(&source[span.start..span.end], "First");

    let source = format!("{source}class ");
    warnings.clear();
    let result = ClassSyntax::lex(&source, &control)
        .unwrap()
        .into_model(&config, "classDiagram", Some(&mut warnings), &control)
        .unwrap();
    assert!(matches!(
        result,
        Err(ClassModelError::Grammar(
            ClassSyntaxDiagnostic::UnexpectedEof { .. }
        ))
    ));
    assert!(warnings.is_empty());
}

#[test]
fn class_replay_keeps_nested_heads_and_tuple_members() {
    let source = concat!(
        "classDiagram\n",
        "class `Storage Box` ~Map~string, List~int~~, Set~Entry~~ [\"Store\"] {\n",
        "  +Tuple~(int, string)~ pair\n",
        "  +save(Tuple~(int, string)~ item) Result~Tuple~(int, string)~~$\n",
        "}\n",
        "`Storage Box`~Map~string, List~int~~~ --> Sink\n",
    );
    let control = OperationControl::new();
    let model = ClassSyntax::lex(source, &control)
        .unwrap()
        .into_model(
            &MermaidConfig::empty_object(),
            "classDiagram",
            None,
            &control,
        )
        .unwrap()
        .unwrap();
    let class = &model.classes["Storage Box"];
    assert_eq!(class.label, "Store");
    assert_eq!(class.type_param, "Map<string, List<int>>, Set<Entry>");
    assert_eq!(class.members[0].display_text, "+Tuple<(int, string)> pair");
    assert_eq!(class.methods[0].id, "save");
    assert_eq!(class.methods[0].classifier, "$");
    assert_eq!(
        class.methods[0].display_text,
        "+save(Tuple<(int, string)> item) : Result<Tuple<(int, string)>>"
    );
    assert_eq!(model.relations[0].id1, "Storage Box");
}

#[test]
#[cfg(feature = "editor-facts")]
fn normalized_names_preserve_their_authored_byte_spans() {
    let source = concat!(
        "classDiagram\r\n",
        "class Service API\r\n",
        "class `Quoted Name` 隣\r\n",
        "class Generic~T~ Next\r\n",
        "class Decl <<First Second>>\r\n",
    );
    let syntax = ClassSyntax::lex(source, &OperationControl::new()).unwrap();
    let names = syntax
        .events()
        .iter()
        .filter_map(|event| match event {
            Ok((start, Tok::Name(name), end)) => Some((name.as_str(), &source[*start..*end])),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            ("ServiceAPI", "Service API"),
            ("Quoted Name", "`Quoted Name`"),
            ("隣", "隣"),
            ("Generic~T~", "Generic~T~"),
            ("Next", "Next"),
            ("Decl", "Decl"),
            ("First", "First"),
            ("Second", "Second"),
        ]
    );
}

#[test]
#[cfg(feature = "editor-facts")]
fn lexical_expectations_preserve_recovery_slots_and_later_names() {
    let source =
        "classDiagram\r\ndirection sideways\r\nclick Service call handler(\r\nclass After\r\n";
    let control = OperationControl::new();
    let syntax = ClassSyntax::lex(source, &control).unwrap();
    let expectations = syntax
        .events()
        .iter()
        .filter_map(|event| {
            let error = event.as_ref().err()?;
            Some((
                error.expectation?,
                &source[error.span.start..error.span.end],
            ))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        expectations,
        [
            (ClassLexicalExpectation::Direction, "sideways"),
            (ClassLexicalExpectation::CallbackArguments, "("),
        ]
    );
    assert!(
        syntax.events().iter().any(|event| {
            matches!(event, Ok((_, ClassToken::Name(name), _)) if name == "After")
        })
    );
    assert!(matches!(
        syntax.into_actions(false, &control).unwrap(),
        Err(ClassSyntaxDiagnostic::Lexical(error)) if error.message == "invalid class direction"
    ));
}

#[test]
fn cancelled_syntax_construction_returns_the_operation_error() {
    let source = format!("classDiagram\n{}", "class C\n".repeat(256));
    let control = OperationControl::new();
    let syntax = ClassSyntax::lex(&source, &control).unwrap();
    control.cancel_after_checkpoints(2);
    let Err(cancelled) = syntax.into_actions(false, &control) else {
        panic!("Class action construction must observe cancellation");
    };
    assert_eq!(control.checkpoint(), Err(cancelled));
}

fn assert_carrier_work(source: &str, expected: (usize, usize, usize, usize)) {
    let control = OperationControl::new();
    let mut arena = ActionArena::default();
    let root = parser::parse(&mut arena, Lexer::new(source), &control)
        .unwrap()
        .expect("Class parser accepts the carrier workload");
    assert_eq!(arena.carrier_counts(), expected);
    let materialized = arena.into_actions(root).count();
    assert_eq!(materialized, expected.0);
    println!(
        "source_bytes={} action_records={} action_links={} class_id_records={} \
         class_id_links={} replayed_events={materialized}",
        source.len(),
        expected.0,
        expected.1,
        expected.2,
        expected.3,
    );
}

#[test]
fn grammar_carriers_attach_each_event_once_at_increasing_width_and_depth() {
    for size in [8, 128, 1_024] {
        let mut flat = String::from("classDiagram\n");
        for index in 0..size {
            writeln!(flat, "class C{index}").unwrap();
        }
        assert_carrier_work(&flat, (size, size - 1, 0, 0));

        let mut namespace = String::from("classDiagram\nnamespace N {\n");
        for index in 0..size {
            writeln!(namespace, "class C{index}").unwrap();
        }
        namespace.push_str("}\n");
        assert_carrier_work(&namespace, (size + 3, size + 2, size, size - 1));

        let mut nested = String::from("classDiagram\n");
        for index in 0..size {
            writeln!(nested, "namespace N{index} {{").unwrap();
        }
        nested.push_str("class Leaf\n");
        nested.push_str(&"}\n".repeat(size));
        assert_carrier_work(&nested, (size * 3 + 1, size * 3, 1, 0));
    }
}

#[test]
fn class_action_construction_observes_cancellation() {
    let source = format!("classDiagram\n{}", "class C\n".repeat(1_024));
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);
    let mut arena = ActionArena::default();
    let error = parser::parse(&mut arena, Lexer::new(&source), &control)
        .err()
        .expect("construction checkpoint interrupts the parser");
    assert!(arena.carrier_counts().0 < 1_024);
    assert_eq!(error.reason, CancelReason::Requested);
}

#[test]
fn classdef_target_lists_observe_cancellation() {
    let targets = (0..1_024)
        .map(|index| format!("C{index}"))
        .collect::<Vec<_>>()
        .join(",");
    let source = format!("classDiagram\nclassDef {targets} fill:red\n");
    let control = OperationControl::new();
    control.cancel_after_checkpoints(2);
    let mut arena = ActionArena::default();
    let error = parser::parse(&mut arena, Lexer::new(&source), &control)
        .err()
        .expect("target list parsing must observe cancellation before expansion");
    assert_eq!(arena.carrier_counts().0, 0);
    assert_eq!(error.reason, CancelReason::Requested);
}

fn parse_class_model(source: &str) -> Result<ClassDiagramModel, ClassModelError> {
    let control = OperationControl::new();
    ClassSyntax::lex(source, &control)
        .unwrap()
        .into_model(
            &MermaidConfig::empty_object(),
            "classDiagram",
            None,
            &control,
        )
        .unwrap()
}

fn assert_class_db_limit(source: &str, scope: &str, unit: &str) {
    let Err(ClassModelError::Db(message)) = parse_class_model(source) else {
        panic!("expected a Class database limit for {scope}");
    };
    assert!(
        message.starts_with(&format!("Class {scope} limit exceeded:")),
        "{message}"
    );
    assert!(message.contains(unit), "{message}");
}

#[test]
fn classdef_keeps_one_payload_and_preserves_repeated_target_order() {
    let raw = format!("fill:{}", "x".repeat(4_096));
    let source = format!("classDiagram\nclassDef {}d {raw}\n", "d,".repeat(128));
    let control = OperationControl::new();
    let syntax = ClassSyntax::lex(&source, &control).unwrap();
    let mut actions = syntax.into_actions(false, &control).unwrap().unwrap();
    let Some(ClassAction::DefineClasses { ids, raw: payload }) = actions.next() else {
        panic!("expected one definition action");
    };
    assert_eq!(ids, vec!["d"; 129]);
    assert_eq!(payload, raw);
    assert!(actions.next().is_none());

    let model =
        parse_class_model("classDiagram\nclass A\nclassDef d,e,d fill:red,color:fill\n").unwrap();
    assert_eq!(model.style_classes["d"].text_styles, ["color:bgFill"; 2]);
    assert_eq!(
        model.classes["A"].styles,
        ["fill:red", "color:fill"].repeat(3)
    );
}

#[test]
fn class_style_replay_limits_definition_fanout_and_appends() {
    let mut source = String::from("classDiagram\n");
    for index in 0..512 {
        writeln!(source, "class C{index}").unwrap();
    }
    writeln!(
        source,
        "classDef {}d fill:{}",
        "d,".repeat(16),
        "x".repeat(2_048)
    )
    .unwrap();
    assert_class_db_limit(&source, "style/interaction expansion", "UTF-8 bytes");

    let source = format!(
        "classDiagram\nclass a\ncssClass \"{}a\" {}\n",
        "a,".repeat(1_024),
        "界".repeat(6_000)
    );
    assert_class_db_limit(&source, "style/interaction expansion", "UTF-8 bytes");

    let source = format!(
        "classDiagram\nclass a\nstyle a {}fill:red\n",
        "fill:red,".repeat(200_000)
    );
    assert_class_db_limit(&source, "style/interaction expansion", "items");
}

#[test]
fn class_style_witnesses_count_toward_the_item_boundary() {
    for (padding, before, witness) in [
        (199_997, "", "style A fill:red\n"),
        (199_995, "", "classDef accent font-size:12px\n"),
        (
            199_988,
            "cssClass \"A\" accent\n",
            "classDef accent fill:red\n",
        ),
        (
            199_989,
            "classDef accent fill:red\n",
            "cssClass \"A\" accent\n",
        ),
    ] {
        let source = format!(
            "classDiagram\nclass A\nstyle A {}custom:x\n{before}{witness}",
            "custom:x,".repeat(padding - 1),
        );
        assert!(parse_class_model(&source).is_ok(), "{before}{witness}");
        let source = source.replacen("style A ", "style A custom:x,", 1);
        let Err(ClassModelError::Db(message)) = parse_class_model(&source) else {
            panic!("expected the witness to exceed the item budget: {before}{witness}");
        };
        assert_eq!(
            message,
            "Class style/interaction expansion limit exceeded: 200001 items (maximum 200000)"
        );
    }
}

#[test]
fn class_click_target_lists_preserve_link_tooltip_and_callback() {
    let model = parse_class_model(concat!(
        "classDiagram\nclass a\nclass b\n",
        "click `missing,a,b,a` href \"https://example.com/\" \"tip\" _self\n",
        "click `a,b` call f(value)\n",
    ))
    .unwrap();
    for id in ["a", "b"] {
        let class = &model.classes[id];
        assert_eq!(class.link.as_deref(), Some("https://example.com/"));
        assert_eq!(class.link_target.as_deref(), Some("_self"));
        assert_eq!(class.tooltip.as_deref(), Some("tip"));
        assert_eq!(class.callback.as_ref().unwrap()["args"], "value");
    }
    assert_eq!(
        model.classes["a"].css_classes,
        "default clickable clickable clickable"
    );
    assert_eq!(
        model.classes["b"].css_classes,
        "default clickable clickable"
    );

    let source = format!(
        "classDiagram\nclass a\nclick `{}a` call f({})\n",
        "a,".repeat(1_024),
        "x".repeat(17_000)
    );
    assert_class_db_limit(&source, "style/interaction expansion", "UTF-8 bytes");
}

#[test]
fn class_callback_preserves_line_break_semantics() {
    let cross_line = "classDiagram\nclass A\nclick A call f\n(value)\n";
    let Err(ClassModelError::Grammar(ClassSyntaxDiagnostic::UnexpectedToken {
        token: Tok::CallbackArgs(args),
        ..
    })) = parse_class_model(cross_line)
    else {
        panic!("expected the separate argument line to be rejected");
    };
    assert_eq!(args, "value");

    let multiline = "classDiagram\nclass A\nclick A call f(\n\"x\"\n)\n";
    let model = parse_class_model(multiline).unwrap();
    let callback = model.classes["A"].callback.as_ref().unwrap();
    assert_eq!(callback["function"], "f");
    assert_eq!(callback["args"], "\"x\"");

    let unclosed = format!(
        "classDiagram\nclass a\n{}",
        "click a call f(\n".repeat(8_192)
    );
    let Err(ClassModelError::Grammar(ClassSyntaxDiagnostic::Lexical(error))) =
        parse_class_model(&unclosed)
    else {
        panic!("expected unclosed callback arguments to be rejected");
    };
    assert!(error.message.contains("Unterminated callback arguments"));
}

#[test]
fn class_click_prepares_each_tooltip_and_url_once() {
    let config = MermaidConfig::empty_object();
    let checkpoint_cost = |ids: &str, action: fn(String) -> ClassAction| {
        (0..128)
            .find(|&limit| {
                let mut db = ClassDb::new(&config);
                let control = OperationControl::new();
                db.apply(ClassAction::AddClass { id: "a".into() }, None, &control)
                    .unwrap();
                control.cancel_after_checkpoints(limit);
                db.apply(action(ids.to_owned()), None, &control).is_ok()
            })
            .expect("single target fits the checkpoint allowance")
    };
    let repeated = format!("{}a", "a,".repeat(63));
    for action in [
        (|id| ClassAction::SetTooltip {
            id,
            tooltip: "<b>tip</b>".into(),
        }) as fn(String) -> ClassAction,
        |id| ClassAction::SetLink {
            id,
            url: "https://example.com/".into(),
            target: Some("_self".into()),
        },
    ] {
        assert_eq!(
            checkpoint_cost("a", action),
            checkpoint_cost(&repeated, action)
        );
    }
}

#[test]
fn class_replay_checkpoints_inside_fanout_and_namespace_loops() {
    let config = MermaidConfig::empty_object();
    let mut db = ClassDb::new(&config);
    let control = OperationControl::new();
    for index in 0..256 {
        db.apply(
            ClassAction::AddClass {
                id: format!("C{index}"),
            },
            None,
            &control,
        )
        .unwrap();
    }
    for (steps, action) in [
        (
            4,
            ClassAction::DefineClasses {
                ids: vec!["unmatched".into()],
                raw: "fill:red".into(),
            },
        ),
        (
            1,
            ClassAction::SetCssClass {
                ids: "absent,".repeat(256),
                css_class: "accent".into(),
            },
        ),
        (
            1,
            ClassAction::SetTooltip {
                id: "absent,".repeat(256),
                tooltip: "tip".into(),
            },
        ),
        (
            1,
            ClassAction::AddNamespace {
                id: format!("{}X", "N.".repeat(256)),
                label: None,
            },
        ),
    ] {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(steps);
        let Err(budget::ReplayError::Cancelled(error)) = db.apply(action, None, &control) else {
            panic!("replay must checkpoint within an action");
        };
        assert_eq!(error.reason, CancelReason::Requested);
    }
}

#[test]
fn class_member_batch_and_model_conversion_observe_cancellation() {
    let config = MermaidConfig::empty_object();
    let control = OperationControl::new();
    let mut db = ClassDb::new(&config);
    let add_members = || ClassAction::AddMembers {
        id: "A~T~".into(),
        members: vec!["+value".into(); 256],
    };
    let cancel_members = OperationControl::new();
    cancel_members.cancel_after_checkpoints(1);
    assert!(matches!(
        db.apply(add_members(), None, &cancel_members),
        Err(budget::ReplayError::Cancelled(error)) if error.reason == CancelReason::Requested
    ));

    let mut db = ClassDb::new(&config);
    db.apply(add_members(), None, &control).unwrap();
    let cancel_conversion = OperationControl::new();
    cancel_conversion.cancel_after_checkpoints(4);
    assert_eq!(
        db.into_semantic_model("classDiagram", &cancel_conversion)
            .unwrap_err()
            .reason,
        CancelReason::Requested
    );

    let mut db = ClassDb::new(&config);
    let source = format!("classDiagram\n{}", "A --> B\n".repeat(256));
    for action in ClassSyntax::lex(&source, &control)
        .unwrap()
        .into_actions(false, &control)
        .unwrap()
        .unwrap()
    {
        db.apply(action, None, &control).unwrap();
    }
    let cancel_relations = OperationControl::new();
    cancel_relations.cancel_after_checkpoints(4);
    assert_eq!(
        db.into_semantic_model("classDiagram", &cancel_relations)
            .unwrap_err()
            .reason,
        CancelReason::Requested
    );

    let cancel_return = OperationControl::new();
    cancel_return.cancel_after_checkpoints(0);
    assert_eq!(
        ClassDb::new(&config)
            .into_semantic_model("classDiagram", &cancel_return)
            .unwrap_err()
            .reason,
        CancelReason::Requested
    );
}

#[test]
fn class_namespace_replay_preserves_qualified_parents_and_unique_members() {
    let model = parse_class_model(concat!(
        "classDiagram\nnamespace a.b {\nnamespace c {\nclass X\nclass X\n}\n}\n",
        "namespace a[\"Renamed\"] {\nclass Y\n}\n",
    ))
    .unwrap();
    assert_eq!(model.namespaces["a"].parent, None);
    assert_eq!(model.namespaces["a"].label, "Renamed");
    assert!(model.namespaces["a"].explicit);
    assert_eq!(model.namespaces["a.b"].parent.as_deref(), Some("a"));
    assert_eq!(model.namespaces["a.b.c"].parent.as_deref(), Some("a.b"));
    assert_eq!(model.namespaces["a.b.c"].class_ids, ["X"]);
    assert_eq!(model.classes["X"].parent.as_deref(), Some("a.b.c"));
}

#[test]
fn class_namespace_replay_handles_repeated_members_under_a_long_parent() {
    let long_parent = "N".repeat(32_768);
    let source = format!(
        "classDiagram\nnamespace {long_parent} {{\n{}class X~T~\n}}\n\
         namespace Short {{\nclass X\n}}\nnamespace {long_parent} {{\nclass X\nnote \"tip\"\n}}\n\
         {long_parent}.X --> Y\n",
        "class X\n".repeat(16_384),
    );
    let model = parse_class_model(&source).unwrap();
    assert_eq!(
        model.classes["X"].parent.as_deref(),
        Some(long_parent.as_str())
    );
    assert!(model.namespaces["Short"].class_ids.is_empty());
    assert_eq!(model.namespaces[&long_parent].class_ids, ["X"]);
    assert_eq!(model.namespaces[&long_parent].note_ids, ["note0"]);
    assert_eq!(
        model.namespace_facade_aliases[&format!("{long_parent}.X")],
        "X"
    );
}

#[test]
fn class_namespace_replay_counts_shared_ancestor_probes() {
    let prefix = format!("{}{}", "N".repeat(4_096), ".n".repeat(63));
    let mut source = String::from("classDiagram\n");
    for index in 0..96 {
        writeln!(source, "namespace {prefix}.Leaf{index} {{\nclass X\n}}").unwrap();
    }
    assert_class_db_limit(&source, "namespace expansion", "UTF-8 bytes");
}

#[test]
fn class_namespace_replay_limits_depth_and_qualified_text() {
    let nested = |depth, name: &str| {
        format!(
            "classDiagram\n{}class X\n{}",
            format!("namespace {name} {{\n").repeat(depth),
            "}\n".repeat(depth)
        )
    };
    let maximum = budget::MAX_NAMESPACE_NESTING_DEPTH;
    let model = parse_class_model(&nested(maximum, "n")).unwrap();
    let leaf = format!("{}n", "n.".repeat(maximum - 1));
    assert_eq!(model.namespaces.len(), maximum);
    assert_eq!(model.classes["X"].parent.as_deref(), Some(leaf.as_str()));
    assert_class_db_limit(&nested(maximum + 1, "n"), "namespace nesting", "levels");
    assert_class_db_limit(
        &nested(128, &"n".repeat(1_024)),
        "namespace expansion",
        "UTF-8 bytes",
    );
    let source = format!(
        "classDiagram\nnamespace {}n {{\nclass X\n}}\n",
        "n.".repeat(maximum)
    );
    assert_class_db_limit(&source, "namespace nesting", "levels");
}
