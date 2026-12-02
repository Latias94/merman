use std::{cell::Cell, fmt::Write as _, sync::Arc};

use merman_model::presentation::RenderSemanticModel;
use merman_render_core::{
    LayoutNode,
    resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId},
    text::{DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle},
};
use merman_theme_contract::v2::{Appearance, BuiltinPreset, FamilyTheme, ThemeCompiler};

use super::{
    BlockDiagramLayout, BlockShapeBoundary, prepare_block_layout, prepare_shoal_block_layout,
};

fn layouts(source: &str, measurer: &dyn TextMeasurer) -> (BlockDiagramLayout, BlockDiagramLayout) {
    layouts_with_theme(source, measurer, None)
}

fn layouts_with_theme(
    source: &str,
    measurer: &dyn TextMeasurer,
    theme: Option<&FamilyTheme>,
) -> (BlockDiagramLayout, BlockDiagramLayout) {
    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, merman_core::ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = parsed.model() else {
        panic!("expected a Block model");
    };
    let config = &parsed.metadata().effective_config;
    let policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 32_000)
        .unwrap();
    let legacy_work = Arc::new(OperationWorkMeter::new(policy));
    let native = theme.map(|theme| (theme, None));
    let (legacy, _, _) =
        prepare_block_layout(model, config, native, measurer, &legacy_work).unwrap();
    let shoal_work = Arc::new(OperationWorkMeter::new(policy));
    let (elastic, _, _) =
        prepare_shoal_block_layout(model, config, native, measurer, &shoal_work, 14.0).unwrap();
    assert!(shoal_work.used() > legacy_work.used());
    (legacy, elastic)
}

fn studio_layout(source: &str) -> BlockDiagramLayout {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    layouts_with_theme(
        source,
        &DeterministicTextMeasurer::default(),
        Some(studio.family("block")),
    )
    .1
}

fn node<'a>(layout: &'a BlockDiagramLayout, id: &str) -> &'a LayoutNode {
    layout.nodes.iter().find(|node| node.id == id).unwrap()
}

fn col_gap(layout: &BlockDiagramLayout, a: &str, b: &str) -> f64 {
    let [a, b] = [a, b].map(|id| node(layout, id));
    (b.x - b.width / 2.0) - (a.x + a.width / 2.0)
}

fn row_gap(layout: &BlockDiagramLayout, a: &str, b: &str) -> f64 {
    let [a, b] = [a, b].map(|id| node(layout, id));
    (b.y - b.height / 2.0) - (a.y + a.height / 2.0)
}

fn assert_near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
}

#[test]
fn widening_an_automatic_grid_preserves_spanning_blocks_and_spaces() {
    let (_, shoal) = layouts(
        "block-beta\ncolumns 2\nblock:Region[\"Region\"]\ncolumns auto\nA:2 space:2 B\nend\nOutside[\"An intentionally wide sibling drives the overall column width of this layout\"]\n",
        &DeterministicTextMeasurer::default(),
    );
    let region = node(&shoal, "Region");
    let a = node(&shoal, "A");
    let b = node(&shoal, "B");
    let padding = 8.0;
    assert_near(a.width, 2.0 * b.width + padding);
    assert_near(col_gap(&shoal, "A", "B"), 2.0 * b.width + 3.0 * padding);
    assert_near(
        a.x - a.width / 2.0 - (region.x - region.width / 2.0),
        padding,
    );
    assert_near(
        region.x + region.width / 2.0 - (b.x + b.width / 2.0),
        padding,
    );
}

#[test]
fn a_truncated_span_has_the_width_of_the_cells_it_occupies() {
    let (_, shoal) = layouts(
        "block-beta\nblock:Group\ncolumns 3\nA:2 B:3\nC:2 D\nend\n",
        &DeterministicTextMeasurer::default(),
    );
    let b = node(&shoal, "B");
    let d = node(&shoal, "D");
    assert_near(b.width, d.width);
    assert_near(b.x, d.x);
    assert_near(node(&shoal, "A").width, 2.0 * d.width + 8.0);
    assert_near(col_gap(&shoal, "A", "B"), 8.0);
    assert_near(col_gap(&shoal, "C", "D"), 8.0);
}

