use std::io::{self, Write};

use merman_model::OperationPhase;

use crate::Result;
use crate::resources::{OperationWorkError, OperationWorkMeter};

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
    meter.checkpoint(OperationPhase::Emit)?;
    let mut output = LayoutJsonBuffer {
        bytes: Vec::new(),
        meter,
        terminal: None,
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
}

impl Write for LayoutJsonBuffer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for chunk in bytes.chunks(1024) {
            if let Err(error) = self
                .meter
                .preflight_layout_json_bytes(self.bytes.len(), chunk.len())
            {
                self.terminal = Some(error);
                return Err(io::Error::other("JSON output terminated"));
            }
            self.bytes.extend_from_slice(chunk);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
