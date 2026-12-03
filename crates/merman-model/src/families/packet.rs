//! Canonical Packet data and declared full-output facts.

use crate::{
    OperationControl, OperationLedgerError, OperationPhase, OperationResourceDomain,
    OperationResourceLimitExceeded, OperationResourceProvenance,
};

pub const DEFAULT_PACKET_BITS_PER_ROW: f64 = 32.0;
pub const MAX_PACKET_EXPANDED_LABEL_BYTES: usize = 16 * 1024 * 1024;
pub const PACKET_EXPANDED_LABEL_BYTES_LIMIT_ID: &str = "max_packet_expanded_label_bytes";

/// Checks the cumulative UTF-8 byte cost before materializing owned Packet labels.
pub fn checked_packet_label_bytes(
    consumed: usize,
    label_bytes: usize,
    copies: usize,
    phase: OperationPhase,
    control: &OperationControl,
) -> Result<usize, OperationLedgerError> {
    let requested = label_bytes.checked_mul(copies);
    let total = requested.and_then(|requested| consumed.checked_add(requested));
    if let Some(total) = total.filter(|&total| total <= MAX_PACKET_EXPANDED_LABEL_BYTES) {
        return Ok(total);
    }

    control.terminal_checkpoint_at(phase)?;
    let (domain, resource_phase) = if phase == OperationPhase::Layout {
        (OperationResourceDomain::Render, "layout")
    } else {
        (OperationResourceDomain::Input, "layout_model")
    };
    let id = PACKET_EXPANDED_LABEL_BYTES_LIMIT_ID;
    let limit = MAX_PACKET_EXPANDED_LABEL_BYTES as u64;
    let provenance = OperationResourceProvenance::new(domain, None, []);
    match (requested, total) {
        (Some(requested), Some(_)) => Err(control.terminate_resource_limit(
            OperationResourceLimitExceeded {
                id,
                phase,
                resource_phase,
                limit,
                consumed: consumed as u64,
                requested: requested as u64,
                provenance,
            },
        )),
        _ => Err(control.terminate_resource_overflow(
            id,
            phase,
            resource_phase,
            (label_bytes as u64)
                .saturating_mul(copies as u64)
                .saturating_add(consumed as u64),
            limit,
            provenance,
        )),
    }
}

#[cfg(test)]
mod label_budget_tests {
    use super::*;

    #[test]
    fn packet_label_accounting_distinguishes_arithmetic_overflow_from_ceiling() {
        assert_eq!(
            checked_packet_label_bytes(
                1,
                MAX_PACKET_EXPANDED_LABEL_BYTES - 1,
                1,
                OperationPhase::Parse,
                &OperationControl::new(),
            ),
            Ok(MAX_PACKET_EXPANDED_LABEL_BYTES),
        );
        for (consumed, copies) in [(0, 2), (1, 1)] {
            let control = OperationControl::new();
            let error = checked_packet_label_bytes(
                consumed,
                usize::MAX,
                copies,
                OperationPhase::Parse,
                &control,
            )
            .unwrap_err();
            assert!(
                matches!(error, OperationLedgerError::ArithmeticOverflow { id: PACKET_EXPANDED_LABEL_BYTES_LIMIT_ID, maximum, .. }
                if maximum == MAX_PACKET_EXPANDED_LABEL_BYTES as u64)
            );
            control.cancel();
            assert_eq!(
                control.terminal_checkpoint_at(OperationPhase::Layout),
                Err(error)
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("packet.bitsPerRow must be a finite number greater than or equal to 1; received {value}")]
pub struct PacketBitsPerRowError {
    pub value: f64,
}

/// Validates the shared Packet row-width configuration before either semantic construction or
/// layout consumes it. Mermaid's configuration schema accepts numbers, including fractions, with
/// a minimum of one. The width is never an allocation count.
pub fn validate_packet_bits_per_row(
    value: Option<f64>,
) -> std::result::Result<f64, PacketBitsPerRowError> {
    let value = value.unwrap_or(DEFAULT_PACKET_BITS_PER_ROW);
    if !value.is_finite() || value < 1.0 {
        return Err(PacketBitsPerRowError { value });
    }
    Ok(value)
}

/// Packet bit ranges grouped by the admitted row-width configuration.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct PacketDiagramModel {
    pub title: Option<String>,
    #[serde(rename = "accTitle")]
    pub acc_title: Option<String>,
    #[serde(rename = "accDescr")]
    pub acc_descr: Option<String>,
    pub packet: Vec<Vec<PacketBlock>>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PacketBlock {
    /// JavaScript Number values after grammar conversion and row splitting.
    #[serde(with = "crate::number::serde_number")]
    pub start: f64,
    #[serde(with = "crate::number::serde_number")]
    pub end: f64,
    /// Retained DB width; upstream split widths need not equal `end - start + 1`.
    #[serde(with = "crate::number::serde_number")]
    pub bits: f64,
    pub label: String,
}

/// Declared compatibility output shape retained independently of JSON projection.
///
/// Full source construction distinguishes empty input from a header-only model. Manual output
/// defaults to `Model`; this declaration does not authenticate source admission.
#[cfg(feature = "presentation-data")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PacketOutputData {
    Empty,
    #[default]
    Model,
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    #[test]
    fn canonical_wire_stays_flat_and_requires_packet_rows() {
        let expected = serde_json::json!({"title": "Retained", "accTitle": null, "accDescr": null, "packet": []});
        let model: PacketDiagramModel = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(serde_json::to_value(&model).unwrap(), expected);
        assert!(
            serde_json::from_value::<PacketDiagramModel>(serde_json::json!({"title": "Retained"}))
                .is_err()
        );
        let roundtrip: PacketDiagramModel = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(serde_json::to_value(roundtrip).unwrap(), expected);
    }
}

#[cfg(feature = "compat-json")]
pub mod compat;
