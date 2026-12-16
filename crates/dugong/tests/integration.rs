//! Consolidated integration test harness for `dugong`.

#[path = "acyclic_test.rs"]
mod acyclic_test;

#[path = "add_border_segments_test.rs"]
mod add_border_segments_test;

#[path = "bundle_test.rs"]
mod bundle_test;

#[path = "coordinate_system_test.rs"]
mod coordinate_system_test;

#[path = "feasible_tree_test.rs"]
mod feasible_tree_test;

#[path = "greedy_fas_test.rs"]
mod greedy_fas_test;

#[path = "layout_test.rs"]
mod layout_test;

#[path = "nesting_graph_test.rs"]
mod nesting_graph_test;

#[path = "network_simplex_test.rs"]
mod network_simplex_test;

#[path = "normalize_test.rs"]
mod normalize_test;

#[path = "order_add_subgraph_constraints_test.rs"]
mod order_add_subgraph_constraints_test;

#[path = "order_barycenter_test.rs"]
mod order_barycenter_test;

#[path = "order_build_layer_graph_test.rs"]
mod order_build_layer_graph_test;

#[path = "order_cross_count_test.rs"]
mod order_cross_count_test;

#[path = "order_init_order_test.rs"]
mod order_init_order_test;

#[path = "order_order_test.rs"]
mod order_order_test;

#[path = "order_resolve_conflicts_test.rs"]
mod order_resolve_conflicts_test;

#[path = "order_sort_subgraph_test.rs"]
mod order_sort_subgraph_test;

#[path = "order_sort_test.rs"]
mod order_sort_test;

#[path = "parent_dummy_chains_test.rs"]
mod parent_dummy_chains_test;

#[path = "position_bk_test.rs"]
mod position_bk_test;

#[path = "position_test.rs"]
mod position_test;

#[path = "rank_test.rs"]
mod rank_test;

#[path = "rank_util_test.rs"]
mod rank_util_test;

#[path = "unique_id_test.rs"]
mod unique_id_test;

#[path = "util_test.rs"]
mod util_test;

#[path = "version_test.rs"]
mod version_test;
