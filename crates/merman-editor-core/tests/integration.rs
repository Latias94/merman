//! Consolidated integration test harness for `merman-editor-core`.

#[allow(dead_code)]
mod support;

#[path = "class_completion.rs"]
mod class_completion;

#[path = "code_actions.rs"]
mod code_actions;

#[path = "completion.rs"]
mod completion;

#[path = "diagnostics.rs"]
mod diagnostics;

#[path = "document_analysis.rs"]
mod document_analysis;

#[path = "parser_parity.rs"]
mod parser_parity;

#[path = "semantic_facts.rs"]
mod semantic_facts;

#[path = "structure.rs"]
mod structure;