#[test]
fn tall_composites_do_not_set_the_height_of_leaf_only_rows() {
    let (legacy, shoal) = layouts(
        "block\ncolumns 2\nblock:Group\ncolumns 1\nOne Two Three\nend\nSide\nA B\nA --> B\n",
        &DeterministicTextMeasurer::default(),
    );
    assert_near(node(&legacy, "A").height, node(&legacy, "Side").height);
    assert_near(node(&shoal, "A").height, node(&shoal, "One").height);
    assert!(node(&shoal, "A").height < node(&shoal, "Side").height);
    assert_near(row_gap(&shoal, "Group", "A"), 8.0);
}

#[test]
fn double_circle_reserves_its_inner_ring_for_the_measured_label() {
    let (_, shoal) = layouts(
        "---\nconfig: {layout: shoal, htmlLabels: false}\n---\nblock\nA(((\"I<br/>I<br/>I<br/>I\")))\n",
        &DeterministicTextMeasurer::default(),
    );
    let block = node(&shoal, "A");
    let label_corner = block
        .label_width
        .unwrap()
        .hypot(block.label_height.unwrap())
        / 2.0;
    let BlockShapeBoundary::DoubleCircle {
        outer_radius,
        inner_radius,
        ..
    } = shoal.shape_geometries[0].boundary
    else {
        panic!("expected a double circle");
    };
    assert!(
        inner_radius >= label_corner,
        "label corner {label_corner} exceeds the inner radius {inner_radius}"
    );
    assert_near(outer_radius - inner_radius, 5.0);
    assert!(2.0 * outer_radius <= block.width && 2.0 * outer_radius <= block.height);
}

#[test]
fn simultaneous_captions_add_their_room_without_growing_disjoint_runs() {
    let grid = "block\ncolumns 3\nA B C\nD E F\n";
    let measurer = DeterministicTextMeasurer::default();
    let with_edges = |edges| layouts(&format!("{grid}{edges}"), &measurer).1;
    let one = with_edges("A -- \"Alpha\" --> D\nD --> A\n");
    let two = with_edges("A -- \"Alpha\" --> D\nD -- \"Beta<br/>second line\" --> A\n");
    let disjoint = with_edges(
        "A -- \"Alpha\" --> D\nD -- \"Beta<br/>second line\" --> A\nC -- \"Gamma\" --> F\n",
    );
    let added_height = two.edges[1].label.as_ref().unwrap().height;
    assert_near(
        row_gap(&two, "A", "D") - row_gap(&one, "A", "D"),
        added_height,
    );
    assert_near(row_gap(&disjoint, "A", "D"), row_gap(&two, "A", "D"));
    assert_near(col_gap(&two, "A", "B"), 8.0);
}

#[test]
fn studio_captions_share_height_when_their_horizontal_runs_overlap() {
    let grid = "block\ncolumns 4\nA[\"An intentionally wide node\"] B C D\nE F G H\n";
    let first = "A -- \"Alpha<br/>one\" --> H\n";
    let one = studio_layout(&format!("{grid}{first}"));
    let two = studio_layout(&format!("{grid}{first}D -- \"Beta<br/>two\" --> E\n"));
    let height = one.edges[0].label.as_ref().unwrap().height;
    let gap = row_gap(&one, "A", "E");
    assert!(gap > height && gap < height + 28.0, "{gap}, {height}");
    // Both diagonals travel across the same columns. The second shaft takes a
    // track, while its caption can use another X interval in the same band.
    assert_near(row_gap(&two, "A", "E") - gap, 14.0);
}

#[test]
fn studio_captions_with_the_same_fixed_x_need_separate_room() {
    let grid = "block\ncolumns 3\nA B C\nD E F\nA -- \"Alpha\" --> D\n";
    let one = studio_layout(&format!("{grid}D --> A\n"));
    let two = studio_layout(&format!("{grid}D -- \"Beta<br/>two\" --> A\n"));
    let height = two.edges[1].label.as_ref().unwrap().height;
    assert_near(
        row_gap(&two, "A", "D") - row_gap(&one, "A", "D"),
        height + 4.0 - 14.0,
    );
}

