//! Consolidated integration test harness for relation and interaction ASCII diagram families.

#[allow(dead_code)]
mod support;

#[cfg(feature = "diagram-class")]
#[path = "class_model.rs"]
mod class_model;

#[cfg(feature = "diagram-er")]
#[path = "er_model.rs"]
mod er_model;

#[cfg(all(feature = "diagram-class", feature = "diagram-er"))]
#[path = "relation_density.rs"]
mod relation_density;

#[cfg(feature = "diagram-class")]
#[path = "relation_presentation.rs"]
mod relation_presentation;

#[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
#[path = "relation_reading_fallback.rs"]
mod relation_reading_fallback;

#[cfg(feature = "diagram-sequence")]
#[path = "sequence_model.rs"]
mod sequence_model;

#[cfg(feature = "diagram-zenuml")]
#[path = "zenuml_model.rs"]
mod zenuml_model;
