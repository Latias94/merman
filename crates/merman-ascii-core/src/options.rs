use crate::color::{AsciiColorMode, AsciiColorTheme};
use crate::error::{AsciiError, Result};
use crate::output::AsciiOutputEncoding;
use std::fmt;
use std::str::FromStr;

/// Returned when parsing an ASCII option enum from a string fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsciiOptionParseError {
    expected: &'static str,
}

impl AsciiOptionParseError {
    pub(crate) const fn new(expected: &'static str) -> Self {
        Self { expected }
    }

    #[must_use]
    pub const fn expected(self) -> &'static str {
        self.expected
    }
}

impl fmt::Display for AsciiOptionParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.expected)
    }
}

impl std::error::Error for AsciiOptionParseError {}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsciiCharset {
    #[default]
    Unicode,
    Ascii,
}

impl FromStr for AsciiCharset {
    type Err = AsciiOptionParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ascii" => Ok(Self::Ascii),
            "unicode" => Ok(Self::Unicode),
            _ => Err(AsciiOptionParseError::new("expected `ascii` or `unicode`")),
        }
    }
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsciiDirection {
    #[default]
    LeftRight,
    TopDown,
}

impl FromStr for AsciiDirection {
    type Err = AsciiOptionParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "lr" | "leftright" | "left-right" | "left_right" => Ok(Self::LeftRight),
            "td" | "tb" | "topdown" | "top-down" | "top_down" => Ok(Self::TopDown),
            _ => Err(AsciiOptionParseError::new(
                "expected `lr`, `leftRight`, `left-right`, `td`, `topDown`, or `top-down`",
            )),
        }
    }
}

/// Terminal display-width convention used by every text measurement and placement operation.
///
/// `Unicode` follows the non-CJK width table exposed by the pinned `unicode-width` dependency.
/// `Cjk` additionally treats East Asian ambiguous characters as wide. Hosts should select the
/// profile that matches the terminal in which the rendered text will be displayed.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalWidthProfile {
    #[default]
    Unicode,
    Cjk,
}

impl FromStr for TerminalWidthProfile {
    type Err = AsciiOptionParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "unicode" => Ok(Self::Unicode),
            "cjk" => Ok(Self::Cjk),
            _ => Err(AsciiOptionParseError::new("expected `unicode` or `cjk`")),
        }
    }
}

/// Family layout selection. Auto tries Compact once when Canonical exceeds an explicit viewport.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsciiLayoutProfile {
    #[default]
    Canonical,
    Compact,
    /// Requires a bounded viewport; only admitted families may retry with Compact.
    Auto,
}

impl AsciiLayoutProfile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Canonical => "canonical",
            Self::Compact => "compact",
            Self::Auto => "auto",
        }
    }
}

impl FromStr for AsciiLayoutProfile {
    type Err = AsciiOptionParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "canonical" => Ok(Self::Canonical),
            "compact" => Ok(Self::Compact),
            "auto" => Ok(Self::Auto),
            _ => Err(AsciiOptionParseError::new(
                "expected `canonical`, `compact`, or `auto`",
            )),
        }
    }
}

/// Presentation policy for admitted Agentflow, Flowchart, Requirement, Swimlane, and State graphs.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsciiGraphPresentation {
    #[default]
    Strict,
    /// Permits a complete Plain graph document after a bounded graph planning miss.
    Adaptive,
}

impl AsciiGraphPresentation {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Adaptive => "adaptive",
        }
    }
}

impl FromStr for AsciiGraphPresentation {
    type Err = AsciiOptionParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "strict" => Ok(Self::Strict),
            "adaptive" => Ok(Self::Adaptive),
            _ => Err(AsciiOptionParseError::new(
                "expected `strict` or `adaptive`",
            )),
        }
    }
}

/// Controls whether a flat Flowchart may reserve extra geometry for routing.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsciiGraphRoutingSpace {
    /// Reserve routing capacity and allow bounded geometry rebuilds.
    #[default]
    Expand,
    /// Route at the requested spacing, with intrinsic content, shape, and stroke minima.
    Fixed,
}

impl FromStr for AsciiGraphRoutingSpace {
    type Err = AsciiOptionParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "expand" => Ok(Self::Expand),
            "fixed" => Ok(Self::Fixed),
            _ => Err(AsciiOptionParseError::new("expected `expand` or `fixed`")),
        }
    }
}

impl AsciiGraphRoutingSpace {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Expand => "expand",
            Self::Fixed => "fixed",
        }
    }
}

