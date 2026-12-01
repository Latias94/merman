use std::{cell::Cell, sync::Arc};

use merman_model::presentation::RenderSemanticModel;
use merman_render_core::{
    LayoutNode,
    resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId},
    text::{DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle},
};

use super::{
    BlockDiagramLayout, BlockShapeBoundary, prepare_block_layout, prepare_shoal_block_layout,
};

fn layouts(source: &str, measurer: &dyn TextMeasurer) -> (BlockDiagramLayout, BlockDiagramLayout) {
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
    let (legacy, _, _) = prepare_block_layout(model, config, None, measurer, &legacy_work).unwrap();
    let shoal_work = Arc::new(OperationWorkMeter::new(policy));
    let (elastic, _, _) =
        prepare_shoal_block_layout(model, config, None, measurer, &shoal_work, 14.0).unwrap();
    assert!(shoal_work.used() > legacy_work.used());
    (legacy, elastic)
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
