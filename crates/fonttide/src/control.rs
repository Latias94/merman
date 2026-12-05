//! Cooperative checkpoints for discovery, querying, and admission.

use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Where work can be interrupted or checked against host policy.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Admission,
    Discovery,
    Query,
    Fallback,
    Load,
    Repackage,
}

/// Reason a checkpoint stopped an operation.
#[non_exhaustive]
#[derive(Debug)]
pub enum Abort {
    Cancelled,
    DeadlineExceeded,
    /// Owned host error, available for downcasting by the caller.
    Host(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for Abort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("font operation cancelled"),
            Self::DeadlineExceeded => f.write_str("font operation deadline exceeded"),
            Self::Host(error) => write!(f, "host stopped font operation: {error}"),
        }
    }
}

impl Error for Abort {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Host(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

/// A cooperative policy check. Native service calls may block between checkpoints.
pub trait Checkpoint {
    fn check(&self, stage: Stage) -> Result<(), Abort>;
}

/// Allows every checkpoint to proceed.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopCheckpoint;

impl Checkpoint for NoopCheckpoint {
    fn check(&self, _: Stage) -> Result<(), Abort> {
        Ok(())
    }
}

/// A clonable, thread-safe cancellation signal. All clones share the signal.
#[derive(Debug, Default, Clone)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl Checkpoint for CancellationToken {
    fn check(&self, _: Stage) -> Result<(), Abort> {
        if self.is_cancelled() {
            Err(Abort::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Adapts a closure to a checkpoint, for example to check a host clock or ledger.
#[derive(Debug, Clone, Copy)]
pub struct CheckpointFn<F>(F);

impl<F: Fn(Stage) -> Result<(), Abort>> CheckpointFn<F> {
    pub const fn new(check: F) -> Self {
        Self(check)
    }
}

impl<F: Fn(Stage) -> Result<(), Abort>> Checkpoint for CheckpointFn<F> {
    fn check(&self, stage: Stage) -> Result<(), Abort> {
        (self.0)(stage)
    }
}
