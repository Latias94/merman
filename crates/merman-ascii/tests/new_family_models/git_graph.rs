use super::*;
use merman_ascii::{AsciiOutputOutcome, AsciiProjection, AsciiViewportPolicy, OverflowPolicy};

fn history_commit(id: &str, branch: &str, seq: i64, parents: &[&str]) -> GitGraphCommit {
    GitGraphCommit {
        id: id.to_string(),
        message: String::new(),
        seq,
        commit_type: 0,
        tags: Vec::new(),
        parents: parents.iter().map(|parent| (*parent).to_string()).collect(),
        branch: branch.to_string(),
        custom_type: None,
        custom_id: None,
    }
}

fn history_model(commits: Vec<GitGraphCommit>) -> GitGraphDiagramModel {
    GitGraphDiagramModel {
        diagram_type: "gitGraph".to_string(),
        commits,
        branches: vec![GitGraphBranch {
            name: "main".to_string(),
        }],
        current_branch: "main".to_string(),
        direction: "LR".to_string(),
        title: None,
        acc_title: None,
        acc_descr: None,
        warning_facts: Vec::new(),
    }
}

fn render_primary(model: GitGraphDiagramModel, projection: AsciiProjection) -> String {
    let report = support::render_model_report(
        &RenderSemanticModel::GitGraph(model),
        &AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::unrestricted(),
    )
    .expect("GitGraph primary should retain complete records");
    assert_eq!(
        report.outcome,
        AsciiOutputOutcome::Primary,
        "{}",
        report.text
    );
    assert_eq!(report.projection, projection, "{}", report.text);
    assert!(!report.fallback.attempted, "{}", report.text);
    assert!(!report.text.contains("GitGraph records"));
    report.text
}

