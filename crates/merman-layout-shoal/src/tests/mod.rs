#![allow(clippy::field_reassign_with_default)]

#[cfg(feature = "adaptive")]
mod adaptive_width;
#[cfg(feature = "compound")]
mod compound;
mod edge_label_placement;
mod layout;
mod packing;