#[test]
fn nested_bidirectional_captions_grow_their_own_gap_and_only_the_containing_tracks() {
    let source = "block\n\
         columns 4\n\
         block:Outer:2\n\
           columns 2\n\
           block:Inner:2\n\
             columns 3\n\
             A((\"In\")) B{\"Gate\"} C\n\
           end\n\
           D E\n\
         end\n\
         F G\n\
         H I J K\n";
    let measurer = DeterministicTextMeasurer::default();
    let (_, fixed) = layouts(source, &measurer);
    let (legacy, elastic) = layouts(
        &format!(
            "{source}A -- \"authorization response\" --> B\n\
         B -- \"retry\" --> A\n\
         D --> E\n"
        ),
        &measurer,
    );
    let label = elastic.edges[0].label.as_ref().unwrap();
    assert_near(col_gap(&legacy, "A", "B"), 8.0);
    assert!(col_gap(&elastic, "A", "B") >= label.width + 2.0 * 14.0);
    for pair in [
        ["B", "C"],
        ["D", "E"],
        ["Outer", "F"],
        ["F", "G"],
        ["J", "K"],
    ] {
        let [a, b] = pair;
        assert_near(col_gap(&elastic, a, b), col_gap(&fixed, a, b));
    }
    for id in ["A", "B", "C", "F", "G", "J", "K"] {
        assert_near(node(&elastic, id).width, node(&fixed, id).width);
    }
    let inner = node(&elastic, "Inner");
    let outer = node(&elastic, "Outer");
    let c = node(&elastic, "C");
    assert!(inner.width > node(&legacy, "Inner").width);
    assert!(outer.width > node(&legacy, "Outer").width);
    assert!(c.x + c.width / 2.0 <= inner.x + inner.width / 2.0);
    assert!(inner.x + inner.width / 2.0 <= outer.x + outer.width / 2.0);
}

#[test]
fn disjoint_short_unlabeled_edges_keep_the_legacy_grid() {
    let (legacy, elastic) = layouts(
        "---\nconfig:\n  block:\n    padding: 4\n---\n\
         block\ncolumns 3\nA B C\nD E F\nA --> B\nD --> E\nC --> F\n",
        &DeterministicTextMeasurer::default(),
    );
    assert_near(col_gap(&elastic, "A", "B"), 4.0);
    assert_near(row_gap(&elastic, "C", "F"), 4.0);
    assert_eq!(
        serde_json::to_value(legacy).unwrap(),
        serde_json::to_value(elastic).unwrap()
    );

    let (legacy, elastic) = layouts(
        "block\ncolumns 2\nA space\nspace B\nA --> B\n",
        &DeterministicTextMeasurer::default(),
    );
    assert_eq!(
        serde_json::to_value(legacy).unwrap(),
        serde_json::to_value(elastic).unwrap()
    );
}

#[test]
fn a_caption_crossing_an_occupied_slot_opens_one_row_band() {
    let grid = "block\ncolumns 4\nB1 B2 B3 B4\nB5 A B6 B7\nB8 B9 B10 B11\n";
    let measurer = DeterministicTextMeasurer::default();
    let (legacy, elastic) = layouts(
        &format!("{grid}A -- \"long cross label\" --> B7\n"),
        &measurer,
    );
    let label = elastic.edges[0].label.as_ref().unwrap();
    assert!(row_gap(&elastic, "B2", "A") > label.height);
    assert_near(row_gap(&elastic, "A", "B9"), 8.0);
    for (after, before) in elastic.nodes.iter().zip(&legacy.nodes) {
        assert_near(after.x, before.x);
        assert_near(after.width, before.width);
    }

    let (_, wide) = layouts(
        &format!("{grid}A -- \"caption across the full staging and authorization path\" --> B7\n"),
        &measurer,
    );
    assert!(
        node(&wide, "B7").x - node(&wide, "A").x >= wide.edges[0].label.as_ref().unwrap().width
    );
    assert_near(col_gap(&wide, "A", "B6"), 8.0);
}

