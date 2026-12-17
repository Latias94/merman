use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use merman_model::ManagedJson;
use std::io::{self, Write};

pub(crate) fn layout_allocation_error() -> AsciiError {
    AsciiError::AllocationFailed {
        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
    }
}

struct BoundedJsonWriter<'a> {
    bytes: Vec<u8>,
    resources: &'a ResourceContext,
    error: Option<AsciiError>,
}

impl Write for BoundedJsonWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let result = (|| -> Result<()> {
            self.resources.charge_layout_work(buf.len().max(1))?;
            let next_len = self.bytes.len().checked_add(buf.len()).ok_or_else(|| {
                self.resources
                    .overflow(AsciiResourceLimitId::MaxOutputBytes)
            })?;
            self.resources
                .check(AsciiResourceLimitId::MaxOutputBytes, next_len)?;
            self.bytes
                .try_reserve(buf.len())
                .map_err(|_| layout_allocation_error())?;
            self.bytes.extend_from_slice(buf);
            Ok(())
        })();
        match result {
            Ok(()) => Ok(buf.len()),
            Err(error) => {
                self.error = Some(error);
                Err(io::Error::other("bounded JSON write aborted"))
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn format_managed_json(
    value: &ManagedJson,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
    diagram_type: &'static str,
    unserializable_feature: &'static str,
) -> Result<String> {
    let control = execution.cloned_control();
    let mut writer = BoundedJsonWriter {
        bytes: Vec::new(),
        resources,
        error: None,
    };
    match value.write_json_controlled(&mut writer, &control) {
        Ok(Ok(())) => String::from_utf8(writer.bytes).map_err(|_| AsciiError::InvalidOption {
            field: "output",
            message: "invalid UTF-8 in JSON value",
        }),
        Ok(Err(_)) => Err(writer.error.unwrap_or(AsciiError::UnsupportedFeature {
            diagram_type,
            feature: unserializable_feature,
        })),
        Err(cancelled) => Err(AsciiError::Cancelled(cancelled)),
    }
}