impl TerminalWidthProfile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unicode => "unicode",
            Self::Cjk => "cjk",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AsciiRenderOptions {
    pub charset: AsciiCharset,
    pub terminal_width_profile: TerminalWidthProfile,
    pub layout_profile: AsciiLayoutProfile,
    pub graph_presentation: AsciiGraphPresentation,
    pub graph_routing_space: AsciiGraphRoutingSpace,
    pub default_direction: AsciiDirection,
    pub color_mode: AsciiColorMode,
    pub color_theme: AsciiColorTheme,
    /// Fallback padding for both node axes, measured in terminal cells. Graph families use a
    /// tighter vertical default unless scalar or axis padding is explicitly selected.
    pub box_border_padding: usize,
    /// Horizontal node padding; `None` uses `box_border_padding`.
    pub node_padding_x: Option<usize>,
    /// Vertical node padding; `None` uses the family default or explicit scalar padding.
    pub node_padding_y: Option<usize>,
    pub graph_padding_x: usize,
    pub graph_padding_y: usize,
    pub flowchart_node_label_wrap_width: usize,
    pub sequence_participant_spacing: usize,
    pub sequence_message_spacing: usize,
    pub sequence_self_message_width: usize,
    pub sequence_mirror_actors: bool,
    pub xychart_vertical_plot_height: usize,
    pub xychart_category_band_width: usize,
    pub xychart_horizontal_plot_width: usize,
    pub relation_summary_diagnostics: bool,
    layout_overrides: u8,
}

/// Host facts and explicit presentation choices resolved before family rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AsciiHostPolicy {
    structural_charset: AsciiCharset,
    terminal_width_profile: TerminalWidthProfile,
    color_mode: AsciiColorMode,
}

/// Output facts shared by measurement, viewport admission, and encoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsciiOutputPolicy {
    pub terminal_width_profile: TerminalWidthProfile,
    pub color_mode: AsciiColorMode,
    pub encoding: AsciiOutputEncoding,
}

/// Flowchart-owned projection and geometry policy. The family boundary reduces this view to a
/// graph-scene policy only after Flowchart semantics have been projected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlowchartLayoutPolicy {
    pub routing_space: AsciiGraphRoutingSpace,
    /// Padding inside a node frame, measured in terminal cells.
    pub node_padding_x: usize,
    pub node_padding_y: usize,
    /// Gap between ranked graph columns and rows.
    pub rank_gap_x: usize,
    pub rank_gap_y: usize,
    pub node_label_wrap_width: usize,
    /// Horizontal and vertical clearance around compound subgraph members.
    pub group_padding_x: usize,
    pub group_padding_y: usize,
    /// Extra rows reserved for a compound group title before its members.
    pub group_title_clearance: usize,
    /// Bounded search radius used when moving edge labels away from route cells.
    pub edge_label_lane_radius: usize,
    pub default_direction: AsciiDirection,
    pub structural_charset: AsciiCharset,
    pub terminal_width_profile: TerminalWidthProfile,
}

impl FlowchartLayoutPolicy {
    pub const DEFAULT_EDGE_LABEL_LANE_RADIUS: usize =
        GraphLayoutPolicy::DEFAULT_EDGE_LABEL_LANE_RADIUS;

    pub const fn graph_policy(self) -> GraphLayoutPolicy {
        GraphLayoutPolicy {
            routing_space: self.routing_space,
            node_padding_x: self.node_padding_x,
            node_padding_y: self.node_padding_y,
            rank_gap_x: self.rank_gap_x,
            rank_gap_y: self.rank_gap_y,
            group_padding_x: self.group_padding_x,
            group_padding_y: self.group_padding_y,
            group_title_clearance: self.group_title_clearance,
            edge_label_lane_radius: self.edge_label_lane_radius,
            structural_charset: self.structural_charset,
            terminal_width_profile: self.terminal_width_profile,
        }
    }
}

/// Family-neutral graph-scene geometry consumed only after semantic projection. Flowchart and
/// State construct this policy independently so profile experiments cannot cross family bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphLayoutPolicy {
    pub routing_space: AsciiGraphRoutingSpace,
    pub node_padding_x: usize,
    pub node_padding_y: usize,
    pub rank_gap_x: usize,
    pub rank_gap_y: usize,
    pub group_padding_x: usize,
    pub group_padding_y: usize,
    pub group_title_clearance: usize,
    pub edge_label_lane_radius: usize,
    pub structural_charset: AsciiCharset,
    pub terminal_width_profile: TerminalWidthProfile,
}

impl GraphLayoutPolicy {
    pub const DEFAULT_EDGE_LABEL_LANE_RADIUS: usize = 4;

    pub fn expands_routing_space(&self) -> bool {
        self.routing_space == AsciiGraphRoutingSpace::Expand
    }
}