#[test]
fn git_graph_linear_history_shows_messages_and_tags() {
    let mut root = history_commit("root", "main", 0, &[]);
    root.message = "initialize repository".to_string();
    let mut tip = history_commit("tip", "main", 1, &["root"]);
    tip.message = "ship".to_string();
    tip.tags = vec!["v1".to_string(), "stable".to_string()];

    let rendered = render_primary(
        history_model(vec![root, tip]),
        AsciiProjection::Diagrammatic,
    );
    for expected in [
        "root",
        "tip",
        "initialize repository",
        "ship",
        "[v1]",
        "[stable]",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_renders_source_with_explicit_config_without_dumping_it() {
    let rendered = render_parsed(concat!(
        "---\n",
        "title: Source history\n",
        "config:\n",
        "  gitGraph:\n",
        "    showBranches: false\n",
        "---\n",
        "gitGraph\n",
        "commit id:\"root\"\n",
    ));
    for expected in ["root", "main"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_parsed_branch_merge_retains_both_parents_in_model_order() {
    let rendered = render_parsed(concat!(
        "gitGraph LR:\n",
        "commit id:\"A\" msg:\"initial\"\n",
        "branch feature\n",
        "commit id:\"F\" msg:\"work\"\n",
        "checkout main\n",
        "commit id:\"B\" msg:\"base\"\n",
        "merge feature id:\"M\" tag:\"v1\"\n",
    ));

    for expected in ["main", "feature", "initial", "work", "base", "M", "[v1]"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_cherry_pick_distinguishes_ancestry_from_picked_source() {
    let rendered = render_parsed(concat!(
        "gitGraph\n",
        "commit id:\"root\"\n",
        "branch feature\n",
        "commit id:\"topic\" msg:\"fix\"\n",
        "checkout main\n",
        "cherry-pick id:\"topic\" tag:\"chosen\"\n",
    ));

    for expected in ["from topic", "fix", "[chosen]"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_repeated_ids_keep_occurrence_keys_and_literal_parents_in_structured_primary() {
    let mut first = history_commit("same", "main", 0, &[]);
    first.message = "first occurrence".to_string();
    let mut second = history_commit("same", "feature", 1, &[]);
    second.message = "second occurrence".to_string();
    let child = history_commit("child", "main", 2, &["same"]);

    let mut model = history_model(vec![first, second, child]);
    model.branches.push(GitGraphBranch {
        name: "feature".to_string(),
    });
    let rendered = render_primary(model, AsciiProjection::StructuredText);
    for expected in ["first occurrence", "second occurrence", "Parent same"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_caller_histories_preserve_forward_external_and_repeated_references() {
    let first = history_commit("earlier", "main", 0, &["later"]);
    let second = history_commit("later", "main", 1, &["earlier"]);
    let third = history_commit("external child", "main", 2, &["outside", "outside"]);

    let rendered = render_primary(
        history_model(vec![first, second, third]),
        AsciiProjection::StructuredText,
    );
    for expected in ["Parent earlier", "Parent later", "external child"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
    assert_eq!(rendered.matches("Parent outside").count(), 2);
}

#[test]
fn git_graph_noncanonical_sequences_preserve_model_order_and_literal_values() {
    let rendered = render_primary(
        history_model(vec![
            history_commit("earlier", "main", 8, &[]),
            history_commit("later", "main", -1, &["earlier"]),
            history_commit("last", "main", 3, &["later"]),
        ]),
        AsciiProjection::StructuredText,
    );
    for expected in ["earlier", "later", "last"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_undeclared_commit_branch_retains_literal_identity_in_structured_primary() {
    let rendered = render_primary(
        history_model(vec![
            history_commit("root", "main", 0, &[]),
            history_commit("topic", "feature", 1, &["root"]),
        ]),
        AsciiProjection::StructuredText,
    );
    for expected in ["Commit feature  topic", "Parent root"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_repeated_branch_names_preserve_branch_occurrences_in_structured_primary() {
    let mut model = history_model(vec![history_commit("root", "main", 0, &[])]);
    model
        .branches
        .extend(["feature", "main"].map(|name| GitGraphBranch {
            name: name.to_string(),
        }));
    let rendered = render_primary(model, AsciiProjection::StructuredText);
    assert_eq!(rendered.matches("Branch main").count(), 2);
    assert!(rendered.contains("Branch feature"));
}

#[test]
fn git_graph_tracks_follow_lr_tb_and_bt_with_fixed_canonical_branches() {
    let mut merge = history_commit("merge", "main", 3, &["base", "topic"]);
    merge.commit_type = 3;
    let mut model = history_model(vec![
        history_commit("root", "main", 0, &[]),
        history_commit("topic", "feature", 1, &["root"]),
        history_commit("base", "main", 2, &["root"]),
        merge,
    ]);
    model.branches.push(GitGraphBranch {
        name: "feature".to_string(),
    });
    for direction in ["LR", "TB", "BT"] {
        model.direction = direction.to_string();
        let rendered = render_primary(model.clone(), AsciiProjection::Diagrammatic);
        for expected in ["root", "feature", "topic", "base", "merge"] {
            assert!(
                rendered.contains(expected),
                "missing {expected}: {rendered}"
            );
        }
        assert!(!rendered.contains("bytes="));
        let row = |label: &str| {
            rendered
                .lines()
                .position(|line| line.contains(label))
                .unwrap()
        };
        match direction {
            "LR" => assert_eq!(row("root"), row("base")),
            "TB" => assert!(row("root") < row("merge")),
            _ => assert!(row("root") > row("merge")),
        }
    }
}

#[test]
fn git_graph_equivalent_commit_appearances_share_the_same_track() {
    let root = history_commit("root", "main", 0, &[]);
    let mut overridden = root.clone();
    overridden.custom_type = Some(0);
    overridden.custom_id = Some(false);
    let ordinary = render(RenderSemanticModel::GitGraph(history_model(vec![root])));
    let generated = render(RenderSemanticModel::GitGraph(history_model(vec![
        overridden.clone(),
    ])));
    overridden.custom_id = Some(true);
    let explicit = render(RenderSemanticModel::GitGraph(history_model(vec![
        overridden,
    ])));

    assert_eq!(ordinary, generated);
    assert_eq!(generated, explicit);
}

#[test]
fn git_graph_wide_histories_retain_every_lane_and_commit() {
    let mut commits = vec![history_commit("root", "main", 0, &[])];
    for index in 1..=10 {
        commits.push(history_commit(
            &format!("base {index}"),
            &format!("branch {index}"),
            index,
            &["root"],
        ));
    }
    for index in 1..=10 {
        commits.push(history_commit(
            &format!("head {index}"),
            &format!("branch {index}"),
            index + 10,
            &[&format!("base {index}")],
        ));
    }

    let mut model = history_model(commits);
    model.branches.extend((1..=10).map(|index| GitGraphBranch {
        name: format!("branch {index}"),
    }));
    let rendered = render_primary(model, AsciiProjection::Diagrammatic);
    for index in 1..=10 {
        for prefix in ["base", "head", "branch"] {
            assert!(
                rendered.contains(&format!("{prefix} {index}")),
                "{rendered}"
            );
        }
    }
}

#[test]
fn git_graph_history_safely_preserves_cjk_graphemes_controls_and_html() {
    let mut root = history_commit("root\u{1b}", "主線", 0, &[]);
    root.message = "初期化 Cafe\u{301} 👩‍💻".to_string();
    root.tags = vec!["<v1>&\"".to_string()];
    let tip = history_commit("tip", "主線", 1, &["root\u{1b}"]);
    let mut model = history_model(vec![root, tip]);
    model.branches[0].name = "主線".to_string();
    model.current_branch = "主線".to_string();
    let model = RenderSemanticModel::GitGraph(model);
    for profile in [
        merman_ascii::TerminalWidthProfile::Unicode,
        merman_ascii::TerminalWidthProfile::Cjk,
    ] {
        for options in [AsciiRenderOptions::ascii(), AsciiRenderOptions::unicode()] {
            let options = options.with_terminal_width_profile(profile);
            let text = render_with_options(model.clone(), &options);
            assert!(!text.contains('\u{1b}'));
            for expected in ["主線", "初期化", "👩‍💻", "root\\u{1B}"] {
                assert!(text.contains(expected), "missing {expected}: {text}");
            }
            assert!(!text.contains("bytes="));
            let html = render_with_options(
                model.clone(),
                &options.with_color_mode(merman_ascii::AsciiColorMode::Html),
            );
            assert!(!html.contains("<v1>"), "{html}");
            assert!(html.contains("&lt;v1&gt;&amp;"), "{html}");
            assert!(!html.contains('\u{1b}'), "{html:?}");
        }
    }
}

#[test]
fn git_graph_narrow_viewport_retains_complete_family_records_within_width() {
    let mut root = history_commit("root", "main", 0, &[]);
    root.message = "initialize repository".to_string();
    let mut tip = history_commit("tip", "main", 1, &["root"]);
    tip.message = "a complete authored message that exceeds the requested viewport".to_string();
    tip.tags = vec!["v1".to_string(), "stable".to_string()];
    tip.custom_type = Some(2);
    tip.custom_id = Some(false);
    let mut model = history_model(vec![
        root,
        tip,
        history_commit("release", "main", 2, &["tip"]),
        history_commit("tail", "main", 3, &["release"]),
    ]);
    model.branches.push(GitGraphBranch {
        name: "unused feature".to_string(),
    });
    model.title = Some("Repository history".to_string());
    model.acc_title = Some("Git title".to_string());
    model.acc_descr = Some("Git description".to_string());
    model.warning_facts.push(DiagramWarningFact::new(
        "test.git_graph.warning",
        "retain authored warning",
    ));
    let model = RenderSemanticModel::GitGraph(model);
    let report = support::render_model_report(
        &model,
        &AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::with_max_width(20).overflow(OverflowPolicy::Fallback),
    )
    .expect("narrow GitGraph output should retain complete semantic fallback");

    assert_eq!(report.outcome, AsciiOutputOutcome::Fallback);
    assert_eq!(report.projection, AsciiProjection::StructuredText);
    assert!(report.fallback.attempted);
    assert!(!report.emitted_overflowed, "{}", report.text);
    assert!(report.emitted_extent.width <= 20, "{}", report.text);
    assert!(
        support::terminal_extent(&report.text).0 <= 20,
        "{}",
        report.text
    );
    let compact = report.text.split_whitespace().collect::<String>();
    assert!(compact.contains("root") && compact.contains("tip"));
    assert!(!compact.contains("sourceConfig"));
}

#[test]
fn git_graph_render_model_renders_branches_commits_and_warnings() {
    let model = GitGraphDiagramModel {
        diagram_type: "caller-git-history".to_string(),
        commits: vec![GitGraphCommit {
            id: "c0".to_string(),
            message: "init".to_string(),
            seq: 0,
            commit_type: 2,
            tags: vec!["v1".to_string()],
            parents: vec!["seed".to_string()],
            branch: "main".to_string(),
            custom_type: Some(7),
            custom_id: Some(true),
        }],
        branches: vec![
            GitGraphBranch {
                name: "main".to_string(),
            },
            GitGraphBranch {
                name: "feature".to_string(),
            },
        ],
        current_branch: "main".to_string(),
        direction: "TB".to_string(),
        title: Some("Repository history".to_string()),
        acc_title: Some("Git title".to_string()),
        acc_descr: Some("Git description".to_string()),
        warning_facts: vec![DiagramWarningFact::new(
            GIT_GRAPH_DUPLICATE_COMMIT_WARNING_RULE_ID,
            "duplicate head",
        )],
    };

    let rendered = render_primary(model, AsciiProjection::StructuredText);
    for expected in ["c0", "init", "v1", "Repository history"] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn git_graph_commit_message_and_metadata_are_quoted_without_collisions() {
    let base = GitGraphDiagramModel {
        diagram_type: "gitGraph".to_string(),
        commits: Vec::new(),
        branches: Vec::new(),
        current_branch: String::new(),
        direction: "TB".to_string(),
        title: None,
        acc_title: None,
        acc_descr: None,
        warning_facts: Vec::new(),
    };
    let mut message = base.clone();
    message.commits.push(GitGraphCommit {
        id: "c0".to_string(),
        message: "init tags=[v1]".to_string(),
        seq: 0,
        commit_type: 0,
        tags: Vec::new(),
        parents: Vec::new(),
        branch: "main".to_string(),
        custom_type: None,
        custom_id: None,
    });
    let mut metadata = base;
    metadata.commits.push(GitGraphCommit {
        id: "c0".to_string(),
        message: "init".to_string(),
        seq: 0,
        commit_type: 0,
        tags: vec!["v1".to_string()],
        parents: Vec::new(),
        branch: "main".to_string(),
        custom_type: None,
        custom_id: None,
    });

    let message_output = render(RenderSemanticModel::GitGraph(message));
    let metadata_output = render(RenderSemanticModel::GitGraph(metadata));
    assert_ne!(message_output, metadata_output);
    assert!(message_output.contains("init tags=[v1]"));
    assert!(metadata_output.contains("[v1]"));
    let mut comma_message = GitGraphDiagramModel {
        diagram_type: "gitGraph".to_string(),
        commits: vec![GitGraphCommit {
            id: "c0".to_string(),
            message: "x".to_string(),
            seq: 0,
            commit_type: 0,
            tags: vec!["a, b".to_string()],
            parents: Vec::new(),
            branch: "main".to_string(),
            custom_type: None,
            custom_id: None,
        }],
        branches: Vec::new(),
        current_branch: String::new(),
        direction: "TB".to_string(),
        title: None,
        acc_title: None,
        acc_descr: None,
        warning_facts: Vec::new(),
    };
    let mut comma_tags = comma_message.clone();
    let joined_tags = render(RenderSemanticModel::GitGraph(comma_message.clone()));
    comma_message.commits[0].tags.clear();
    comma_message.commits[0].message = "x tags=[a, b]".to_string();
    comma_tags.commits[0].tags = vec!["a".to_string(), "b".to_string()];
    let split_tags = render(RenderSemanticModel::GitGraph(comma_tags.clone()));
    assert_ne!(
        joined_tags, split_tags,
        "one tag must remain distinct from two tags"
    );
    assert!(joined_tags.contains("[a, b]"));
    assert!(split_tags.contains("[a] [b]"));
    assert_ne!(
        render(RenderSemanticModel::GitGraph(comma_message)),
        split_tags,
        "quoted fields must distinguish embedded delimiters from list structure"
    );

    let mut leading = comma_tags.clone();
    leading.commits[0].message = " init".to_string();
    leading.commits[0].tags.clear();
    let mut trailing = comma_tags;
    trailing.commits[0].message = "init ".to_string();
    trailing.commits[0].tags.clear();
    assert_ne!(
        render(RenderSemanticModel::GitGraph(leading)),
        render(RenderSemanticModel::GitGraph(trailing)),
        "quoted fields must preserve equal-length leading and trailing whitespace"
    );
}

#[test]
fn git_graph_render_model_rejects_unknown_commit_types() {
    for commit_type in [98, 99] {
        let model = GitGraphDiagramModel {
            diagram_type: "gitGraph".to_string(),
            commits: vec![GitGraphCommit {
                id: "c0".to_string(),
                message: "unknown".to_string(),
                seq: 0,
                commit_type,
                tags: Vec::new(),
                parents: Vec::new(),
                branch: "main".to_string(),
                custom_type: None,
                custom_id: None,
            }],
            branches: Vec::new(),
            current_branch: "main".to_string(),
            direction: "TB".to_string(),
            title: None,
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        };

        let error = render_model(
            &RenderSemanticModel::GitGraph(model),
            &AsciiRenderOptions::ascii(),
        )
        .expect_err("unknown direct-model commit types must not disappear");
        assert_eq!(
            error,
            AsciiError::UnsupportedFeature {
                diagram_type: "gitGraph",
                feature: "unknown commit types",
            }
        );
    }
}

#[test]
fn git_graph_branch_and_commit_identity_fields_are_quoted() {
    let base = GitGraphDiagramModel {
        diagram_type: "gitGraph".to_string(),
        commits: Vec::new(),
        branches: Vec::new(),
        current_branch: String::new(),
        direction: "TB".to_string(),
        title: None,
        acc_title: None,
        acc_descr: None,
        warning_facts: Vec::new(),
    };
    let mut joined_branches = base.clone();
    joined_branches.branches = vec![GitGraphBranch {
        name: "main, feature".to_string(),
    }];
    let mut split_branches = base.clone();
    split_branches.branches = vec![
        GitGraphBranch {
            name: "main".to_string(),
        },
        GitGraphBranch {
            name: "feature".to_string(),
        },
    ];
    let joined_output = render(RenderSemanticModel::GitGraph(joined_branches));
    let split_output = render(RenderSemanticModel::GitGraph(split_branches));
    assert_ne!(
        joined_output, split_output,
        "branch-list delimiters must not be forgeable by authored branch names"
    );
    assert!(joined_output.contains("main, feature"));
    let mut joined_identity = base.clone();
    joined_identity.commits.push(GitGraphCommit {
        id: "c0 x".to_string(),
        message: String::new(),
        seq: 0,
        commit_type: 0,
        tags: Vec::new(),
        parents: Vec::new(),
        branch: "main".to_string(),
        custom_type: None,
        custom_id: None,
    });
    let mut split_identity = base;
    split_identity.commits.push(GitGraphCommit {
        id: "x".to_string(),
        message: String::new(),
        seq: 0,
        commit_type: 0,
        tags: Vec::new(),
        parents: Vec::new(),
        branch: "main c0".to_string(),
        custom_type: None,
        custom_id: None,
    });
    let joined_output = render(RenderSemanticModel::GitGraph(joined_identity));
    let split_output = render(RenderSemanticModel::GitGraph(split_identity));
    assert_ne!(
        joined_output, split_output,
        "commit branch and id ownership must remain distinguishable"
    );
    assert!(joined_output.contains("c0 x"));
    assert!(split_output.contains("main c0"));
}

#[test]
fn git_graph_rendering_observes_operation_cancellation() {
    let model = GitGraphDiagramModel {
        diagram_type: "gitGraph".to_string(),
        commits: (0..32)
            .map(|seq| GitGraphCommit {
                id: format!("c{seq}"),
                message: format!("commit {seq}"),
                seq,
                commit_type: 0,
                tags: Vec::new(),
                parents: Vec::new(),
                branch: "main".to_string(),
                custom_type: None,
                custom_id: None,
            })
            .collect(),
        branches: vec![GitGraphBranch {
            name: "main".to_string(),
        }],
        current_branch: "main".to_string(),
        direction: "TB".to_string(),
        title: None,
        acc_title: None,
        acc_descr: None,
        warning_facts: Vec::new(),
    };

    let error = render_with_scheduled_cancellation(RenderSemanticModel::GitGraph(model), 1);
    assert!(matches!(error, AsciiError::Cancelled(_)));
}
