use super::Components;
use crate::graph_layout::ir::{Endpoint, MeasuredGraph};
use crate::layout_work::OperationLayoutWorkControl;
use crate::{Error, Result};

impl Components {
    pub(in crate::graph_layout::placement) fn new<'id>(
        graph: &MeasuredGraph,
        ids: impl ExactSizeIterator<Item = &'id str>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        let count = ids.len();
        work.charge_adapter(work.checked_mul(count, 5)?)?;
        let mut identities = Vec::with_capacity(count);
        for id in ids {
            work.charge_adapter(id.len())?;
            // Fixed FNV-1a over UTF-8 bytes, independent of process and Rust hash seeds.
            identities.push(id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
            }));
        }
        let mut owners: Vec<_> = (0..count).collect();
        let mut sizes = vec![1usize; count];
        let mut incident = vec![0u64; count];
        let mut components = identities.clone();
        let endpoint = |endpoint| match endpoint {
            Endpoint::Node(node) if (node as usize) < count => Ok(node as usize),
            _ => Err(Error::InvalidModel {
                message: "Invalid flat Shoal frame endpoint".into(),
            }),
        };
        for edge in &graph.edges {
            work.charge_adapter(1)?;
            let from = endpoint(edge.source)?;
            let to = endpoint(edge.target)?;
            // Addition retains multiplicity and is invariant to declaration order.
            incident[from] =
                incident[from].wrapping_add(mix(identities[to] ^ 0x868d_c31d_c2e9_79ce));
            incident[to] = incident[to].wrapping_add(mix(identities[from] ^ 0x4948_2e0f_3e33_4ea1));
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
