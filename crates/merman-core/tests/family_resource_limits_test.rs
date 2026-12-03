#![cfg(any(feature = "diagram-gantt", feature = "diagram-packet"))]

use merman_core::{Error, ParseOptions, SemanticParser};
use merman_model::{
    OperationControl, OperationLedgerError, OperationPhase, OperationResourceDomain,
    runtime::RuntimePolicy,
};

fn assert_limit(
    error: Error,
    id: &str,
    consumed: u64,
    requested: u64,
    limit: u64,
) -> OperationLedgerError {
    let Error::OperationResourceTerminal(terminal) = error else {
        panic!("expected typed resource limit, got {error:?}");
    };
    let OperationLedgerError::ResourceLimitExceeded(details) = &terminal else {
        panic!("expected resource ceiling, got {terminal:?}");
    };
    assert_eq!(details.id, id);
    assert_eq!(details.phase, OperationPhase::Parse);
    assert_eq!(details.provenance.domain, OperationResourceDomain::Input);
    assert_eq!(details.limit, limit);
    assert_eq!(details.consumed, consumed);
    assert_eq!(details.requested, requested);
    terminal
}

fn assert_parse_limit(text: &str, id: &str, consumed: u64, requested: u64, limit: u64) {
    let context = RuntimePolicy::deterministic().begin_operation().unwrap();
    let parser = SemanticParser::new();
    for options in [ParseOptions::strict(), ParseOptions::lenient()] {
        let control = OperationControl::new();
        let error = parser
            .parse_diagram_with_options_controlled_in_context_sync(
                text, options, &control, &context,
            )
            .unwrap()
            .unwrap_err();
        let terminal = assert_limit(error, id, consumed, requested, limit);
        control.cancel();
        assert_eq!(
            control.terminal_checkpoint_at(OperationPhase::Layout),
            Err(terminal)
        );
    }

    #[cfg(feature = "presentation")]
    {
        let control = OperationControl::new();
        let engine = merman_core::MermaidEngine::new();
        let error = engine
            .parse_diagram_for_render_model_controlled_sync(text, ParseOptions::lenient(), &control)
            .unwrap()
            .unwrap_err();
        let terminal = assert_limit(error, id, consumed, requested, limit);
        control.cancel();
        assert_eq!(
            control.terminal_checkpoint_at(OperationPhase::Layout),
            Err(terminal.clone())
        );
        let replay = engine
            .parse_diagram_for_render_model_controlled_sync("", ParseOptions::lenient(), &control)
            .unwrap()
            .unwrap_err();
        assert!(matches!(replay, Error::OperationResourceTerminal(error) if error == terminal));
    }
}

#[cfg(all(
    feature = "diagram-packet",
    feature = "compat-json",
    feature = "editor-facts"
))]
#[test]
fn packet_editor_facts_propagate_the_terminal_and_retain_syntax_recovery() {
    let engine = merman_core::MermaidEngine::new();
    let source = format!("packet\n0-319999: '{}'\n", "x".repeat(2_000));
    let error = engine
        .parse_editor_semantic_facts_with_type_sync("packet", &source)
        .unwrap_err();
    assert_limit(
        error,
        "max_packet_expanded_label_bytes",
        0,
        20_000_000,
        16 * 1024 * 1024,
    );
    let facts = engine
        .parse_editor_semantic_facts_with_type_sync("packet", "packet\n0: 'kept'\nbad syntax\n")
        .unwrap()
        .unwrap();
    assert!(!facts.diagnostics.is_empty());
    assert!(facts.symbols.iter().any(|symbol| symbol.name == "kept"));
}

#[cfg(feature = "diagram-packet")]
#[test]
fn packet_expanded_label_limit_survives_error_suppression() {
    let text = format!("packet\n0: 'first'\n1-319999: '{}'\n", "é".repeat(2_000));
    assert_parse_limit(
        &text,
        "max_packet_expanded_label_bytes",
        5,
        40_000_000,
        16 * 1024 * 1024,
    );

    let text = format!("packet\nbad syntax\n0-319999: '{}'\n", "é".repeat(2_000));
    assert_parse_limit(
        &text,
        "max_packet_expanded_label_bytes",
        0,
        40_000_000,
        16 * 1024 * 1024,
    );
}

#[cfg(feature = "diagram-gantt")]
#[test]
fn gantt_date_adjustment_limit_survives_error_suppression() {
    let text = "gantt\n    dateFormat YYYY-MM-DD\n    excludes 2000-01-02\n    Long task :long, 2000-01-01, 1000001d\n";
    assert_parse_limit(
        text,
        "max_gantt_date_adjustment_steps",
        1_000_000,
        1,
        1_000_000,
    );
}
