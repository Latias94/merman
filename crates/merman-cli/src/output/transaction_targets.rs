use crate::error::CliError;
use crate::resources::CheckedBytes;
use merman::{OperationControl, OperationPhase};
use merman_fs_tx::engine::{TargetGeneration, TransactionError};
use merman_fs_tx::same_file;
use sha2::{Digest as _, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

const TARGET_CHUNK_BYTES: usize = 64 * 1024;

pub(crate) struct TargetObservation {
    pub(crate) generation: TargetGeneration,
    pub(crate) captured_bytes: Option<Vec<u8>>,
}

pub(crate) fn observe_target(
    path: &Path,
    generation: TargetGeneration,
    backup_bytes: &mut CheckedBytes,
    capture_limit: Option<usize>,
    control: &OperationControl,
    visit_chunk: impl FnMut(&[u8]),
) -> Result<TargetObservation, CliError> {
    checkpoint(control)?;
    let metadata = std::fs::symlink_metadata(path);
    checkpoint(control)?;
    let metadata = match metadata {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if generation.matches_identity(None) {
                return Ok(TargetObservation {
                    generation,
                    captured_bytes: None,
                });
            }
            return Err(changed(path, "managed target disappeared after preflight"));
        }
        Err(source) => return Err(io_error(path, "inspect managed target", source)),
    };
    if !metadata.file_type().is_file() {
        return Err(changed(
            path,
            "managed target is a symlink or non-regular file",
        ));
    }
    let length = metadata.len();
    backup_bytes.try_add(length)?;
    let captured_bytes = capture_limit
        .map(|limit| {
            let capacity = usize::try_from(length)
                .ok()
                .filter(|&length| length <= limit);
            capacity.map(Vec::with_capacity).ok_or_else(|| {
                changed(
                    path,
                    format!("managed target exceeds the {limit}-byte read limit"),
                )
            })
        })
        .transpose()?;
    checkpoint(control)?;

    let file = File::open(path).map_err(|source| io_error(path, "open managed target", source))?;
    let opened_metadata = file
        .metadata()
        .map_err(|source| io_error(path, "inspect opened managed target", source))?;
    let identity = file
        .try_clone()
        .and_then(same_file::Handle::from_file)
        .map_err(|source| io_error(path, "inspect opened managed target identity", source))?;
    checkpoint(control)?;
    if !opened_metadata.is_file() || opened_metadata.len() != length {
        return Err(changed(
            path,
            "managed target type or length changed at open",
        ));
    }
    if !generation.matches_identity(Some(&identity)) {
        return Err(changed(
            path,
            "managed target identity changed after preflight",
        ));
    }
    let (sha256, captured_bytes) =
        read_contents(file, path, length, captured_bytes, control, visit_chunk)?;

    let final_metadata = std::fs::symlink_metadata(path)
        .map_err(|source| io_error(path, "reinspect managed target after reading", source))?;
    if !final_metadata.file_type().is_file() || final_metadata.len() != length {
        return Err(changed(
            path,
            "managed target type or length changed while reading",
        ));
    }
    let final_identity = same_file::Handle::from_path(path)
        .map_err(|source| io_error(path, "reinspect managed target identity", source))?;
    checkpoint(control)?;
    if !generation.matches_identity(Some(&final_identity)) {
        return Err(changed(
            path,
            "managed target identity changed while reading",
        ));
    }
    Ok(TargetObservation {
        generation: generation.pin_content(length, sha256),
        captured_bytes,
    })
}

fn read_contents(
    mut reader: impl Read,
    path: &Path,
    mut remaining: u64,
    mut captured_bytes: Option<Vec<u8>>,
    control: &OperationControl,
    mut visit_chunk: impl FnMut(&[u8]),
) -> Result<([u8; 32], Option<Vec<u8>>), CliError> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; TARGET_CHUNK_BYTES];
    while remaining > 0 {
        let requested = remaining.min(buffer.len() as u64) as usize;
        let read = read_interruptible(
            &mut reader,
            &mut buffer[..requested],
            path,
            "read managed target",
            control,
        )?;
        if read == 0 {
            return Err(changed(path, "managed target became shorter while reading"));
        }
        let chunk = &buffer[..read];
        hasher.update(chunk);
        if let Some(captured_bytes) = captured_bytes.as_mut() {
            captured_bytes.extend_from_slice(chunk);
        }
        visit_chunk(chunk);
        remaining -= read as u64;
    }
    let extra = read_interruptible(
        &mut reader,
        &mut [0u8; 1],
        path,
        "probe managed target length",
        control,
    )?;
    if extra != 0 {
        return Err(changed(path, "managed target became longer while reading"));
    }
    Ok((hasher.finalize().into(), captured_bytes))
}

