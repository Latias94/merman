//! Shared graph backend identities and capability errors.

use crate::{Error, RenderCapability, Result};
use merman_model::runtime::OperationContext;

/// Provider availability at the calling facade, which can be narrower than the family build.
#[derive(Clone, Copy)]
pub struct RootlessLayoutProviders<'a> {
    pub dagre: bool,
    pub elk: bool,
    pub allow_dagre_retry: bool,
    pub operation_context: Option<&'a OperationContext>,
}

impl RootlessLayoutProviders<'_> {
    pub const fn can_retry_dagre(self) -> bool {
        self.dagre && self.allow_dagre_retry
    }
}

#[cfg(feature = "layout-elk")]
pub fn elk_operation_seed(
    context: Option<&OperationContext>,
) -> merman_layout_elk::ElkOperationSeed {
    let seed = context.map_or(std::num::NonZeroU64::MIN, |context| {
        context.derive_nonzero_u64("render.root", 0)
    });
    merman_layout_elk::ElkOperationSeed::from_operation_seed(seed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphLayoutBackend {
    Native,
    Dagre,
    Elk(ElkRootAlgorithm),
    Grid,
    Layered,
    CoseBilkent,
    Shoal,
    Swimlane,
    TidyTree,
}

impl GraphLayoutBackend {
    #[cfg(feature = "benchmark-stages")]
    pub const fn benchmark_id(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Dagre => "dagre",
            Self::Elk(algorithm) => match algorithm {
                ElkRootAlgorithm::Layered => "elk",
                ElkRootAlgorithm::Stress => "elk.stress",
                ElkRootAlgorithm::Force => "elk.force",
                ElkRootAlgorithm::MrTree => "elk.mrtree",
                ElkRootAlgorithm::SporeOverlap => "elk.sporeOverlap",
                ElkRootAlgorithm::Box => "elk.box",
                ElkRootAlgorithm::Rectpacking => "elk.rectpacking",
            },
            Self::CoseBilkent => "cytoscape",
            Self::Grid => "grid",
            Self::Layered => "layered",
            Self::Shoal => "shoal",
            Self::Swimlane => "swimlane",
            Self::TidyTree => "tidy-tree",
        }
    }

    pub const fn required_capability(self) -> Option<RenderCapability> {
        match self {
            Self::Native | Self::Swimlane | Self::TidyTree => None,
            Self::Dagre => Some(RenderCapability::LayoutDagre),
            Self::Elk(_) => Some(RenderCapability::LayoutElk),
            Self::Grid => Some(RenderCapability::LayoutGrid),
            Self::Layered => Some(RenderCapability::LayoutLayered),
            Self::CoseBilkent => Some(RenderCapability::LayoutCytoscape),
            Self::Shoal => Some(RenderCapability::LayoutShoal),
        }
    }

    /// The selected CoSE loader requires Mindmap's root node.
    pub fn validate_rootless_graph(self) -> Result<()> {
        if self == Self::CoseBilkent {
            return Err(Error::InvalidModel {
                message: "Root node is required for the cose-bilkent layout".to_owned(),
            });
        }
        Ok(())
    }

    pub fn unavailable_for(self, diagram_type: &str) -> Error {
        if let Some(capability) = self.required_capability() {
            Error::MissingCapability {
                capability,
                diagram_type: diagram_type.to_owned(),
            }
        } else {
            Error::InvalidModel {
                message: format!("no {self:?} layout adapter for {diagram_type}"),
            }
        }
    }
}

/// The ELK root loaders registered by Mermaid 12. Containers have their own allowlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElkRootAlgorithm {
    Layered,
    Stress,
    Force,
    MrTree,
    SporeOverlap,
    Box,
    Rectpacking,
}

impl ElkRootAlgorithm {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "elk" | "elk.layered" => Self::Layered,
            "elk.stress" => Self::Stress,
            "elk.force" => Self::Force,
            "elk.mrtree" => Self::MrTree,
            "elk.sporeOverlap" => Self::SporeOverlap,
            "elk.box" => Self::Box,
            "elk.rectpacking" => Self::Rectpacking,
            _ => return None,
        })
    }

    #[cfg(feature = "layout-elk")]
    pub fn algorithm(self) -> merman_layout_elk::Algorithm {
        use merman_layout_elk::Algorithm;
        match self {
            Self::Layered => Algorithm::Layered,
            Self::Stress => Algorithm::Stress,
            Self::Force => Algorithm::Force,
            Self::MrTree => Algorithm::MrTree,
            Self::SporeOverlap => Algorithm::SporeOverlap,
            Self::Box => Algorithm::Box,
            Self::Rectpacking => Algorithm::Rectpacking,
        }
    }
}