#[test]
fn a_vertical_bypass_opens_a_column_outside_the_spanning_obstacle() {
    let (_, elastic) = layouts(
        "block\ncolumns 4\nL A R S\nM:3 N\nO B P Q\nA -- \"detour\" --> B\n",
        &DeterministicTextMeasurer::default(),
    );
    let caption = elastic.edges[0].label.as_ref().unwrap();
    assert!(col_gap(&elastic, "M", "N") > caption.width);
    assert_near(col_gap(&elastic, "A", "R"), 8.0);
    assert_near(row_gap(&elastic, "A", "M"), 8.0);
}

#[test]
fn a_vertical_bypass_reuses_a_wide_authored_space() {
    let (legacy, elastic) = layouts(
        "block\ncolumns 14\nA space:13\nM space:12 N\nB space:13\nA -- \"detour\" --> B\n",
        &DeterministicTextMeasurer::default(),
    );
    let room = col_gap(&legacy, "M", "N");
    assert!(room > elastic.edges[0].label.as_ref().unwrap().width + 28.0);
    assert_near(col_gap(&elastic, "M", "N"), room);
}

#[test]
fn studio_skip_row_diagonals_share_available_interior_gutters() {
    let grid = "block\ncolumns 5\nA B C D E\nF G H I J\nK L M N O\n";
    let adjacent = studio_layout(&format!("{grid}B -- \"next\" --> I\n"));
    assert_near(col_gap(&adjacent, "B", "C"), 8.0);
    assert_near(col_gap(&adjacent, "C", "D"), 8.0);

    let diagonals = studio_layout(&format!("{grid}B -- \"skip\" --> N\nN --> B\n"));
    assert_near(col_gap(&diagonals, "B", "C"), 20.0);
    assert_near(col_gap(&diagonals, "C", "D"), 20.0);
    assert_near(col_gap(&diagonals, "A", "B"), 8.0);
    assert_near(col_gap(&diagonals, "D", "E"), 8.0);
    assert!(row_gap(&diagonals, "B", "G") >= 14.0);
    assert!(row_gap(&diagonals, "G", "L") >= 14.0);

    let single_cut = studio_layout(&format!("{grid}B --> M\nM --> B\n"));
    assert_near(col_gap(&single_cut, "B", "C"), 28.0);
}

#[test]
fn studio_skip_row_diagonals_avoid_spanning_blocks_and_use_sparse_cuts() {
    let blocked = studio_layout("block\ncolumns 5\nA B C D E\nF Wide:2 I J\nK L M N O\nB --> N\n");
    assert_near(col_gap(&blocked, "B", "C"), 8.0);
    assert_near(col_gap(&blocked, "C", "D"), 20.0);

    let sparse = "block\ncolumns 131072\nA Upper:131071\nL:65536 R:65536\nLower:131071 B\n";
    let baseline = studio_layout(sparse);
    let diagonal = studio_layout(&format!("{sparse}A --> B\n"));
    assert_near(col_gap(&baseline, "L", "R"), 8.0);
    assert_near(col_gap(&diagonal, "L", "R"), 20.0);
    assert!(row_gap(&diagonal, "A", "L") >= 14.0);
    assert!(row_gap(&diagonal, "R", "B") >= 14.0);
}

