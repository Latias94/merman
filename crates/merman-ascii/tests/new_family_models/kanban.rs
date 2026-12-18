use super::*;

#[test]
fn kanban_render_model_renders_groups_and_child_metadata() {
    let model = KanbanDiagramRenderModel {
        nodes: vec![
            kanban_node("backlog", "Backlog", true, KanbanNodeMetadata::default()),
            kanban_node(
                "card-a",
                "Ticket A",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("backlog"),
                    ticket: Some("K-1"),
                    priority: Some("high"),
                    assigned: Some("alice"),
                    icon: Some("bug"),
                },
            ),
            kanban_node(
                "card-b",
                "Ticket B",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("backlog"),
                    ticket: Some("K-2"),
                    ..Default::default()
                },
            ),
            kanban_node("doing", "Doing", true, KanbanNodeMetadata::default()),
            kanban_node(
                "card-c",
                "Ticket C",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("doing"),
                    ticket: Some("K-3"),
                    ..Default::default()
                },
            ),
        ],
    };

    let rendered = render(RenderSemanticModel::Kanban(model));

    for expected in [
        "Backlog (2)",
        "Doing (1)",
        "Ticket A",
        "Ticket B",
        "Ticket C",
        "#K-1",
        "@alice",
        "high",
        "#K-3",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn kanban_structured_text_framing_distinguishes_ticket_from_priority() {
    let embedded_priority = KanbanDiagramRenderModel {
        nodes: vec![kanban_node(
            "card",
            "Card",
            false,
            KanbanNodeMetadata {
                ticket: Some("K-1, priority=high"),
                ..Default::default()
            },
        )],
    };
    let explicit_priority = KanbanDiagramRenderModel {
        nodes: vec![kanban_node(
            "card",
            "Card",
            false,
            KanbanNodeMetadata {
                ticket: Some("K-1"),
                priority: Some("high"),
                ..Default::default()
            },
        )],
    };

    assert_ne!(
        render(RenderSemanticModel::Kanban(embedded_priority)),
        render(RenderSemanticModel::Kanban(explicit_priority)),
        "authored ticket text must not be able to forge a priority field",
    );
}

#[test]
fn kanban_group_parent_ownership_is_disclosed_without_nested_geometry() {
    let model = KanbanDiagramRenderModel {
        nodes: vec![
            kanban_node("root", "Root", true, KanbanNodeMetadata::default()),
            kanban_node(
                "child",
                "Child",
                true,
                KanbanNodeMetadata {
                    parent_id: Some("root, priority=high"),
                    ..Default::default()
                },
            ),
        ],
    };

    let rendered = render(RenderSemanticModel::Kanban(model));

    for expected in ["Root", "Child"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn kanban_render_model_keeps_unassigned_and_unknown_parent_cards() {
    let model = KanbanDiagramRenderModel {
        nodes: vec![
            kanban_node("backlog", "Backlog", true, KanbanNodeMetadata::default()),
            kanban_node(
                "known",
                "Known",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("backlog"),
                    ..Default::default()
                },
            ),
            kanban_node("loose", "Loose", false, KanbanNodeMetadata::default()),
            kanban_node(
                "unknown",
                "Unknown",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("missing"),
                    ticket: Some("K-404"),
                    ..Default::default()
                },
            ),
        ],
    };

    let rendered = render(RenderSemanticModel::Kanban(model));

    for expected in ["Known", "Loose", "Unknown", "Unassigned (2)", "#K-404"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn kanban_parser_projection_preserves_repeated_id3_from_documented_example() {
    // Mermaid 12.3.0 docs/syntax/kanban.md ends its full example with these columns.
    let rendered = render_parsed(concat!(
        "kanban\n",
        "  id11[Done]\n",
        "    id3[Update DB function]@{ ticket: MC-2037, assigned: knsv, priority: 'High' }\n",
        "  id12[Can't reproduce]\n",
        "    id3[Weird flickering in Firefox]\n",
    ));

    for expected in [
        "Done (1)",
        "Can't reproduce",
        "Update DB function",
        "#MC-2037",
        "@knsv",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn kanban_render_model_preserves_repeated_cards_in_same_and_distinct_groups() {
    let model = KanbanDiagramRenderModel {
        nodes: vec![
            kanban_node("todo", "Todo", true, KanbanNodeMetadata::default()),
            kanban_node(
                "same",
                "First",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("todo"),
                    ticket: Some("K-1"),
                    priority: Some("high"),
                    assigned: Some("alice"),
                    icon: Some("bug"),
                },
            ),
            kanban_node(
                "same",
                "Second",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("todo"),
                    ticket: Some("K-2"),
                    priority: Some("low"),
                    assigned: Some("bob"),
                    icon: Some("star"),
                },
            ),
            kanban_node("done", "Done", true, KanbanNodeMetadata::default()),
            kanban_node(
                "same",
                "Third",
                false,
                KanbanNodeMetadata {
                    parent_id: Some("done"),
                    ticket: Some("K-3"),
                    priority: Some("medium"),
                    assigned: Some("carol"),
                    icon: Some("check"),
                },
            ),
        ],
    };

    let rendered = render(RenderSemanticModel::Kanban(model));
    for expected in [
        "Todo (2)", "Done (1)", "First", "Second", "Third", "#K-1", "#K-2", "#K-3",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn kanban_parser_projection_keeps_card_and_group_id_collisions() {
    let rendered = render_parsed(concat!(
        "kanban\n",
        "  todo[Todo]\n",
        "    todo[Own group ID]\n",
        "    done[Later group ID]\n",
        "  done[Done]\n",
        "    todo[Earlier group ID]\n",
    ));

    for expected in [
        "Todo (2)",
        "Done (1)",
        "Own group ID",
        "Later group ID",
        "Earlier group ID",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn kanban_repeated_cards_each_consume_output_budget() {
    use merman_ascii::AsciiResourceLimitId;

    let mut model = KanbanDiagramRenderModel {
        nodes: vec![kanban_node(
            "same",
            "Card",
            false,
            KanbanNodeMetadata::default(),
        )],
    };
    let first = render(RenderSemanticModel::Kanban(model.clone()));
    let policy = AsciiResourcePolicy::default()
        .with_limit(AsciiResourceLimitId::MaxOutputBytes, first.len())
        .unwrap();
    assert_eq!(
        support::render_model_with_resources(
            &RenderSemanticModel::Kanban(model.clone()),
            &AsciiRenderOptions::ascii(),
            policy,
        )
        .unwrap(),
        first,
    );
    model.nodes.push(model.nodes[0].clone());
    let error = support::render_model_with_resources(
        &RenderSemanticModel::Kanban(model),
        &AsciiRenderOptions::ascii(),
        policy,
    )
    .expect_err("a second occurrence must consume its own output budget");
    assert!(matches!(
        error,
        AsciiError::ResourceLimitExceeded(resource)
            if resource.limit == AsciiResourceLimitId::MaxOutputBytes
                && resource.max == first.len()
                && resource.actual > resource.max
    ));
}

#[test]
fn kanban_render_model_rejects_duplicate_group_ids() {
    let duplicate = KanbanDiagramRenderModel {
        nodes: vec![
            kanban_node("same", "A", true, KanbanNodeMetadata::default()),
            kanban_node("same", "B", true, KanbanNodeMetadata::default()),
        ],
    };
    let error = render_model(
        &RenderSemanticModel::Kanban(duplicate),
        &AsciiRenderOptions::ascii(),
    )
    .expect_err("parent IDs cannot identify which repeated group owns a card");
    assert!(matches!(
        error,
        AsciiError::UnsupportedFeature {
            diagram_type: "kanban",
            feature: "duplicate group ids",
        }
    ));
}

#[test]
fn kanban_render_model_rejects_empty_ids() {
    for is_group in [false, true] {
        let empty = KanbanDiagramRenderModel {
            nodes: vec![kanban_node(
                "",
                "Empty",
                is_group,
                KanbanNodeMetadata::default(),
            )],
        };
        let error = render_model(
            &RenderSemanticModel::Kanban(empty),
            &AsciiRenderOptions::ascii(),
        )
        .expect_err("authored group and card IDs must remain nonempty");
        assert!(matches!(
            error,
            AsciiError::UnsupportedFeature {
                diagram_type: "kanban",
                feature: "empty node ids",
            }
        ));
    }
}

#[test]
fn kanban_parser_projection_keeps_group_metadata() {
    let rendered =
        render_parsed("kanban\n  root@{ priority: high, assigned: alice, icon: star }\n");

    for expected in ["root", "@alice", "high"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}
