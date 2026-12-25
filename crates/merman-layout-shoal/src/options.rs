/// Spacing distances in drawing units used by Shoal placement and routing.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    /// Minimum separation between neighboring nodes within the same rank.
    pub node: f64,
    /// Minimum separation between consecutive ranks along the flow axis.
    pub rank: f64,
    /// Minimum separation between parallel routed edges and obstacle clearances.
    pub edge: f64,
    /// Separation between disconnected components packed in the same scope.
    pub component: f64,
    /// Default separation between distinct edge ports along a face when unconstrained.
    pub port_sep: f64,
    /// Preferred center-to-center pitch between adjacent ports on a node or group face.
    pub port_pitch: f64,
    /// Minimum allowed center-to-center pitch when many ports share one face.
    pub min_port_pitch: f64,
    /// Minimum clearance kept between outer ports and box corners.
    pub corner_clearance: f64,
    /// Offset distance between stacked self-loop routes on the same node.
    pub loop_gap: f64,
    /// Offset along the edge direction between an endpoint contact and its start/end label.
    pub end_label_along: f64,
    /// Lateral offset across the edge direction for start/end endpoint labels.
    pub end_label_across: f64,
}

impl Default for Spacing {
    fn default() -> Self {
        Self {
            node: 44.0,
            rank: 48.0,
            edge: 14.0,
            component: 50.0,
            port_sep: 20.0,
            port_pitch: 16.0,
            min_port_pitch: 8.0,
            corner_clearance: 12.0,
            loop_gap: 6.0,
            end_label_along: 4.0,
            end_label_across: 6.0,
        }
    }
}

/// Geometric style of edge paths produced by Shoal.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RoutingStyle {
    /// Smooth cubic/channel curves between ranked ports.
    #[default]
    Curved,
    /// Use obstacle-aware global refinement when the layered routes can be improved.
    Orthogonal,
    /// Straight polyline segments through corridor knots without orthogonal refinement.
    Polyline,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum CyclePolicy {
    /// Anchor small cycles at their authored entry and use greedy FAS for larger cycles.
    #[default]
    HybridAdaptive,
    #[cfg_attr(not(test), allow(dead_code))]
    SccGreedyFas,
    #[cfg_attr(not(test), allow(dead_code))]
    SccDfs,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RankPolicy {
    #[cfg_attr(not(test), allow(dead_code))]
    TightenedLongestPath,
    BoundedNetworkSimplex {
        max_pivots: u32,
    },
}

impl Default for RankPolicy {
    fn default() -> Self {
        Self::BoundedNetworkSimplex { max_pivots: 64 }
    }
}

/// Policies controlling compound container direction inheritance and title placement.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupPolicy {
    /// Inherit the enclosing scope's flow direction when edges cross a group without an explicit direction.
    pub inherit_crossed_direction: bool,
    /// Shift or expand container title clearance when crossing stitches approach the title box.
    pub adaptive_title_clearance: bool,
    /// Let centered top titles move when at least two stitches cross a layered group's top border.
    /// Requires `adaptive_title_clearance`.
    pub adaptive_centered_titles: bool,
    /// Treat top-left titles as tabs attached to the group corner.
    pub flush_top_left_titles: bool,
}

impl Default for GroupPolicy {
    fn default() -> Self {
        Self {
            inherit_crossed_direction: true,
            adaptive_title_clearance: true,
            adaptive_centered_titles: false,
            flush_top_left_titles: false,
        }
    }
}

/// Strategy for arranging disconnected components within a scope.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PackingPolicy {
    /// Pack disconnected components into rows targeting a `width / height` aspect ratio.
    AspectTargeted {
        /// Desired `width / height` ratio for the packed bounding box.
        target_ratio: f64,
    },
    /// Place disconnected components in one strip across the flow axis.
    Strip,
}

impl Default for PackingPolicy {
    fn default() -> Self {
        Self::AspectTargeted { target_ratio: 1.6 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ComponentPacking {
    Standard(PackingPolicy),
    #[cfg_attr(
        not(any(feature = "compound", feature = "card-grid")),
        allow(dead_code)
    )]
    FitWidth {
        max_width: f64,
    },
}

/// Policy controlling whether layout keeps natural dimensions or adapts to a width budget.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum WidthPolicy {
    /// Preserve natural authored direction and spacing without width-driven folding.
    #[default]
    Natural,
    /// Adapt component packing, spacing, rank folding, or flow direction to fit a target width.
    FitWidth(FitWidthOptions),
}

