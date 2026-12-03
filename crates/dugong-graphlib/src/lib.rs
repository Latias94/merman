//! Graph container APIs used by `dugong`.
//!
//! Baseline: `@dagrejs/graphlib` (see `docs/adr/0044-dugong-parity-and-testing.md`).

mod graph;
#[cfg(feature = "json")]
pub mod json;

pub use graph::alg;
#[doc(hidden)]
pub use graph::{EdgeIx, EdgeName, NodeIx};
pub use graph::{EdgeKey, Graph, GraphError, GraphOptions, is_javascript_array_index};
