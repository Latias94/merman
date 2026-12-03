use super::*;
use crate::state::StateSyntax;

fn parse_document(source: &str, control: &OperationControl) -> StateDocumentScratch {
    let document = StateSyntax::lex(source, control)
        .unwrap()
        .into_document(control)
        .unwrap()
        .expect("real State grammar accepts the fixture");
    StateDocumentScratch::from_parsed_parts(document.builder, document.root)
}

fn state_source(source: &str, control: &OperationControl) -> StateSource {
    StateSyntax::lex(source, control)
        .unwrap()
        .into_source(control)
        .unwrap()
        .unwrap()
}

fn state_model(source: &str) -> StateDiagramModel {
    let control = OperationControl::new();
    state_source(source, &control)
        .into_semantic_model_controlled(&MermaidConfig::empty_object(), &control)
        .unwrap()
        .unwrap()
}

#[test]
fn typed_relations_keep_root_order_and_the_last_self_loop_label() {
    let model = state_model(concat!(
        "stateDiagram-v2\n",
        "A --> A: first\nA --> B: middle\nB --> A\nA --> A: last\nA --> B: repeated\n",
        "state Outer {\n  X --> Y: nested\n}\n",
    ));
    assert_eq!(
        model
            .relations
            .iter()
            .map(|relation| (
                relation.id1.as_str(),
                relation.id2.as_str(),
                relation.relation_title.as_deref()
            ))
            .collect::<Vec<_>>(),
        [
            ("A", "A", Some("last")),
            ("A", "B", Some("middle")),
            ("B", "A", None),
            ("A", "B", Some("repeated")),
        ]
    );
    assert_eq!(model.edges.len(), 6);
}

#[test]
fn deep_repeated_state_relations_keep_the_exact_hierarchy() {
    use std::fmt::Write as _;

    const DEPTH: usize = 128;
    const RELATIONS: usize = 4_000;
    for (from, ancestor_visits) in [("Outer", DEPTH), ("A", 0)] {
        let mut source = String::from("stateDiagram-v2\nstate Outer {\n");
        for depth in 1..DEPTH {
            writeln!(source, "state Level{depth} {{").unwrap();
        }
        source.push_str(&format!("{from} --> Leaf\n").repeat(RELATIONS));
        source.push_str(&"}\n".repeat(DEPTH));

        let control = OperationControl::new();
        let StateSource(db) = state_source(&source, &control);
        let graph = build_state_graph(
            &db.document,
            &db.states,
            &db.style_classes,
            &MermaidConfig::empty_object(),
            true,
            &control,
        )
        .unwrap();
        assert_eq!(
            graph.containment_visits,
            ContainmentVisits {
                assignments: DEPTH - 1 + 2 * RELATIONS,
                ancestors: ancestor_visits,
            }
        );
        assert_eq!(
            graph.nodes.len(),
            DEPTH + if from == "Outer" { 1 } else { 2 }
        );
        assert_eq!(graph.edges.len(), RELATIONS);
        assert!(
            graph
                .edges
                .iter()
                .all(|edge| edge.start == from && edge.end == "Leaf")
        );
        let mut parent = None;
        for (depth, node) in graph.nodes[..DEPTH].iter().enumerate() {
            let expected = if depth == 0 {
                "Outer".to_owned()
            } else {
                format!("Level{depth}")
            };
            assert_eq!(node.id, expected);
            assert_eq!(node.parent_id.as_deref(), parent);
            assert!(node.is_group);
            parent = Some(node.id.as_str());
        }
        let leaves: Vec<_> = graph.nodes[DEPTH..]
            .iter()
            .map(|node| {
                assert_eq!(node.parent_id.as_deref(), parent);
                node.id.as_str()
            })
            .collect();
        assert_eq!(
            leaves,
            if from == "Outer" {
                &["Leaf"][..]
            } else {
                &["A", "Leaf"][..]
            }
        );
    }
}