#[test]
fn studio_hand_drawn_keeps_the_native_layout_corridor() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let theme = studio.family("block");
    let grid = "block\ncolumns 2\nA B\nC D\nE F\n";
    let classic_look = format!("{grid}A --> F\n");
    let hand_drawn = |body: &str| format!("---\nconfig: {{look: handDrawn}}\n---\n{body}");
    let (baseline, rough) = layouts_with_theme(
        &hand_drawn(&classic_look),
        &DeterministicTextMeasurer::default(),
        Some(theme),
    );
    let smooth = studio_layout(&classic_look);
    assert!(col_gap(&rough, "C", "D") > col_gap(&baseline, "C", "D"));
    assert_near(col_gap(&rough, "C", "D"), col_gap(&smooth, "C", "D"));
    let outline = |layout: &BlockDiagramLayout| {
        let shape = layout
            .shape_geometries
            .iter()
            .find(|shape| shape.id == "C")
            .unwrap();
        match shape.boundary {
            BlockShapeBoundary::Rectangle { radius, .. } => radius,
            _ => panic!("expected a rectangular Block"),
        }
    };
    assert!(outline(&rough) > 0.0);
    assert_near(outline(&rough), outline(&smooth));
}

#[test]
fn repeated_skip_row_edges_reuse_a_unique_gutter_across_full_rows() {
    const FULL_ROWS: usize = 128;
    const HALF_EDGES: usize = 250;

    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let prepare = |rows: usize, count: usize| {
        let mut source =
            String::from("---\nconfig: {htmlLabels: false}\n---\nblock\ncolumns 4\nA TopFill:3\n");
        // Cuts 1 through 3 lie between the endpoints. Each full row leaves only cut 2 open.
        for row in 0..rows {
            writeln!(source, "L{row}:2 R{row}:2").unwrap();
        }
        source.push_str("BottomFill:3 F\n");
        source.push_str(&"A --> F\n".repeat(count));
        let parsed = merman_core::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, merman_core::ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Block(model) = parsed.model() else {
            panic!("expected a Block model");
        };
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 50_000)
            .unwrap();
        let work = Arc::new(OperationWorkMeter::new(policy));
        let config = &parsed.metadata().effective_config;
        let (layout, _, _) = prepare_shoal_block_layout(
            model,
            config,
            Some((studio.family("block"), None)),
            &DeterministicTextMeasurer::default(),
            &work,
            14.0,
        )
        .unwrap();
        assert_eq!(layout.edges.len(), count);
        (col_gap(&layout, "L0", "R0"), work.used())
    };
    let (half_gap, half_work) = prepare(FULL_ROWS, HALF_EDGES);
    let (gap, work) = prepare(FULL_ROWS, 2 * HALF_EDGES);
    // All edges still use the cut. Track sorting adds a small logarithmic cost.
    assert!(
        gap > 1.9 * half_gap,
        "gaps after 250 and 500 edges: {half_gap}, {gap}"
    );
    assert!(
        work <= 2 * half_work + 5_000,
        "work after 250 and 500 edges: {half_work}, {work}"
    );

    let (_, short_half_work) = prepare(1, HALF_EDGES);
    let (_, short_work) = prepare(1, 2 * HALF_EDGES);
    let extra_work = work - half_work;
    let short_extra_work = short_work - short_half_work;
    // The extra edges register the same tracks in either grid, regardless of the row span.
    assert!(
        extra_work <= short_extra_work + HALF_EDGES,
        "added work over 1 and {FULL_ROWS} interior rows: {short_extra_work}, {extra_work}"
    );
}

#[test]
fn repeated_diagonals_share_multiple_gutters_under_constrained_work() {
    let mut source =
        String::from("---\nconfig: {htmlLabels: false}\n---\nblock\ncolumns 6\nA Top:5\n");
    for row in 0..24 {
        for column in 0..6 {
            write!(source, "R{row}C{column} ").unwrap();
        }
        source.push('\n');
    }
    source.push_str("Bottom:5 Z\n");
    source.push_str(&"A --> Z\n".repeat(500));
    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, merman_core::ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = parsed.model() else {
        panic!("expected a Block model");
    };
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let config = &parsed.metadata().effective_config;
    let work = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
    let (layout, _, typography) = prepare_shoal_block_layout(
        model,
        config,
        Some((studio.family("block"), None)),
        &DeterministicTextMeasurer::default(),
        &work,
        14.0,
    )
    .unwrap();
    assert_eq!(layout.edges.len(), 500);
    let widened = (0..5)
        .filter(|column| {
            col_gap(
                &layout,
                &format!("R0C{column}"),
                &format!("R0C{}", column + 1),
            ) > typography.padding()
        })
        .count();
    assert!(widened > 1, "expected several gutters, got {widened}");
}