/// Measured content budget and the adaptations allowed to fit it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FitWidthOptions {
    /// Container width before deducting viewport margins. Turns use this width.
    pub host_width: f64,
    /// Width available to the painted drawing after deducting viewport margins.
    pub max_width: f64,
    /// Allow horizontal graphs (`LR`/`RL`) to turn vertical (`TB`) when narrower than `turn_breakpoint`.
    pub allow_turn: bool,
    /// Host width threshold below which horizontal graphs may turn vertical when `allow_turn` is set.
    pub turn_breakpoint: f64,
    /// Allow wide ranks to fold into stacked sub-rows when needed to fit `max_width`.
    pub fold_wide_ranks: bool,
    /// Keep the caller's node spacing in every trial.
    pub preserve_node_spacing: bool,
    /// Keep the caller's rank spacing in compact trials.
    pub preserve_rank_spacing: bool,
    /// Keep measured group padding in every trial.
    pub preserve_group_padding: bool,
    /// Rank spacing after turning vertical, also used as a lower bound for component spacing.
    pub turned_vertical_rank_spacing: Option<f64>,
}

impl FitWidthOptions {
    /// Fits a content width with no direction change or rank folding by default.
    pub fn new(max_width: f64) -> Self {
        Self {
            host_width: max_width,
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            preserve_node_spacing: false,
            preserve_rank_spacing: false,
            preserve_group_padding: false,
            turned_vertical_rank_spacing: None,
        }
    }

    /// Sets the host container width used to evaluate `turn_breakpoint` before deducting margins.
    pub fn with_host_width(mut self, host_width: f64) -> Self {
        self.host_width = host_width;
        self
    }

    /// Allows horizontal layouts to turn vertical below the given host width.
    pub fn with_turn_breakpoint(mut self, turn_breakpoint: f64) -> Self {
        self.allow_turn = true;
        self.turn_breakpoint = turn_breakpoint;
        self
    }

    /// Enables or disables rank folding during width-adaptation trials.
    pub fn with_rank_folding(mut self, fold_wide_ranks: bool) -> Self {
        self.fold_wide_ranks = fold_wide_ranks;
        self
    }
}

#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BudgetCaps {
    pub max_dummies: usize,
    pub max_sweeps: u32,
    pub max_transpose_nodes: usize,
    pub max_weighed_gap_pieces: usize,
    /// Maximum intermediate group-boundary ports. An authored group endpoint remains an endpoint.
    pub max_border_ports: usize,
    pub max_ordered_compound_ports: usize,
    /// Maximum edges admitted to the global compound-ordering proxy graph and cross-group refinement gate.
    pub max_ordered_compound_edges: usize,
    /// Maximum vertices in the optional orthogonal visibility graph.
    pub max_ortho_grid_nodes: usize,
}

impl Default for BudgetCaps {
    fn default() -> Self {
        Self {
            max_dummies: 20_000,
            max_sweeps: 24,
            max_transpose_nodes: 600,
            max_weighed_gap_pieces: 400,
            max_border_ports: 40_000,
            max_ordered_compound_ports: 400,
            max_ordered_compound_edges: 500,
            max_ortho_grid_nodes: crate::ortho::DEFAULT_MAX_ORTHO_GRID_NODES,
        }
    }
}

/// Top-level solver options controlling spacing, routing, group behavior, packing, and width adaptation.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Spacing distances in drawing units.
    pub spacing: Spacing,
    /// Preferred geometric style for routed edges.
    pub routing: RoutingStyle,
    /// Allow unlabelled orthogonal fans of consistently styled edges to share a trunk.
    pub bus_routing: bool,
    /// Try centering short middle labels on their route within the original rank gap.
    pub inline_labels: bool,
    /// Allow adjacent ranks to use free space below or above their shorter members.
    pub compact_ranks: bool,
    /// Route edges separated by closed swimlanes outside the lane bank.
    pub strict_lane_routing: bool,
    /// Reuse proven unchanged flat components from the last accepted editor solve in the scratch.
    pub reuse_unchanged_components: bool,
    pub(crate) cycle_policy: CyclePolicy,
    pub(crate) rank_policy: RankPolicy,
    /// Compound container direction and title clearance policies.
    pub group_policy: GroupPolicy,
    /// Disconnected-component packing strategy.
    pub packing: PackingPolicy,
    pub(crate) packing_override: Option<ComponentPacking>,
    /// Natural vs. width-adaptive fitting policy.
    pub width_policy: WidthPolicy,
    pub(crate) caps: BudgetCaps,
    /// Include each node's local layered rank in the result for editor sessions.
    pub capture_node_ranks: bool,
}

impl Options {
    pub(crate) fn component_packing(&self) -> ComponentPacking {
        self.packing_override
            .unwrap_or(ComponentPacking::Standard(self.packing))
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            spacing: Spacing::default(),
            routing: RoutingStyle::default(),
            bus_routing: true,
            inline_labels: true,
            compact_ranks: true,
            strict_lane_routing: false,
            reuse_unchanged_components: false,
            cycle_policy: CyclePolicy::default(),
            rank_policy: RankPolicy::default(),
            group_policy: GroupPolicy::default(),
            packing: PackingPolicy::default(),
            packing_override: None,
            width_policy: WidthPolicy::default(),
            caps: BudgetCaps::default(),
            capture_node_ranks: false,
        }
    }
}
