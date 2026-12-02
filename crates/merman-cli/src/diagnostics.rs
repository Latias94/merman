use crate::error::CliError;
use crate::runtime::SharedWriter;
use serde::Serialize;
use std::io::{BufWriter, Write};

const JSON_STDOUT_BUFFER_BYTES: usize = 32 * 1024;

#[derive(Clone)]
pub(crate) struct DiagnosticSink {
    quiet: bool,
    stderr: SharedWriter,
}

impl DiagnosticSink {
    pub(crate) fn new(quiet: bool, stderr: &SharedWriter) -> Self {
        Self {
            quiet,
            stderr: stderr.clone(),
        }
    }

    pub(crate) fn info(&self, message: impl std::fmt::Display) {
        if self.quiet {
            return;
        }
        self.stderr.with_writer(|stderr| {
            let _ = writeln!(stderr, "{message}");
        });
    }
}

pub(crate) fn write_json_stdout<T: Serialize>(
    value: &T,
    pretty: bool,
    stdout: &SharedWriter,
) -> Result<(), CliError> {
    stdout.with_writer(|writer| write_json_to(writer, value, pretty))
}

pub(crate) fn write_semantic_json_stdout(
    value: &merman::model::ManagedJson,
    pretty: bool,
    stdout: &SharedWriter,
) -> Result<(), CliError> {
    stdout.with_writer(|writer| write_semantic_json_to(writer, value, pretty))
}

fn write_semantic_json_to(
    writer: &mut dyn Write,
    value: &merman::model::ManagedJson,
    pretty: bool,
) -> Result<(), CliError> {
    let mut buffered = BufWriter::with_capacity(JSON_STDOUT_BUFFER_BYTES, writer);
    if pretty {
        value.write_json_pretty(&mut buffered)
    } else {
        value.write_json(&mut buffered)
    }
    .map_err(CliError::json_output)?;
    buffered
        .write_all(b"\n")
        .and_then(|()| buffered.flush())
        .map_err(|source| CliError::stream("stdout", source))
}

#[cfg(feature = "svg")]
pub(crate) fn write_layout_snapshot_stdout(
    value: &merman::render::SvgLayoutOutput,
    pretty: bool,
    stdout: &SharedWriter,
    resources: merman::svg::RenderResourcePolicy,
    control: &merman::OperationControl,
) -> Result<(), CliError> {
    stdout.with_writer(|writer| {
        value
            .write_json_controlled(&mut *writer, pretty, resources, control)
            .map_err(|error| match error {
                merman::RenderError::Svg(merman::svg::RenderError::Json(error))
                    if error.is_io() =>
                {
                    CliError::json_output(error)
                }
                error => error.into(),
            })?;
        writer
            .write_all(b"\n")
            .and_then(|()| writer.flush())
            .map_err(|source| CliError::stream("stdout", source))
    })
}

fn write_json_to(
    writer: &mut dyn Write,
    value: &impl Serialize,
    pretty: bool,
) -> Result<(), CliError> {
    let mut buffered = BufWriter::with_capacity(JSON_STDOUT_BUFFER_BYTES, writer);
    if pretty {
        serde_json::to_writer_pretty(&mut buffered, value).map_err(CliError::json_output)?;
    } else {
        serde_json::to_writer(&mut buffered, value).map_err(CliError::json_output)?;
    }
    buffered
        .write_all(b"\n")
        .and_then(|()| buffered.flush())
        .map_err(|source| CliError::stream("stdout", source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::ser::SerializeSeq;
    use std::cell::Cell;
    use std::io;

    #[test]
    fn quiet_sink_suppresses_messages() {
        let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let bytes = SharedWriter::new(TestBuffer(std::sync::Arc::clone(&written)));
        DiagnosticSink::new(true, &bytes).info("hidden");
        assert!(written.lock().unwrap().is_empty());
    }

    #[test]
    fn active_sink_writes_one_line() {
        let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let bytes = SharedWriter::new(TestBuffer(std::sync::Arc::clone(&written)));
        DiagnosticSink::new(false, &bytes).info("visible");
        assert_eq!(*written.lock().unwrap(), b"visible\n");
    }

    #[test]
    fn json_serialization_stops_when_the_destination_closes() {
        struct Probe<'a>(&'a Cell<usize>);

        impl Serialize for Probe<'_> {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                let mut sequence = serializer.serialize_seq(Some(100_000))?;
                for value in 0..100_000_u32 {
                    self.0.set(self.0.get() + 1);
                    sequence.serialize_element(&value)?;
                }
                sequence.end()
            }
        }

        struct ClosedWriter {
            writes_left: usize,
        }

        impl Write for ClosedWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.writes_left == 0 {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"));
                }
                self.writes_left -= 1;
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let serialized = Cell::new(0);
        let error = write_json_to(
            &mut ClosedWriter { writes_left: 4 },
            &Probe(&serialized),
            false,
        )
        .unwrap_err();

        assert!(error.is_broken_stdout_pipe());
        assert!(
            serialized.get() < 100_000,
            "serialization must stop instead of materializing a complete second string"
        );
    }

    struct TestBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for TestBuffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}