/// Sequence-owned geometry policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceLayoutPolicy {
    pub participant_label_wrap_width: usize,
    pub participant_spacing: usize,
    pub message_spacing: usize,
    pub message_label_left_margin: usize,
    pub message_label_overflow_buffer: usize,
    pub self_message_width: usize,
    pub note_side_gutter: usize,
    pub note_wrap_width: usize,
    pub box_content_gutter: usize,
    pub section_title_gutter: usize,
    pub section_title_wrap_width: usize,
    pub control_participant_gutter: usize,
    pub control_content_gutter: usize,
    pub control_nested_gutter: usize,
    pub control_depth_gutter: usize,
    pub title_bottom_spacing: usize,
    pub mirror_actors: bool,
    pub structural_charset: AsciiCharset,
    pub terminal_width_profile: TerminalWidthProfile,
}

/// XYChart-owned geometry policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XyChartLayoutPolicy {
    pub vertical_plot_height: usize,
    pub category_band_width: usize,
    pub horizontal_plot_width: usize,
    pub structural_charset: AsciiCharset,
    pub terminal_width_profile: TerminalWidthProfile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsciiLayoutPolicies {
    pub profile: AsciiLayoutProfile,
    pub flowchart: FlowchartLayoutPolicy,
    pub agentflow: GraphLayoutPolicy,
    pub requirement: GraphLayoutPolicy,
    pub state: GraphLayoutPolicy,
    pub usecase: GraphLayoutPolicy,
    pub sequence: SequenceLayoutPolicy,
    pub xychart: XyChartLayoutPolicy,
}

/// The one internal policy resolution seam. The public options record remains a compatibility
/// façade while family modules consume only the resolved view they own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedAsciiPolicies {
    pub options: AsciiRenderOptions,
    pub layout: AsciiLayoutPolicies,
    pub output: AsciiOutputPolicy,
}

const OVERRIDE_GRAPH_PADDING_X: u8 = 1 << 0;
const OVERRIDE_GRAPH_PADDING_Y: u8 = 1 << 1;
const OVERRIDE_FLOWCHART_WRAP_WIDTH: u8 = 1 << 2;
const OVERRIDE_SEQUENCE_PARTICIPANT_SPACING: u8 = 1 << 3;
const OVERRIDE_NODE_PADDING: u8 = 1 << 4;
const OVERRIDE_COLOR_THEME: u8 = 1 << 5;
const COMPACT_FLOWCHART_WRAP_WIDTH: usize = 24;
const COMPACT_FLOWCHART_RANK_GAP_X: usize = 3;
const COMPACT_SEQUENCE_PARTICIPANT_SPACING: usize = 3;

impl Default for AsciiRenderOptions {
    fn default() -> Self {
        Self {
            charset: AsciiCharset::Unicode,
            terminal_width_profile: TerminalWidthProfile::Unicode,
            layout_profile: AsciiLayoutProfile::Canonical,
            graph_presentation: AsciiGraphPresentation::Strict,
            graph_routing_space: AsciiGraphRoutingSpace::Expand,
            default_direction: AsciiDirection::LeftRight,
            color_mode: AsciiColorMode::Plain,
            color_theme: AsciiColorTheme::default_light(),
            box_border_padding: 1,
            node_padding_x: None,
            node_padding_y: None,
            graph_padding_x: 5,
            graph_padding_y: 5,
            flowchart_node_label_wrap_width: 40,
            sequence_participant_spacing: 5,
            sequence_message_spacing: 1,
            sequence_self_message_width: 4,
            sequence_mirror_actors: false,
            xychart_vertical_plot_height: 5,
            xychart_category_band_width: 3,
            xychart_horizontal_plot_width: 10,
            relation_summary_diagnostics: false,
            layout_overrides: 0,
        }
    }
}

impl AsciiRenderOptions {
    pub fn ascii() -> Self {
        Self {
            charset: AsciiCharset::Ascii,
            ..Self::default()
        }
    }

    pub fn unicode() -> Self {
        Self::default()
    }

    pub fn with_color_mode(mut self, color_mode: AsciiColorMode) -> Self {
        self.color_mode = color_mode;
        self
    }

    pub fn with_terminal_width_profile(mut self, profile: TerminalWidthProfile) -> Self {
        self.terminal_width_profile = profile;
        self
    }

    #[must_use]
    pub fn with_layout_profile(mut self, profile: AsciiLayoutProfile) -> Self {
        self.layout_profile = profile;
        self
    }

    #[must_use]
    pub fn with_graph_presentation(mut self, presentation: AsciiGraphPresentation) -> Self {
        self.graph_presentation = presentation;
        self
    }

    /// Selects the graph's routing space independently of viewport layout selection.
    #[must_use]
    pub fn with_graph_routing_space(mut self, space: AsciiGraphRoutingSpace) -> Self {
        self.graph_routing_space = space;
        self
    }

