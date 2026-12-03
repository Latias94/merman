//! Layered graph configuration before processor assembly.
//!
//! Source references:
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/GraphConfigurator.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/options/Spacings.java

use crate::graph::{GraphProperties, LGraph};
use crate::options::{EdgeRouting, ElkDirection, LayeredOptions};
use crate::random::{JavaRandom, RandomSeedError};

const MIN_EDGE_SPACING: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayeredSpacings {
    pub edge_edge: f64,
}

impl Default for LayeredSpacings {
    fn default() -> Self {
        Self {
            edge_edge: MIN_EDGE_SPACING,
        }
    }
}

/// Configure graph properties before assembling processors.
///
/// This mirrors the non-mutating Rust subset of `GraphConfigurator.configureGraphProperties(...)`:
/// keep discovered graph properties synchronized with options, normalize undefined direction, enforce
/// minimum edge-edge spacing, and set the default straight-edge preference based on edge routing.
pub fn configure_graph_properties(graph: &mut LGraph) -> Result<(), RandomSeedError> {
    graph.try_for_each_graph_mut(|graph| {
        configure_options(&graph.graph_properties, &mut graph.options);
        graph.random = JavaRandom::new(graph.resolve_random_seed_for_configuration()?);
        Ok(())
    })
}

pub fn configured_options(graph: &LGraph) -> LayeredOptions {
    let mut options = graph.options.clone();
    configure_options(&graph.graph_properties, &mut options);
    options
}

fn configure_options(properties: &GraphProperties, options: &mut LayeredOptions) {
    properties.apply_to_options(options);
    if options.direction == ElkDirection::Undefined {
        options.direction = ElkDirection::Right;
    }
    if options.spacing.edge_edge < MIN_EDGE_SPACING {
        options.spacing.edge_edge = MIN_EDGE_SPACING;
    }
    if options.node_placement_favor_straight_edges.is_none() {
        options.node_placement_favor_straight_edges =
            Some(options.edge_routing == EdgeRouting::Orthogonal);
    }
}

/// Checks the same root-first seed order as configuration, without consuming an invocation.
pub(crate) fn validate_configuration_seeds(root: &LGraph) -> Result<(), RandomSeedError> {
    let mut pending = Vec::new();
    let mut current = Some(root);
    while let Some(graph) = current {
        graph.configuration_seed()?;
        pending.extend(
            graph
                .layerless_nodes
                .iter()
                .rev()
                .filter_map(|node| node.nested_graph.as_deref()),
        );
        current = pending.pop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LGraph;

    #[test]
    fn raw_graph_with_upstream_zero_fails_closed_at_the_configurator_boundary() {
        let options = LayeredOptions {
            random_seed: 0,
            ..Default::default()
        };
        let mut graph = LGraph::new("root", options);

        assert_eq!(
            configure_graph_properties(&mut graph),
            Err(RandomSeedError::Unresolved {
                graph_path: "root".to_string(),
            })
        );
    }
}