#[test]
fn projected_sparse_spans_must_keep_distinct_columns() {
    struct TenPixelText;
    impl TextMeasurer for TenPixelText {
        fn measure(&self, _: &str, _: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: 10.0,
                height: 10.0,
                line_count: 1,
            }
        }
    }

    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync("block\nA B C\n", merman_core::ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = parsed.model() else {
        panic!("expected a Block model");
    };
    let mut model = model.clone();
    model.blocks_flat[1].width_in_columns = Some(9_007_199_254_740_988.0);
    let config = super::test_presentation_config(serde_json::json!({
        "htmlLabels": false, "block": {"padding": 0}
    }));
    let work = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
    let error =
        prepare_shoal_block_layout(&model, &config, None, &TenPixelText, &work, 14.0).unwrap_err();
    assert!(
        matches!(error, merman_render_core::Error::InvalidModel { message } if message.contains("drawing-coordinate precision"))
    );
}

#[test]
fn tiny_circle_growth_changes_the_painted_boundary_only_when_needed() {
    let base = "---\nconfig: {htmlLabels: false, block: {padding: 0}}\n---\n";
    let radius = |layout: &BlockDiagramLayout| {
        let shape = layout
            .shape_geometries
            .iter()
            .find(|shape| shape.id == "A")
            .unwrap();
        let BlockShapeBoundary::Circle { radius, .. } = shape.boundary else {
            panic!("expected a painted circle");
        };
        (radius, shape.allocated.width.min(shape.allocated.height))
    };
    let ordinary = format!("{base}block\ncolumns 3\nA((\" \")) X B((\" \"))\n");
    let single = format!("{ordinary}A --> B\n");
    let repeated = format!("{ordinary}{}", "A --> B\n".repeat(5));
    let (_, no_edges) = layouts(&ordinary, &DeterministicTextMeasurer::default());
    let (_, single) = layouts(&single, &DeterministicTextMeasurer::default());
    let (legacy, repeated) = layouts(&repeated, &DeterministicTextMeasurer::default());
    assert_eq!(radius(&no_edges).0, 0.5);
    assert_eq!(radius(&single).0, 0.5);
    assert_eq!(radius(&legacy).0, 0.5);
    let (grown, slot) = radius(&repeated);
    assert!(grown > 0.5 && 2.0 * grown <= slot);

    let bidirectional = studio_layout(&format!("{base}block\nA((\" \"))\nA <--> A\n"));
    let (grown, slot) = radius(&bidirectional);
    assert!(grown > 0.5 && 2.0 * grown <= slot);
}

#[test]
fn repeated_child_to_ancestor_edges_open_both_internal_row_bands() {
    let source = concat!(
        "---\nconfig: {htmlLabels: false, block: {padding: 0}}\n---\n",
        "block\nblock:G\ncolumns 3\nX A((\" \")) Y\nend\n",
        "A --- G\n",
    );
    let pockets = |layout: &BlockDiagramLayout| {
        let [frame, neighbor] = ["G", "X"].map(|id| node(layout, id));
        [
            (neighbor.y - neighbor.height / 2.0) - (frame.y - frame.height / 2.0),
            (frame.y + frame.height / 2.0) - (neighbor.y + neighbor.height / 2.0),
        ]
    };
    let (_, single) = layouts(source, &DeterministicTextMeasurer::default());
    let (_, repeated) = layouts(
        &format!("{source}A --- G\n"),
        &DeterministicTextMeasurer::default(),
    );
    let before = pockets(&single);
    assert!(
        pockets(&repeated)
            .into_iter()
            .zip(before)
            .all(|(after, before)| after > before + 8.0)
    );
}

