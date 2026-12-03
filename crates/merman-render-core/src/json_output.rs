use std::io::{self, Write};

use merman_model::OperationPhase;

use crate::Result;
use crate::resources::{OperationWorkError, OperationWorkMeter, ResourceLimitId};

const PREFLIGHT_WINDOW_BYTES: usize = 4096;

/// Serializes under the layout JSON byte ceiling before committing to a caller's writer.
pub fn write_bounded_layout_json(
    mut writer: impl Write,
    meter: &OperationWorkMeter,
    serialize: impl FnOnce(&mut LayoutJsonBuffer<'_>) -> Result<()>,
) -> Result<()> {
    let bytes = buffer_layout_json(meter, serialize)?;
    writer.write_all(&bytes).map_err(serde_json::Error::io)?;
    Ok(())
}

pub(crate) fn buffer_layout_json(
    meter: &OperationWorkMeter,
    serialize: impl FnOnce(&mut LayoutJsonBuffer<'_>) -> Result<()>,
) -> Result<Vec<u8>> {
    buffer_layout_json_with_capacity(meter, 0, serialize)
}

pub(crate) fn buffer_layout_json_with_capacity(
    meter: &OperationWorkMeter,
    capacity: usize,
    serialize: impl FnOnce(&mut LayoutJsonBuffer<'_>) -> Result<()>,
) -> Result<Vec<u8>> {
    meter.checkpoint(OperationPhase::Emit)?;
    let max_bytes = meter
        .policy()
        .value(ResourceLimitId::MaxLayoutJsonBytes)
        .unwrap_or(usize::MAX);
    let mut output = LayoutJsonBuffer {
        bytes: Vec::with_capacity(capacity.min(max_bytes).min(PREFLIGHT_WINDOW_BYTES)),
        meter,
        terminal: None,
        max_bytes,
        checked_through: 0,
        exact_checkpoints: meter.control().has_scheduled_cancellation(),
    };
    let result = serialize(&mut output);
    if let Some(error) = output.terminal {
        return Err(error.into());
    }
    result?;
    meter.checkpoint(OperationPhase::Emit)?;
    Ok(output.bytes)
}

pub struct LayoutJsonBuffer<'a> {
    bytes: Vec<u8>,
    meter: &'a OperationWorkMeter,
    terminal: Option<OperationWorkError>,
    max_bytes: usize,
    checked_through: usize,
    exact_checkpoints: bool,
}

impl LayoutJsonBuffer<'_> {
    #[cold]
    fn preflight(&mut self, additional: usize) -> io::Result<()> {
        let current = self.bytes.len();
        if let Err(error) = self.meter.preflight_layout_json_bytes(current, additional) {
            self.terminal = Some(error);
            return Err(io::Error::other("JSON output terminated"));
        }
        self.checked_through = current
            .saturating_add(PREFLIGHT_WINDOW_BYTES)
            .min(self.max_bytes);
        Ok(())
    }
}

impl Write for LayoutJsonBuffer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.terminal.is_some() {
            return Err(io::Error::other("JSON output terminated"));
        }
        if self.meter.control().is_cancelled() {
            self.preflight(0)?;
        }
        for chunk in bytes.chunks(1024) {
            if self.exact_checkpoints
                || chunk.len() > self.checked_through.saturating_sub(self.bytes.len())
            {
                self.preflight(chunk.len())?;
            }
            self.bytes.extend_from_slice(chunk);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::RenderResourcePolicy;

    #[test]
    fn byte_window_reports_the_original_failing_chunk_and_replays_it() {
        let meter = OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutJsonBytes, 5000)
                .unwrap(),
        );
        let mut committed = Vec::new();
        let result = write_bounded_layout_json(&mut committed, &meter, |out| {
            out.write_all(&[0; 4900]).unwrap();
            assert!(out.write_all(&[0; 1500]).is_err());
            meter.control().cancel();
            assert!(out.write_all(b"again").is_err());
            Ok(())
        });
        let Err(crate::Error::ResourceLimitExceeded(error)) = result else {
            panic!("expected the layout JSON ceiling");
        };
        assert_eq!(error.limit, ResourceLimitId::MaxLayoutJsonBytes.as_str());
        assert_eq!(error.actual, 5924);
        assert_eq!(error.max, 5000);
        assert!(committed.is_empty());
    }

    #[test]
    fn cancellation_precedes_an_overflow_at_the_window_boundary() {
        let meter = OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutJsonBytes, 5000)
                .unwrap(),
        );
        let mut committed = Vec::new();
        let result = write_bounded_layout_json(&mut committed, &meter, |out| {
            out.write_all(&[0; 4900]).unwrap();
            meter.control().cancel();
            assert!(out.write_all(&[0; 101]).is_err());
            Ok(())
        });
        assert!(matches!(result, Err(crate::Error::Cancelled(_))));
        assert!(committed.is_empty());
    }

    #[test]
    fn cancellation_within_byte_window_precedes_later_serialization_error() {
        let meter = OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutJsonBytes, 65_536)
                .unwrap(),
        );
        let mut committed = Vec::new();
        let result = write_bounded_layout_json(&mut committed, &meter, |out| {
            out.write_all(b"{\"a\":1").unwrap();
            meter.control().cancel();
            assert!(out.write_all(b",\"b\":2}").is_err());
            Err(crate::Error::InvalidModel {
                message: "serializer error after cancellation".to_owned(),
            })
        });
        assert!(matches!(result, Err(crate::Error::Cancelled(_))));
        assert!(committed.is_empty());
    }
}
