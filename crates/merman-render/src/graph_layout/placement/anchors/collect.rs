use super::Components;
use crate::graph_layout::ir::MeasuredGraph;
use crate::layout_work::OperationLayoutWorkControl;
use crate::{Error, Result};
use merman_layout_shoal::{Endpoint, RankConstraint};
use merman_render_core::graph_layout::shoal::project_endpoint;

impl Components {
    pub(in crate::graph_layout::placement) fn new<'id>(
        graph: &MeasuredGraph,
        rank_constraints: &[RankConstraint],
        ids: impl ExactSizeIterator<Item = &'id str>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        let count = ids.len();
        work.charge_adapter(work.checked_mul(count, 5)?)?;
        let mut identities = work.try_vec_with_capacity(count)?;
        for id in ids {
            work.charge_adapter(id.len())?;
            // Fixed FNV-1a over UTF-8 bytes, independent of process and Rust hash seeds.
            identities.push(id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
            }));
        }
        let mut owners = work.try_vec_with_capacity(count)?;
        owners.extend(0..count);
        let mut sizes = work.try_filled(count, 1usize)?;
        let mut incident = work.try_filled(count, 0u64)?;
        let mut components = work.try_copy_slice(&identities)?;
        let endpoint = |endpoint| match endpoint {
            Endpoint::Node(node) if (node.0 as usize) < count => Ok(node.0 as usize),
            _ => Err(Error::InvalidModel {
                message: "Invalid flat Shoal frame endpoint".into(),
            }),
        };
        let physical = graph.edges.iter().map(|edge| {
            (
                project_endpoint(edge.source),
                project_endpoint(edge.target),
                None,
            )
        });
        let rank_only = rank_constraints.iter().map(|constraint| {
            (
                constraint.source,
                constraint.target,
                Some(constraint.min_rank_span),
            )
        });
        for (source, target, span) in physical.chain(rank_only) {
            work.charge_adapter(1)?;
            let from = endpoint(source)?;
            let to = endpoint(target)?;
            let (outgoing, incoming) = match span {
                Some(_) if from == to => continue,
                Some(span) => {
                    let span = u64::from(span.max(1));
                    (0x33df_f461_b06a_c91b ^ span, 0x6837_0562_0481_4429 ^ span)
                }
                None => (0x868d_c31d_c2e9_79ce, 0x4948_2e0f_3e33_4ea1),
            };
            // Addition retains multiplicity and is invariant to declaration order.
            incident[from] = incident[from].wrapping_add(mix(identities[to] ^ outgoing));
            incident[to] = incident[to].wrapping_add(mix(identities[from] ^ incoming));
            let mut a = root(&mut owners, from);
            let mut b = root(&mut owners, to);
            if a != b {
                if sizes[a] < sizes[b] {
                    std::mem::swap(&mut a, &mut b);
                }
                owners[b] = a;
                sizes[a] += sizes[b];
                components[a] = components[a].min(components[b]);
            }
        }
        for node in 0..owners.len() {
            work.charge_adapter(1)?;
            owners[node] = root(&mut owners, node);
        }
        Ok(Self {
            owners,
            ids: components,
            incident,
        })
    }

    #[cfg(any(
        feature = "diagram-agentflow",
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-flowchart",
        feature = "diagram-requirement",
        feature = "diagram-state",
        feature = "diagram-swimlane",
        feature = "diagram-usecase"
    ))]
    pub(in crate::graph_layout::placement) fn signatures(&self) -> &[u64] {
        &self.incident
    }
}

fn root(owners: &mut [usize], mut node: usize) -> usize {
    while owners[node] != node {
        owners[node] = owners[owners[node]];
        node = owners[node];
    }
    node
}

fn mix(mut bits: u64) -> u64 {
    bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    bits ^ (bits >> 31)
}