#[test]
fn a_nested_single_row_bypass_opens_the_ancestor_row_band() {
    let (legacy, elastic) = layouts(
        "---\nconfig: {block: {padding: 0}}\n---\n\
         block\ncolumns 3\nP Q R\nS block:Outer\ncolumns 1\nblock:Inner\n\
         columns 3\nA B C\nend\nend\nT\nU V W\nA -- \"audit\" --> C\n",
        &DeterministicTextMeasurer::default(),
    );
    assert_near(row_gap(&legacy, "Q", "Outer"), 0.0);
    assert!(row_gap(&elastic, "Q", "Outer") >= elastic.edges[0].label.as_ref().unwrap().height);
    assert_near(row_gap(&elastic, "Outer", "V"), 0.0);
    assert_near(col_gap(&elastic, "S", "Outer"), 0.0);
    assert_near(col_gap(&elastic, "Outer", "T"), 0.0);
}

#[test]
fn self_loop_reserves_a_corner_in_its_own_scope() {
    let (legacy, elastic) = layouts(
        "block\ncolumns 4\nblock:Group:3\ncolumns 3\n\
         B1 B2 B3\nB4 A B6\nB7 B8 B9\nend\nOutside\nA -- \"again\" --> A\n",
        &DeterministicTextMeasurer::default(),
    );
    let caption = elastic.edges[0].label.as_ref().unwrap();
    assert!(row_gap(&elastic, "B2", "A") >= 10.0);
    assert!(col_gap(&elastic, "A", "B6") >= 10.0 + caption.width);
    assert_near(row_gap(&elastic, "A", "B8"), row_gap(&legacy, "A", "B8"));
    assert_near(col_gap(&elastic, "B4", "A"), col_gap(&legacy, "B4", "A"));
    assert_near(
        node(&elastic, "Outside").width,
        node(&legacy, "Outside").width,
    );
}

#[test]
fn a_root_corner_loop_uses_the_open_top_and_right_sides() {
    for (grid, neighbor, vertical) in [
        ("columns 2\nP A[\"i\"]\nQ R\n", "P", false),
        ("columns 1\nA[\"i\"]\nB\n", "B", true),
    ] {
        let source = format!(
            "---\nconfig: {{block: {{padding: 0}}}}\n---\nblock\n{grid}A -- \"caption\" <--> A\n"
        );
        let (legacy, elastic) = layouts(&source, &DeterministicTextMeasurer::default());
        let gap = |layout| {
            if vertical {
                row_gap(layout, "A", neighbor)
            } else {
                col_gap(layout, neighbor, "A")
            }
        };
        assert_near(gap(&elastic), gap(&legacy));
    }
}

#[test]
fn large_authored_columns_keep_elastic_work_bounded_by_real_slots() {
    let (legacy, elastic) = layouts(
        "block\ncolumns 4398046511106\nA:4398046511104 B C\nB --> C\nC --> B\n",
        &DeterministicTextMeasurer::default(),
    );
    assert_near(col_gap(&legacy, "B", "C"), 8.0);
    assert!(col_gap(&elastic, "B", "C") >= 2.0 * 14.0);
    assert_near(node(&elastic, "A").width, node(&legacy, "A").width);
}

#[test]
fn grid_and_layout_share_one_measurement_per_caption() {
    #[derive(Default)]
    struct CaptionMeasurer(Cell<usize>);

    impl TextMeasurer for CaptionMeasurer {
        fn measure(&self, text: &str, _: &TextStyle) -> TextMetrics {
            let width = if text == "measured caption" {
                self.0.set(self.0.get() + 1);
                104.0
            } else {
                10.0
            };
            TextMetrics {
                width,
                height: 16.0,
                line_count: 1,
            }
        }
    }

    let measurer = CaptionMeasurer::default();
    let (legacy, elastic) = layouts(
        "---\nconfig:\n  htmlLabels: false\n---\nblock\nA -- \"measured caption\" --> B\n",
        &measurer,
    );
    assert_eq!(measurer.0.get(), 2);
    assert_eq!(legacy.edges[0].label.as_ref().unwrap().width, 108.0);
    assert_eq!(elastic.edges[0].label.as_ref().unwrap().width, 108.0);
    assert!(col_gap(&elastic, "A", "B") > 108.0);
}
