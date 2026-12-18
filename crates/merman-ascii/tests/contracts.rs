//! Consolidated integration test harness for cross-family ASCII contracts and safety invariants.

#[allow(dead_code)]
mod support;

#[path = "audit.rs"]
mod audit;

#[path = "audit_regressions.rs"]
mod audit_regressions;

#[path = "auto_layout.rs"]
mod auto_layout;

#[path = "candidate_admission.rs"]
mod candidate_admission;

#[path = "fixture_inventory.rs"]
mod fixture_inventory;

#[path = "operation_cancellation.rs"]
mod operation_cancellation;

#[path = "output_report.rs"]
mod output_report;

#[path = "terminal_text_safety.rs"]
mod terminal_text_safety;

#[path = "viewport_characterization.rs"]
mod viewport_characterization;