    /// Sets the fallback node padding for both axes. Explicit axis overrides take precedence.
    /// Use this builder to preserve an explicit value equal to the legacy scalar default.
    #[must_use]
    pub fn with_node_padding(mut self, padding: usize) -> Self {
        self.box_border_padding = padding;
        self.layout_overrides |= OVERRIDE_NODE_PADDING;
        self
    }

    /// Sets horizontal padding inside graph node frames. Zero padding is supported.
    #[must_use]
    pub fn with_node_padding_x(mut self, padding: usize) -> Self {
        self.node_padding_x = Some(padding);
        self
    }

    /// Sets vertical padding inside graph node frames. Zero padding is supported.
    #[must_use]
    pub fn with_node_padding_y(mut self, padding: usize) -> Self {
        self.node_padding_y = Some(padding);
        self
    }

    #[must_use]
    pub fn with_graph_padding_x(mut self, padding: usize) -> Self {
        self.graph_padding_x = padding;
        self.layout_overrides |= OVERRIDE_GRAPH_PADDING_X;
        self
    }

    /// Sets the preferred vertical rank gap, including an explicit legacy default of five.
    #[must_use]
    pub fn with_graph_padding_y(mut self, padding: usize) -> Self {
        self.graph_padding_y = padding;
        self.layout_overrides |= OVERRIDE_GRAPH_PADDING_Y;
        self
    }

    pub fn with_color_theme(mut self, color_theme: AsciiColorTheme) -> Self {
        self.color_theme = color_theme;
        self.layout_overrides |= OVERRIDE_COLOR_THEME;
        self
    }

    /// Returns true when the caller explicitly configured a terminal color palette via
    /// [`Self::with_color_theme`] or mutated `color_theme` away from the default light palette.
    #[must_use]
    pub fn has_explicit_color_theme(&self) -> bool {
        (self.layout_overrides & OVERRIDE_COLOR_THEME) != 0
            || self.color_theme != AsciiColorTheme::default_light()
    }

    pub fn with_sequence_mirror_actors(mut self, mirror_actors: bool) -> Self {
        self.sequence_mirror_actors = mirror_actors;
        self
    }

    pub fn with_flowchart_node_label_wrap_width(mut self, width: usize) -> Self {
        self.flowchart_node_label_wrap_width = width;
        self.layout_overrides |= OVERRIDE_FLOWCHART_WRAP_WIDTH;
        self
    }

    #[must_use]
    pub fn with_sequence_participant_spacing(mut self, spacing: usize) -> Self {
        self.sequence_participant_spacing = spacing;
        self.layout_overrides |= OVERRIDE_SEQUENCE_PARTICIPANT_SPACING;
        self
    }

    pub fn with_xychart_vertical_plot_height(mut self, height: usize) -> Self {
        self.xychart_vertical_plot_height = height;
        self
    }

    pub fn with_xychart_category_band_width(mut self, width: usize) -> Self {
        self.xychart_category_band_width = width;
        self
    }

    pub fn with_xychart_horizontal_plot_width(mut self, width: usize) -> Self {
        self.xychart_horizontal_plot_width = width;
        self
    }

    pub fn with_relation_summary_diagnostics(mut self, enabled: bool) -> Self {
        self.relation_summary_diagnostics = enabled;
        self
    }

    #[doc(hidden)]
    pub fn resolve_policies(self) -> ResolvedAsciiPolicies {
        let host = AsciiHostPolicy {
            structural_charset: self.structural_charset(),
            terminal_width_profile: self.terminal_width_profile,
            color_mode: self.color_mode,
        };
        ResolvedAsciiPolicies {
            options: self,
            layout: AsciiLayoutPolicies {
                profile: self.layout_profile,
                flowchart: FlowchartLayoutPolicy {
                    routing_space: self.graph_routing_space,
                    node_padding_x: self.node_padding_x.unwrap_or(self.box_border_padding),
                    node_padding_y: self.resolved_graph_node_padding_y(),
                    rank_gap_x: self.resolved_flowchart_rank_gap_x(),
                    rank_gap_y: self.resolved_graph_rank_gap_y(),
                    node_label_wrap_width: self.resolved_flowchart_wrap_width(),
                    group_padding_x: 2,
                    group_padding_y: 2,
                    group_title_clearance: 3,
                    edge_label_lane_radius: FlowchartLayoutPolicy::DEFAULT_EDGE_LABEL_LANE_RADIUS,
                    default_direction: self.default_direction,
                    structural_charset: host.structural_charset,
                    terminal_width_profile: host.terminal_width_profile,
                },
                state: terminal_graph_layout_policy(self, host),
                usecase: terminal_graph_layout_policy(self, host),
                agentflow: terminal_graph_layout_policy(self, host),
                requirement: terminal_graph_layout_policy(self, host),
                sequence: SequenceLayoutPolicy {
                    participant_label_wrap_width: 12,
                    participant_spacing: self.resolved_sequence_participant_spacing(),
                    message_spacing: self.sequence_message_spacing,
                    message_label_left_margin: 2,
                    message_label_overflow_buffer: 10,
                    self_message_width: self.sequence_self_message_width,
                    note_side_gutter: 2,
                    note_wrap_width: 24,
                    box_content_gutter: 2,
                    section_title_gutter: 2,
                    section_title_wrap_width: 12,
                    control_participant_gutter: 2,
                    control_content_gutter: 1,
                    control_nested_gutter: 2,
                    control_depth_gutter: 2,
                    title_bottom_spacing: 0,
                    mirror_actors: self.sequence_mirror_actors,
                    structural_charset: host.structural_charset,
                    terminal_width_profile: host.terminal_width_profile,
                },
                xychart: XyChartLayoutPolicy {
                    vertical_plot_height: self.xychart_vertical_plot_height,
                    category_band_width: self.xychart_category_band_width,
                    horizontal_plot_width: self.xychart_horizontal_plot_width,
                    structural_charset: host.structural_charset,
                    terminal_width_profile: host.terminal_width_profile,
                },
            },
            output: AsciiOutputPolicy {
                terminal_width_profile: host.terminal_width_profile,
                color_mode: host.color_mode,
                encoding: AsciiOutputEncoding::from_color_mode(host.color_mode),
            },
        }
    }