#[test]
fn deep_state_chain_stops_each_cycle_check_at_the_immediate_parent() {
    use std::fmt::Write as _;

    const DEPTH: usize = 128;
    let mut source = String::from("stateDiagram-v2\n");
    for depth in 0..DEPTH {
        writeln!(source, "state Level{depth} {{").unwrap();
    }
    for depth in (0..DEPTH).rev() {
        if depth > 0 {
            writeln!(source, "Level{} --> Leaf{depth}", depth - 1).unwrap();
        }
        source.push_str("}\n");
    }

    let control = OperationControl::new();
    let StateSource(db) = state_source(&source, &control);
    let graph = build_state_graph(
        &db.document,
        &db.states,
        &db.style_classes,
        &MermaidConfig::empty_object(),
        true,
        &control,
    )
    .unwrap();
    assert_eq!(graph.containment_visits.ancestors, 2 * (DEPTH - 1));
    assert_eq!(graph.edges.len(), DEPTH - 1);
    let parents: HashMap<_, _> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.parent_id.as_deref()))
        .collect();
    assert_eq!(parents["Level0"], None);
    for depth in 1..DEPTH {
        let container = format!("Level{depth}");
        let parent = format!("Level{}", depth - 1);
        assert_eq!(parents[container.as_str()], Some(parent.as_str()));
        assert_eq!(
            parents[format!("Leaf{depth}").as_str()],
            Some(container.as_str())
        );
    }
}

#[test]
fn state_ancestor_cache_resumes_after_cancellation_mid_scan() {
    const DEPTH: usize = 192;
    let chain: Vec<_> = (0..DEPTH).map(|depth| format!("Level{depth}")).collect();
    let mut containment = StateContainment::default();
    let control = OperationControl::new();
    for pair in chain.windows(2) {
        containment
            .try_set_parent(&pair[1], &pair[0], &control)
            .unwrap();
    }
    let root = chain[0].as_str();
    let deepest = chain[DEPTH - 1].as_str();
    control.cancel_after_checkpoints(2);
    assert!(containment.try_set_parent(root, deepest, &control).is_err());
    assert!(!containment.parents.contains_key(root));
    assert_eq!(containment.cached_ancestors_for, Some(deepest));
    assert_eq!(containment.cached_ancestors.len(), 129);
    assert_eq!(containment.next_cursor, Some(chain[DEPTH - 130].as_str()));
    assert_eq!(containment.visits.ancestors, 129);

    let control = OperationControl::new();
    let immediate_parent = chain[DEPTH - 2].as_str();
    containment
        .try_set_parent(immediate_parent, deepest, &control)
        .unwrap();
    assert_eq!(containment.visits.ancestors, 129);
    containment.try_set_parent(root, deepest, &control).unwrap();
    assert_eq!(containment.next_cursor, None);
    assert_eq!(containment.visits.ancestors, DEPTH);
    assert!(!containment.parents.contains_key(root));
}

#[test]
fn state_note_group_checks_cancellation_before_inserting_the_note() {
    let StateSource(mut db) = state_source(
        "stateDiagram-v2\nstate A\nnote right of A : remember\n",
        &OperationControl::new(),
    );
    db.states
        .insert(format!("A{NOTE_ID}-0"), db.states["A"].clone());
    let build = |successful_checkpoints| {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(successful_checkpoints);
        build_state_graph(
            &db.document,
            &db.states,
            &db.style_classes,
            &MermaidConfig::empty_object(),
            true,
            &control,
        )
    };
    assert!(matches!(build(1), Err(StateBuildError::Cancelled(_))));
    assert!(matches!(
        build(2),
        Err(StateBuildError::Semantic(message)) if message.contains("conflicts with generated note id")
    ));
}

#[test]
fn state_ancestor_cache_refreshes_after_reparenting_its_leaf_and_checks_cancellation() {
    let control = OperationControl::new();
    let mut containment = StateContainment::default();
    for (child, parent) in [("Inner", "Outer"), ("Leaf", "Inner"), ("Outer", "Leaf")] {
        containment.try_set_parent(child, parent, &control).unwrap();
    }
    assert_eq!(containment.cached_ancestors_for, Some("Leaf"));
    assert_eq!(containment.visits.ancestors, 3);

    containment
        .try_set_parent("Leaf", "Other", &control)
        .unwrap();
    assert_eq!(containment.cached_ancestors_for, None);
    containment
        .try_set_parent("Outer", "Leaf", &control)
        .unwrap();
    assert_eq!(containment.visits.ancestors, 5);
    assert_eq!(containment.parents["Outer"], "Leaf");

    control.cancel();
    assert!(
        containment
            .try_set_parent("Other", "Leaf", &control)
            .is_err()
    );
    assert!(!containment.parents.contains_key("Other"));
}

