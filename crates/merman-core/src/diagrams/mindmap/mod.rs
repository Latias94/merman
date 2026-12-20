mod parse;
#[cfg(test)]
mod terminal;

#[cfg(all(test, feature = "compat-json"))]
mod tests;

pub(crate) use merman_model::families::mindmap::*;
#[cfg(feature = "compat-json")]
pub(crate) use parse::parse_mindmap;
#[cfg(all(feature = "compat-json", feature = "editor-facts"))]
pub(crate) use parse::parse_mindmap_json_and_editor_facts;
#[cfg(all(test, feature = "lean-presentation"))]
pub(crate) use parse::parse_mindmap_model_for_render;
#[cfg(feature = "lean-presentation")]
pub(crate) use parse::parse_mindmap_model_for_render_controlled;
pub(crate) use parse::parse_mindmap_semantic_model_controlled;
#[cfg(all(test, feature = "editor-facts"))]
pub(crate) use parse::{
    mindmap_syntax_construction_count, reset_mindmap_syntax_construction_count,
};