    fn resolved_flowchart_rank_gap_x(self) -> usize {
        if self.layout_profile == AsciiLayoutProfile::Compact
            && self.layout_overrides & OVERRIDE_GRAPH_PADDING_X == 0
            && self.graph_padding_x == Self::default().graph_padding_x
        {
            COMPACT_FLOWCHART_RANK_GAP_X
        } else {
            self.graph_padding_x
        }
    }

    fn resolved_graph_node_padding_y(self) -> usize {
        self.node_padding_y.unwrap_or_else(|| {
            if self.layout_overrides & OVERRIDE_NODE_PADDING == 0
                && self.box_border_padding == Self::default().box_border_padding
            {
                0
            } else {
                self.box_border_padding
            }
        })
    }

    fn resolved_graph_rank_gap_y(self) -> usize {
        if self.layout_overrides & OVERRIDE_GRAPH_PADDING_Y == 0
            && self.graph_padding_y == Self::default().graph_padding_y
        {
            1
        } else {
            self.graph_padding_y
        }
    }

    fn resolved_flowchart_wrap_width(self) -> usize {
        if self.layout_profile == AsciiLayoutProfile::Compact
            && self.layout_overrides & OVERRIDE_FLOWCHART_WRAP_WIDTH == 0
            && self.flowchart_node_label_wrap_width
                == Self::default().flowchart_node_label_wrap_width
        {
            COMPACT_FLOWCHART_WRAP_WIDTH
        } else {
            self.flowchart_node_label_wrap_width
        }
    }

    fn resolved_sequence_participant_spacing(self) -> usize {
        if self.layout_profile == AsciiLayoutProfile::Compact
            && self.layout_overrides & OVERRIDE_SEQUENCE_PARTICIPANT_SPACING == 0
            && self.sequence_participant_spacing == Self::default().sequence_participant_spacing
        {
            COMPACT_SEQUENCE_PARTICIPANT_SPACING
        } else {
            self.sequence_participant_spacing
        }
    }

    #[doc(hidden)]
    #[cfg(any(test, feature = "test-support"))]
    pub fn flowchart_layout(self) -> FlowchartLayoutPolicy {
        self.resolve_policies().layout.flowchart
    }

    #[doc(hidden)]
    #[cfg(any(test, feature = "test-support"))]
    pub fn sequence_layout(self) -> SequenceLayoutPolicy {
        self.resolve_policies().layout.sequence
    }

    #[doc(hidden)]
    #[cfg(any(test, feature = "test-support"))]
    pub fn xychart_layout(self) -> XyChartLayoutPolicy {
        self.resolve_policies().layout.xychart
    }