#[test]
fn state_reparenting_drops_cycles_and_keeps_the_last_valid_assignment() {
    let model = state_model(
        "\
stateDiagram-v2
state A {
  state B {
    state C {
      A --> C
    }
  }
  A --> A
}
state D {
  B --> B
  state E {
    C --> C
  }
  C --> C
}
state C {
  D --> C
}
B --> C
",
    );
    let parents: HashMap<_, _> = model
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.parent_id.as_deref()))
        .collect();
    assert_eq!(
        parents,
        HashMap::from([
            ("A", None),
            ("B", Some("D")),
            ("C", Some("D")),
            ("D", None),
            ("E", Some("D")),
        ])
    );
}

#[test]
fn deep_state_memberships_are_linear_and_cycle_ancestor_hops_are_metered() {
    use std::fmt::Write as _;

    const LINKS: usize = 512;
    let mut source = String::from("stateDiagram-v2\n");
    for parent in 0..LINKS {
        writeln!(&mut source, "state S{parent} {{\n  S{}\n}}", parent + 1).unwrap();
    }
    writeln!(&mut source, "S{LINKS}").unwrap();
    let make_db = |suffix: &str| {
        let control = OperationControl::new();
        StateSyntax::lex(&(source.clone() + suffix), &control)
            .unwrap()
            .into_source(&control)
            .unwrap()
            .unwrap()
            .0
    };
    let same_parent = make_db("state S0 {\n  S1\n}\n");
    let would_cycle = make_db(&format!("state S{LINKS} {{\n  S0\n}}\n"));
    let build = |db: &StateDb, allowance| {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(allowance);
        build_state_graph(
            &db.document,
            &db.states,
            &db.style_classes,
            &MermaidConfig::default(),
            #[cfg(feature = "presentation")]
            false,
            &control,
        )
    };

    let mut low = 0;
    let mut high = 4 * LINKS;
    assert!(build(&same_parent, high).is_ok());
    while low < high {
        let middle = low + (high - low) / 2;
        if build(&same_parent, middle).is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    // `StateContainment::would_create_containment_cycle` checks once on entry and every 128 hops.
    const HOP_CHECKPOINTS: usize = 1 + LINKS.div_ceil(128);
    assert!(matches!(
        build(&would_cycle, low + HOP_CHECKPOINTS - 1),
        Err(StateBuildError::Cancelled(_))
    ));
    let graph = build(&would_cycle, low + HOP_CHECKPOINTS).unwrap();
    assert_eq!(graph.nodes.len(), LINKS + 1);
    assert_eq!(graph.nodes[0].id, "S0");
    assert_eq!(graph.nodes[0].parent_id, None);
    for (slot, node) in graph.nodes.iter().enumerate().skip(1) {
        assert_eq!(
            node.parent_id.as_deref(),
            Some(format!("S{}", slot - 1).as_str())
        );
    }
}

#[test]
fn composite_state_upgrades_prior_transition_target_to_choice_fork_join() {
    let source = "\
stateDiagram-v2
state Root {
  state Nested {
    [*] --> Triage
    state Triage <<choice>>
    Triage --> Split
    state Split <<fork>>
    Split --> Left
    Split --> Right
    Left --> Merge
    Right --> Merge
    state Merge <<join>>
    Merge --> [*]
  }
}
";
    let control = OperationControl::new();
    let parse = || {
        StateSyntax::lex(source, &control)
            .unwrap()
            .into_source(&control)
            .unwrap()
            .unwrap()
    };

    for (config, shapes) in [
        (
            MermaidConfig::from_value(json!({"layout": "shoal"})),
            ["choice", "fork", "join"],
        ),
        (MermaidConfig::empty_object(), ["rect"; 3]),
    ] {
        let semantic = parse()
            .into_semantic_model_controlled(&config, &control)
            .unwrap()
            .unwrap();
        let render = parse()
            .into_render_model_controlled(&config, &control)
            .unwrap()
            .unwrap();
        for (id, shape) in ["Triage", "Split", "Merge"].into_iter().zip(shapes) {
            let node = semantic.nodes.iter().find(|node| node.id == id).unwrap();
            let rendered = render.nodes.iter().find(|node| node.id == id).unwrap();
            assert_eq!(node.shape, shape, "{id}");
            assert_eq!(node.parent_id.as_deref(), Some("Nested"), "{id}");
            assert_eq!(rendered.shape, node.shape, "{id}");
            assert_eq!(rendered.parent_id, node.parent_id, "{id}");
        }
    }
}

#[test]
fn state_consuming_projection_moves_owned_payloads_without_copying() {
    let source = concat!(
        "stateDiagram-v2\ndirection LR\naccTitle: Owned title\naccDescr: Owned description\n",
        "state \"Ready label\" as Ready\nReady: Owned detail\n",
        "note right of Ready : Owned note\n",
        "classDef active fill:red,color:blue\nclassDef other stroke:black\n",
        "class Ready active\nstyle Ready fill:green,font-weight:bold\n",
        "Ready --> Done: Owned transition\n[*] --> Ready: Entry\n",
        "click Ready \"https://example.com/first\" \"First tip\"\n",
        "click Ready \"https://example.com/second\" \"Second tip\"\n",
        "click Done \"https://example.com/only\" \"Only tip\"\n",
    );
    let control = OperationControl::new();
    let document = parse_document(source, &control);
    let mut db = StateDb::new();
    db.set_root_doc(document, &control).unwrap();
    // This legacy AST slot has no authored grammar production; populate its actual DB owner.
    db.set_text_style("Ready", "font-size:17px");

    // This proof exercises no-slack Vec storage transfer, including buffer identity.
    // Compact before pointer capture; the separate slack test covers retained capacity.
    let compact = |values: Vec<String>| values.into_boxed_slice().into_vec();
    for state in db.states.values_mut() {
        for values in [
            &mut state.descriptions,
            &mut state.classes,
            &mut state.styles,
            &mut state.text_styles,
        ] {
            *values = compact(std::mem::take(values));
            assert_eq!(values.capacity(), values.len());
        }
    }
    for class in db.style_classes.values_mut() {
        for values in [&mut class.styles, &mut class.text_styles] {
            *values = compact(std::mem::take(values));
            assert_eq!(values.capacity(), values.len());
        }
    }

    let document_storage = db.document.root_statements().as_ptr();
    let common = (
        db.direction.as_ref().unwrap().as_ptr(),
        db.acc_title.as_ref().unwrap().as_ptr(),
        db.acc_descr.as_ref().unwrap().as_ptr(),
    );
    let state_keys = db
        .state_order
        .iter()
        .map(|key| (key.clone(), key.as_ptr()))
        .collect::<Vec<_>>();
    assert_eq!(db.state_order, ["Ready", "Done", "root_start"]);
    let ready = &db.states["Ready"];
    assert!(ready.descriptions.iter().all(|value| !value.is_empty()));
    let record = (
        ready.id.as_ptr(),
        ready.ty.as_ptr(),
        ready.descriptions.as_ptr(),
        ready.classes.as_ptr(),
        ready.styles.as_ptr(),
        ready.text_styles.as_ptr(),
    );
    let payloads = ready
        .descriptions
        .iter()
        .chain(&ready.classes)
        .chain(&ready.styles)
        .chain(&ready.text_styles)
        .map(|value| value.as_ptr())
        .collect::<Vec<_>>();
    let note = ready.note.as_ref().unwrap();
    let note_payloads = (note.position.as_ref().unwrap().as_ptr(), note.text.as_ptr());
    let class_payloads = db
        .style_classes
        .iter()
        .map(|(key, class)| {
            (
                key.clone(),
                key.as_ptr(),
                class.id.as_ptr(),
                class.styles.as_ptr(),
                class.text_styles.as_ptr(),
                class
                    .styles
                    .iter()
                    .chain(&class.text_styles)
                    .map(|value| value.as_ptr())
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    let link_payloads = db
        .links
        .iter()
        .map(|(key, declarations)| {
            (
                key.clone(),
                key.as_ptr(),
                declarations
                    .iter()
                    .map(|link| (link.url.as_ptr(), link.tooltip.as_ptr()))
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();

    let model = StateSource(db)
        .into_render_model_controlled(&MermaidConfig::empty_object(), &control)
        .unwrap()
        .unwrap();

    assert_eq!(
        model
            .document
            .get(model.document.root().unwrap())
            .unwrap()
            .as_ptr(),
        document_storage
    );
    assert_eq!(
        (
            model.direction.as_ptr(),
            model.acc_title.as_ref().unwrap().as_ptr(),
            model.acc_descr.as_ref().unwrap().as_ptr()
        ),
        common
    );
    assert_eq!(model.direction, "LR");
    assert_eq!(model.acc_title.as_deref(), Some("Owned title"));
    assert_eq!(model.acc_descr.as_deref(), Some("Owned description"));
    for (id, pointer) in state_keys {
        assert_eq!(model.states.get_key_value(&id).unwrap().0.as_ptr(), pointer);
    }
    let ready = &model.states["Ready"];
    assert_eq!(
        (
            ready.id.as_ptr(),
            ready.state_type.as_ptr(),
            ready.descriptions.as_ptr(),
            ready.classes.as_ptr(),
            ready.styles.as_ptr(),
            ready.text_styles.as_ptr()
        ),
        record
    );
    assert_eq!(
        ready
            .descriptions
            .iter()
            .chain(&ready.classes)
            .chain(&ready.styles)
            .chain(&ready.text_styles)
            .map(|value| value.as_ptr())
            .collect::<Vec<_>>(),
        payloads
    );
    assert_eq!(ready.state_type, "default");
    assert_eq!(model.states["root_start"].start, Some(true));
    assert!(ready.doc.is_none());
    assert_eq!(ready.descriptions, ["Ready label", "Owned detail"]);
    assert_eq!(ready.classes, ["active"]);
    assert_eq!(ready.styles, ["fill:green", "font-weight:bold"]);
    assert_eq!(ready.text_styles, ["font-size:17px"]);
    let note = ready.note.as_ref().unwrap();
    assert_eq!(
        (note.position.as_ref().unwrap().as_ptr(), note.text.as_ptr()),
        note_payloads
    );
    assert_eq!(note.position.as_deref(), Some("right of"));
    assert_eq!(note.text, "Owned note");
    assert_eq!(
        model
            .relations
            .iter()
            .map(|relation| (
                relation.id1.as_str(),
                relation.id2.as_str(),
                relation.relation_title.as_deref()
            ))
            .collect::<Vec<_>>(),
        [
            ("Ready", "Done", Some("Owned transition")),
            ("root_start", "Ready", Some("Entry"))
        ]
    );
    assert_eq!(
        model
            .style_classes
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["active", "other"]
    );
    for (id, key_pointer, id_pointer, styles_pointer, text_styles_pointer, payloads) in
        class_payloads
    {
        let (key, class) = model.style_classes.get_key_value(&id).unwrap();
        assert_eq!(
            (
                key.as_ptr(),
                class.id.as_ptr(),
                class.styles.as_ptr(),
                class.text_styles.as_ptr()
            ),
            (key_pointer, id_pointer, styles_pointer, text_styles_pointer)
        );
        assert_eq!(
            class
                .styles
                .iter()
                .chain(&class.text_styles)
                .map(|value| value.as_ptr())
                .collect::<Vec<_>>(),
            payloads
        );
    }
    assert_eq!(
        model.style_classes["active"].styles,
        ["fill:red", "color:blue"]
    );
    assert_eq!(model.style_classes["active"].text_styles, ["fill:blue"]);
    assert_eq!(model.style_classes["other"].styles, ["stroke:black"]);
    assert!(model.style_classes["other"].text_styles.is_empty());
    for (id, key_pointer, pointers) in link_payloads {
        let (key, links) = model.links.get_key_value(&id).unwrap();
        assert_eq!(key.as_ptr(), key_pointer);
        let links = match links {
            StateLinks::One(link) => {
                assert_eq!(id, "Done");
                std::slice::from_ref(link)
            }
            StateLinks::Many(links) => {
                assert_eq!(id, "Ready");
                links.as_slice()
            }
        };
        assert_eq!(
            links
                .iter()
                .map(|link| (link.url.as_ptr(), link.tooltip.as_ptr()))
                .collect::<Vec<_>>(),
            pointers
        );
    }
    let StateLinks::One(link) = &model.links["Done"] else {
        panic!("one link retains the historical One representation");
    };
    assert_eq!(link.url, "https://example.com/only");
    assert_eq!(link.tooltip, "Only tip");
    let StateLinks::Many(links) = &model.links["Ready"] else {
        panic!("repeated links retain their source order");
    };
    assert_eq!(
        links
            .iter()
            .map(|link| (link.url.as_str(), link.tooltip.as_str()))
            .collect::<Vec<_>>(),
        [
            ("https://example.com/first", "First tip"),
            ("https://example.com/second", "Second tip")
        ]
    );
}

#[test]
fn state_consuming_projection_compacts_vec_slack_without_copying_strings() {
    let source = concat!(
        "stateDiagram-v2\nstate \"Ready label\" as Ready\nReady: Owned detail\n",
        "classDef active fill:red,color:blue\nclass Ready active\n",
        "style Ready fill:green,font-weight:bold\nReady --> Done\n",
    );
    let control = OperationControl::new();
    let document = parse_document(source, &control);
    let mut db = StateDb::new();
    db.set_root_doc(document, &control).unwrap();
    // This legacy AST slot has no authored grammar production; populate its actual DB owner.
    db.set_text_style("Ready", "font-size:17px");

    // Keep expected contents independent of both DB and projected model allocations.
    let expected: [&[&str]; 6] = [
        &["Ready label", "Owned detail"],
        &["active"],
        &["fill:green", "font-weight:bold"],
        &["font-size:17px"],
        &["fill:red", "color:blue"],
        &["fill:blue"],
    ];
    let ready = db.states.get_mut("Ready").unwrap();
    let active = db.style_classes.get_mut("active").unwrap();
    let fields = [
        &mut ready.descriptions,
        &mut ready.classes,
        &mut ready.styles,
        &mut ready.text_styles,
        &mut active.styles,
        &mut active.text_styles,
    ];
    let payloads = fields
        .into_iter()
        .zip(expected)
        .map(|(values, expected)| {
            assert_eq!(values.as_slice(), expected);
            assert!(!values.is_empty());
            assert!(values.iter().all(|value| !value.is_empty()));
            values.reserve(17);
            assert!(values.capacity() > values.len());
            values
                .iter()
                .map(|value| value.as_ptr())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    let model = StateSource(db)
        .into_render_model_controlled(&MermaidConfig::empty_object(), &control)
        .unwrap()
        .unwrap();

    let ready = &model.states["Ready"];
    let active = &model.style_classes["active"];
    let fields = [
        &ready.descriptions,
        &ready.classes,
        &ready.styles,
        &ready.text_styles,
        &active.styles,
        &active.text_styles,
    ];
    for ((values, expected), pointers) in fields.into_iter().zip(expected).zip(payloads) {
        assert_eq!(values.capacity(), values.len());
        assert_eq!(values.as_slice(), expected);
        assert_eq!(
            values
                .iter()
                .map(|value| value.as_ptr())
                .collect::<Vec<_>>(),
            pointers
        );
    }
}

#[test]
fn state_container_color_slots_follow_mermaid_depth_first_order() {
    let control = OperationControl::new();
    let source = "stateDiagram-v2\nstate A {\n  [*] --> A1\n}\nstate B {\n  [*] --> B1\n}\n";
    let model = StateSyntax::lex(source, &control)
        .unwrap()
        .into_source(&control)
        .unwrap()
        .unwrap()
        .into_render_model_controlled(&MermaidConfig::empty_object(), &control)
        .unwrap()
        .unwrap();
    let a = model
        .nodes
        .iter()
        .find(|node| node.id == "A")
        .expect("A group");
    let b = model
        .nodes
        .iter()
        .find(|node| node.id == "B")
        .expect("B group");
    assert_eq!(a.color_index, Some(0));
    assert_eq!(b.color_index, Some(1));
}

#[test]
fn state_consuming_projection_preserves_programmatic_hidden_note_inputs() {
    let control = OperationControl::new();
    let source = "stateDiagram-v2\nnote right of Legacy : Hidden legacy text\n";
    let mut document = parse_document(source, &control);
    let root = document.root.unwrap();
    // The legacy hidden-note representation is programmatic, not authored grammar syntax.
    let [StateStatement::State(state)] = document.get_mut(root).as_mut_slice() else {
        panic!("real grammar produces the positioned-note owner");
    };
    state.note.as_mut().unwrap().position = None;
    let mut db = StateDb::new();
    db.set_root_doc(document, &control).unwrap();
    let model = StateSource(db)
        .into_render_model_controlled(&MermaidConfig::empty_object(), &control)
        .unwrap()
        .unwrap();

    let note = model.states["Legacy"].note.as_ref().unwrap();
    assert_eq!(note.text, "Hidden legacy text");
    assert_eq!(note.position, None);
    assert_eq!(
        model
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .collect::<Vec<_>>(),
        ["Legacy----parent", "Legacy----note-0", "Legacy"]
    );
    let group = &model.nodes[0];
    let note_node = &model.nodes[1];
    assert_eq!(
        (
            group.shape.as_str(),
            group.is_group,
            group.position.as_deref()
        ),
        ("noteGroup", true, None)
    );
    assert_eq!(note_node.shape, "note");
    assert_eq!(
        note_node.label.as_ref().and_then(Value::as_str),
        Some("Hidden legacy text")
    );
    assert_eq!(note_node.position, None);
    assert_eq!(note_node.parent_id.as_deref(), Some("Legacy----parent"));
    assert_eq!(group.label, note_node.label);
    assert_eq!(model.edges.len(), 1);
    let edge = &model.edges[0];
    assert_eq!(
        (
            edge.start.as_str(),
            edge.end.as_str(),
            edge.classes.as_str()
        ),
        ("Legacy", "Legacy----note-0", "transition note-edge")
    );
    assert!(edge.arrow_type_end.is_empty());
}

#[test]
fn state_generated_note_rejects_nested_relation_endpoints() {
    let control = OperationControl::new();
    let config = MermaidConfig::empty_object();
    let source =
        "stateDiagram-v2\nnote right of A : Generated note\nstate Panel {\n  From --> To\n}\n";
    for colliding_source in [false, true] {
        let mut document = parse_document(source, &control);
        let [StateStatement::State(_), StateStatement::State(panel)] = document.root_statements()
        else {
            panic!("expected a note owner and the nested Panel");
        };
        let nested = panel.doc.unwrap();
        let [StateStatement::Relation(relation)] = document.get_mut(nested).as_mut_slice() else {
            panic!("expected a nested transition");
        };
        let endpoint = if colliding_source {
            &mut relation.state1
        } else {
            &mut relation.state2
        };
        endpoint.id = "A----note-0".to_owned();
        let mut db = StateDb::new();
        db.set_root_doc(document, &control).unwrap();
        let error = StateSource(db)
            .into_semantic_model_controlled(&config, &control)
            .unwrap()
            .expect_err("the nested transition endpoint owns the note id");
        let StateModelError::Graph(message) = error else {
            panic!("expected an identity conflict, got {error:?}");
        };
        assert_eq!(
            message,
            "Authored state id `A----note-0` conflicts with generated note id for state `A`"
        );
    }
}

#[test]
fn state_semantic_model_does_not_collect_dom_ids_with_presentation_enabled() {
    let source = "stateDiagram-v2\nstate Outer {\n[*] --> A\nnote right of A : remember\n}\n";
    let control = OperationControl::new();
    let config = MermaidConfig::empty_object();
    let parse = || {
        StateSyntax::lex(source, &control)
            .unwrap()
            .into_source(&control)
            .unwrap()
            .unwrap()
    };
    reset_dom_id_count();
    let semantic = parse()
        .into_semantic_model_controlled(&config, &control)
        .unwrap()
        .unwrap();
    assert_eq!(dom_id_count(), 0);
    let render = parse()
        .into_render_model_controlled(&config, &control)
        .unwrap()
        .unwrap();
    assert_eq!(semantic.nodes.len(), render.nodes.len());
    assert!(dom_id_count() > 0);
}