fn read_interruptible(
    reader: &mut impl Read,
    buffer: &mut [u8],
    path: &Path,
    operation: &'static str,
    control: &OperationControl,
) -> Result<usize, CliError> {
    loop {
        checkpoint(control)?;
        let result = reader.read(buffer);
        checkpoint(control)?;
        match result {
            Ok(read) => return Ok(read),
            Err(source) if source.kind() == io::ErrorKind::Interrupted => continue,
            Err(source) => return Err(io_error(path, operation, source)),
        }
    }
}

fn checkpoint(control: &OperationControl) -> Result<(), CliError> {
    crate::operation::checkpoint(control, OperationPhase::Emit)
}

fn changed(path: &Path, reason: impl Into<String>) -> CliError {
    TransactionError::InvalidState {
        evidence: path.to_path_buf(),
        reason: reason.into(),
    }
    .into()
}

fn io_error(path: &Path, operation: &'static str, source: io::Error) -> CliError {
    TransactionError::Operational {
        operation,
        path: path.to_path_buf(),
        source,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_observation_checks_cancellation_during_data_and_eof_probe() {
        for (length, cancel_on) in [(TARGET_CHUNK_BYTES * 2, 1), (3, 2)] {
            let bytes = vec![b'x'; length];
            let mut remaining = bytes.as_slice();
            let control = OperationControl::new();
            let mut reads = 0;
            let reader = TestReader(|buffer: &mut [u8]| {
                reads += 1;
                let count = remaining.read(buffer)?;
                if reads == cancel_on {
                    control.cancel();
                }
                Ok(count)
            });
            let error = read_contents(
                reader,
                Path::new("target.md"),
                length as u64,
                None,
                &control,
                |_| {},
            )
            .unwrap_err();
            assert!(matches!(
                error.as_cancelled(),
                Some(merman::OperationCancelled {
                    phase: OperationPhase::Emit,
                    reason: merman::CancelReason::Requested,
                })
            ));
            assert_eq!(reads, cancel_on);
        }
    }

    #[test]
    fn read_contents_retries_eintr_during_data_and_eof_probe() {
        let payload = b"flowchart LR\nA-->B\n";
        let mut cursor = 0usize;
        let mut step = 0usize;
        let control = OperationControl::new();
        let reader = TestReader(|buffer: &mut [u8]| {
            step += 1;
            match step {
                1 | 3 | 5 => Err(io::Error::from(io::ErrorKind::Interrupted)),
                2 => {
                    let count = 9.min(buffer.len());
                    buffer[..count].copy_from_slice(&payload[cursor..cursor + count]);
                    cursor += count;
                    Ok(count)
                }
                4 => {
                    let remaining = &payload[cursor..];
                    let count = remaining.len().min(buffer.len());
                    buffer[..count].copy_from_slice(&remaining[..count]);
                    cursor += count;
                    Ok(count)
                }
                6 => Ok(0),
                _ => panic!("unexpected extra read attempt {step}"),
            }
        });

        let mut visited = Vec::new();
        let (digest, captured) = read_contents(
            reader,
            Path::new("target.md"),
            payload.len() as u64,
            Some(Vec::new()),
            &control,
            |chunk| visited.extend_from_slice(chunk),
        )
        .expect("EINTR during read and EOF probe should retry cleanly");

        let expected_digest: [u8; 32] = Sha256::digest(payload).into();
        assert_eq!(digest, expected_digest);
        assert_eq!(captured.as_deref(), Some(payload.as_slice()));
        assert_eq!(visited, payload);
        assert_eq!(step, 6);
    }

    #[test]
    fn read_contents_detects_growth_after_eintr_on_eof_probe() {
        let payload = b"abc";
        let mut step = 0usize;
        let control = OperationControl::new();
        let reader = TestReader(|buffer: &mut [u8]| {
            step += 1;
            match step {
                1 => {
                    buffer[..payload.len()].copy_from_slice(payload);
                    Ok(payload.len())
                }
                2 => Err(io::Error::from(io::ErrorKind::Interrupted)),
                3 => {
                    buffer[0] = b'!';
                    Ok(1)
                }
                _ => panic!("unexpected extra read attempt {step}"),
            }
        });

        let err = read_contents(
            reader,
            Path::new("target.md"),
            payload.len() as u64,
            None,
            &control,
            |_| {},
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("became longer while reading"),
            "unexpected error: {err}"
        );
        assert_eq!(step, 3);
    }

    #[test]
    fn read_contents_honors_cancellation_triggered_during_eintr() {
        let control = OperationControl::new();
        let mut calls = 0usize;
        let reader = TestReader(|_buffer: &mut [u8]| {
            calls += 1;
            control.cancel();
            Err(io::Error::from(io::ErrorKind::Interrupted))
        });

        let err =
            read_contents(reader, Path::new("target.md"), 4, None, &control, |_| {}).unwrap_err();
        assert!(matches!(
            err.as_cancelled(),
            Some(merman::OperationCancelled {
                phase: OperationPhase::Emit,
                reason: merman::CancelReason::Requested,
            })
        ));
        assert_eq!(calls, 1);
    }

    struct TestReader<F>(F);

    impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for TestReader<F> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            (self.0)(buffer)
        }
    }
}