    /// Returns the structural glyph set that can preserve one-cell grid topology.
    ///
    /// Unicode box-drawing and marker characters are East Asian Ambiguous. The CJK width table
    /// assigns them two cells, while every current planner models a structural token as one cell.
    /// Falling back to ASCII structure keeps authored CJK/ambiguous text profile-correct without
    /// corrupting borders, routes, or alignment.
    #[doc(hidden)]
    pub fn structural_charset(&self) -> AsciiCharset {
        match self.terminal_width_profile {
            TerminalWidthProfile::Unicode => self.charset,
            TerminalWidthProfile::Cjk => AsciiCharset::Ascii,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.graph_routing_space == AsciiGraphRoutingSpace::Fixed
            && self.graph_presentation == AsciiGraphPresentation::Adaptive
        {
            return Err(AsciiError::InvalidOption {
                field: "graph_routing_space",
                message: "fixed routing space requires strict graph presentation",
            });
        }

        if self.flowchart_node_label_wrap_width == 0 {
            return Err(AsciiError::InvalidOption {
                field: "flowchart_node_label_wrap_width",
                message: "must be greater than 0",
            });
        }

        if self.sequence_self_message_width < 2 {
            return Err(AsciiError::InvalidOption {
                field: "sequence_self_message_width",
                message: "must be at least 2",
            });
        }

        if self.xychart_vertical_plot_height < 2 {
            return Err(AsciiError::InvalidOption {
                field: "xychart_vertical_plot_height",
                message: "must be at least 2",
            });
        }

        if self.xychart_category_band_width == 0 {
            return Err(AsciiError::InvalidOption {
                field: "xychart_category_band_width",
                message: "must be greater than 0",
            });
        }

        if self.xychart_horizontal_plot_width < 2 {
            return Err(AsciiError::InvalidOption {
                field: "xychart_horizontal_plot_width",
                message: "must be at least 2",
            });
        }

        Ok(())
    }
}

fn terminal_graph_layout_policy(
    options: AsciiRenderOptions,
    host: AsciiHostPolicy,
) -> GraphLayoutPolicy {
    GraphLayoutPolicy {
        routing_space: AsciiGraphRoutingSpace::Expand,
        node_padding_x: options.node_padding_x.unwrap_or(options.box_border_padding),
        node_padding_y: options.resolved_graph_node_padding_y(),
        rank_gap_x: options.graph_padding_x,
        rank_gap_y: options.resolved_graph_rank_gap_y(),
        group_padding_x: 2,
        group_padding_y: 2,
        group_title_clearance: 3,
        edge_label_lane_radius: GraphLayoutPolicy::DEFAULT_EDGE_LABEL_LANE_RADIUS,
        structural_charset: host.structural_charset,
        terminal_width_profile: host.terminal_width_profile,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_profile_uses_single_cell_ascii_structure() {
        let options =
            AsciiRenderOptions::unicode().with_terminal_width_profile(TerminalWidthProfile::Cjk);

        assert_eq!(options.structural_charset(), AsciiCharset::Ascii);
    }

    #[test]
    fn node_padding_defaults_and_legacy_scalar_apply_to_both_graph_axes() {
        for padding in [0, 1, 3] {
            let options = AsciiRenderOptions::unicode().with_node_padding(padding);
            options.validate().expect("zero node padding is valid");
            let layout = options.resolve_policies().layout;
            assert_eq!(layout.flowchart.node_padding_x, padding);
            assert_eq!(layout.flowchart.node_padding_y, padding);
            assert_eq!(layout.state.node_padding_x, padding);
            assert_eq!(layout.state.node_padding_y, padding);
        }
        let defaults = AsciiRenderOptions::unicode();
        assert_eq!(defaults.box_border_padding, 1);
        assert_eq!(defaults.node_padding_x, None);
        assert_eq!(defaults.node_padding_y, None);
        let layout = defaults.resolve_policies().layout;
        assert_eq!(layout.flowchart.node_padding_x, 1);
        assert_eq!(layout.flowchart.node_padding_y, 0);
        assert_eq!(layout.flowchart.rank_gap_y, 1);
        assert_eq!(layout.state.node_padding_x, 1);
        assert_eq!(layout.state.node_padding_y, 0);
        assert_eq!(layout.state.rank_gap_y, 1);
        for padding in [0, 3] {
            let mut options = defaults;
            options.box_border_padding = padding;
            options.graph_padding_y = padding;
            let layout = options.resolve_policies().layout;
            assert_eq!(layout.flowchart.node_padding_y, padding);
            assert_eq!(layout.flowchart.rank_gap_y, padding);
            assert_eq!(layout.state.node_padding_y, padding);
            assert_eq!(layout.state.rank_gap_y, padding);
        }
    }

    #[test]
    fn explicit_vertical_graph_spacing_preserves_even_the_legacy_default() {
        for spacing in [0, 1, 5, 7] {
            let layout = AsciiRenderOptions::unicode()
                .with_graph_padding_y(spacing)
                .resolve_policies()
                .layout;
            assert_eq!(layout.flowchart.rank_gap_y, spacing);
            assert_eq!(layout.state.rank_gap_y, spacing);
        }
    }

    #[test]
    fn node_axis_overrides_win_over_scalar_regardless_of_builder_order_or_profile() {
        for profile in [AsciiLayoutProfile::Canonical, AsciiLayoutProfile::Compact] {
            for options in [
                AsciiRenderOptions::unicode()
                    .with_node_padding(2)
                    .with_node_padding_x(3)
                    .with_node_padding_y(0),
                AsciiRenderOptions::unicode()
                    .with_node_padding_y(0)
                    .with_node_padding_x(3)
                    .with_node_padding(2),
            ] {
                options
                    .validate()
                    .expect("independent zero padding is valid");
                let layout = options
                    .with_layout_profile(profile)
                    .resolve_policies()
                    .layout;
                assert_eq!(layout.flowchart.node_padding_x, 3);
                assert_eq!(layout.flowchart.node_padding_y, 0);
                assert_eq!(layout.state.node_padding_x, 3);
                assert_eq!(layout.state.node_padding_y, 0);
                assert_eq!(layout.flowchart.graph_policy().node_padding_x, 3);
                assert_eq!(layout.flowchart.graph_policy().node_padding_y, 0);
            }
        }
    }

    #[test]
    fn resolved_compact_policy_changes_only_admitted_family_fields() {
        let canonical = AsciiRenderOptions::unicode().resolve_policies();
        let compact = AsciiRenderOptions::unicode()
            .with_layout_profile(AsciiLayoutProfile::Compact)
            .resolve_policies();

        assert_eq!(canonical.output, compact.output);
        assert_eq!(canonical.layout.usecase, compact.layout.usecase);
        assert_eq!(canonical.options.flowchart_node_label_wrap_width, 40);
        assert_eq!(compact.options.flowchart_node_label_wrap_width, 40);
        assert_eq!(canonical.options.sequence_participant_spacing, 5);
        assert_eq!(compact.options.sequence_participant_spacing, 5);
        assert_eq!(canonical.layout.flowchart.rank_gap_x, 5);
        assert_eq!(compact.layout.flowchart.rank_gap_x, 3);
        assert_eq!(
            canonical.layout.flowchart.rank_gap_y,
            compact.layout.flowchart.rank_gap_y
        );
        assert_ne!(
            canonical.layout.flowchart.node_label_wrap_width,
            compact.layout.flowchart.node_label_wrap_width
        );
        assert_eq!(
            canonical.layout.flowchart.node_padding_x,
            compact.layout.flowchart.node_padding_x
        );
        assert_eq!(
            canonical.layout.flowchart.node_padding_y,
            compact.layout.flowchart.node_padding_y
        );
        assert_eq!(
            canonical.layout.flowchart.group_padding_x,
            compact.layout.flowchart.group_padding_x
        );
        assert_eq!(
            canonical.layout.flowchart.group_padding_y,
            compact.layout.flowchart.group_padding_y
        );
        assert_eq!(
            canonical.layout.flowchart.group_title_clearance,
            compact.layout.flowchart.group_title_clearance
        );
        assert_eq!(
            canonical.layout.flowchart.edge_label_lane_radius,
            compact.layout.flowchart.edge_label_lane_radius
        );
        assert_ne!(
            canonical.layout.sequence.participant_spacing,
            compact.layout.sequence.participant_spacing
        );
        assert_eq!(
            canonical.layout.sequence.message_spacing,
            compact.layout.sequence.message_spacing
        );
        assert_eq!(
            canonical.layout.sequence.participant_label_wrap_width,
            compact.layout.sequence.participant_label_wrap_width
        );
        assert_eq!(
            canonical.layout.sequence.message_label_left_margin,
            compact.layout.sequence.message_label_left_margin
        );
        assert_eq!(
            canonical.layout.sequence.message_label_overflow_buffer,
            compact.layout.sequence.message_label_overflow_buffer
        );
        assert_eq!(
            canonical.layout.sequence.self_message_width,
            compact.layout.sequence.self_message_width
        );
        assert_eq!(
            canonical.layout.sequence.note_side_gutter,
            compact.layout.sequence.note_side_gutter
        );
        assert_eq!(
            canonical.layout.sequence.note_wrap_width,
            compact.layout.sequence.note_wrap_width
        );
        assert_eq!(
            canonical.layout.sequence.box_content_gutter,
            compact.layout.sequence.box_content_gutter
        );
        assert_eq!(
            canonical.layout.sequence.section_title_gutter,
            compact.layout.sequence.section_title_gutter
        );
        assert_eq!(
            canonical.layout.sequence.section_title_wrap_width,
            compact.layout.sequence.section_title_wrap_width
        );
        assert_eq!(
            canonical.layout.sequence.control_participant_gutter,
            compact.layout.sequence.control_participant_gutter
        );
        assert_eq!(
            canonical.layout.sequence.control_content_gutter,
            compact.layout.sequence.control_content_gutter
        );
        assert_eq!(
            canonical.layout.sequence.control_nested_gutter,
            compact.layout.sequence.control_nested_gutter
        );
        assert_eq!(
            canonical.layout.sequence.control_depth_gutter,
            compact.layout.sequence.control_depth_gutter
        );
        assert_eq!(
            canonical.layout.sequence.title_bottom_spacing,
            compact.layout.sequence.title_bottom_spacing
        );
        assert_eq!(canonical.layout.state, compact.layout.state);
        assert_eq!(canonical.layout.xychart, compact.layout.xychart);
    }

    #[test]
    fn explicit_sequence_spacing_override_wins_over_compact_profile() {
        let policies = AsciiRenderOptions::unicode()
            .with_layout_profile(AsciiLayoutProfile::Compact)
            .with_sequence_participant_spacing(7)
            .resolve_policies();

        assert_eq!(policies.layout.sequence.participant_spacing, 7);
    }

    #[test]
    fn explicit_horizontal_spacing_wins_over_compact() {
        for spacing in [0, 1, 5, 7] {
            let resolved = AsciiRenderOptions::unicode()
                .with_layout_profile(AsciiLayoutProfile::Compact)
                .with_graph_padding_x(spacing)
                .resolve_policies();
            assert_eq!(resolved.layout.flowchart.rank_gap_x, spacing);
        }
        let mut direct =
            AsciiRenderOptions::unicode().with_layout_profile(AsciiLayoutProfile::Compact);
        direct.graph_padding_x = 7;
        assert_eq!(direct.resolve_policies().layout.flowchart.rank_gap_x, 7);
    }

    #[test]
    fn resolved_policy_carries_one_structural_charset_to_every_family() {
        let policies = AsciiRenderOptions::unicode()
            .with_terminal_width_profile(TerminalWidthProfile::Cjk)
            .resolve_policies();

        assert_eq!(
            policies.layout.flowchart.structural_charset,
            AsciiCharset::Ascii
        );
        assert_eq!(
            policies.layout.sequence.structural_charset,
            AsciiCharset::Ascii
        );
        assert_eq!(
            policies.layout.state.structural_charset,
            AsciiCharset::Ascii
        );
        assert_eq!(
            policies.layout.xychart.structural_charset,
            AsciiCharset::Ascii
        );
        assert_eq!(
            policies.output.terminal_width_profile,
            TerminalWidthProfile::Cjk
        );
        assert_eq!(policies.output.encoding, AsciiOutputEncoding::Plain);
    }

    #[test]
    fn direct_field_overrides_for_wrap_width_and_sequence_spacing_survive_compact_profile() {
        let mut options =
            AsciiRenderOptions::unicode().with_layout_profile(AsciiLayoutProfile::Compact);
        options.flowchart_node_label_wrap_width = 30;
        options.sequence_participant_spacing = 7;

        let policies = options.resolve_policies();
        assert_eq!(policies.layout.flowchart.node_label_wrap_width, 30);
        assert_eq!(policies.layout.sequence.participant_spacing, 7);

        let default_compact =
            AsciiRenderOptions::unicode().with_layout_profile(AsciiLayoutProfile::Compact);
        assert_eq!(
            default_compact.flowchart_layout().node_label_wrap_width,
            COMPACT_FLOWCHART_WRAP_WIDTH
        );
        assert_eq!(
            default_compact.sequence_layout().participant_spacing,
            COMPACT_SEQUENCE_PARTICIPANT_SPACING
        );
    }

    #[test]
    fn from_str_preserves_wire_aliases_for_all_ascii_enums() {
        assert_eq!("ascii".parse::<AsciiCharset>(), Ok(AsciiCharset::Ascii));
        assert_eq!("unicode".parse::<AsciiCharset>(), Ok(AsciiCharset::Unicode));
        assert_eq!(
            "cjk".parse::<TerminalWidthProfile>(),
            Ok(TerminalWidthProfile::Cjk)
        );
        assert_eq!(
            "left-right".parse::<AsciiDirection>(),
            Ok(AsciiDirection::LeftRight)
        );
        assert_eq!("tb".parse::<AsciiDirection>(), Ok(AsciiDirection::TopDown));
        assert_eq!("none".parse::<AsciiColorMode>(), Ok(AsciiColorMode::Plain));
        assert_eq!(
            "true_color".parse::<AsciiColorMode>(),
            Ok(AsciiColorMode::TrueColor)
        );
        assert_eq!(
            "compact".parse::<AsciiLayoutProfile>(),
            Ok(AsciiLayoutProfile::Compact)
        );
        assert_eq!(
            "adaptive".parse::<AsciiGraphPresentation>(),
            Ok(AsciiGraphPresentation::Adaptive)
        );
        assert_eq!(
            "fixed".parse::<AsciiGraphRoutingSpace>(),
            Ok(AsciiGraphRoutingSpace::Fixed)
        );
        assert_eq!(
            "fallback".parse::<crate::OverflowPolicy>(),
            Ok(crate::OverflowPolicy::Fallback)
        );
        assert!("bogus".parse::<AsciiColorMode>().is_err());
    }
}
