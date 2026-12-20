use crate::BindingEngine;
use std::fmt;
use std::sync::{Arc, Mutex};

/// Admission mode selected when a reusable binding engine is constructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingEngineAdmissionMode {
    /// Operations may run concurrently because no foreign callback is reachable.
    Concurrent,
    /// Operations are serialized because they may synchronously invoke a foreign callback.
    HostCallback,
}

/// A nonblocking failure from reusable-engine operation or close admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingEngineAdmissionError {
    Busy,
    ReentrantCall,
    Closed,
    InvalidCallbackState,
    CounterExhausted,
}

impl fmt::Display for BindingEngineAdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Busy => "the reusable engine is busy",
            Self::ReentrantCall => "the reusable engine cannot be re-entered from its callback",
            Self::Closed => "the reusable engine is closed",
            Self::InvalidCallbackState => {
                "a host callback must run inside its admitted callback-enabled operation"
            }
            Self::CounterExhausted => "the reusable engine operation counter is exhausted",
        })
    }
}

impl std::error::Error for BindingEngineAdmissionError {}

impl From<BindingEngineAdmissionError> for crate::BindingError {
    fn from(error: BindingEngineAdmissionError) -> Self {
        match error {
            BindingEngineAdmissionError::Busy => crate::BindingError::busy(error.to_string()),
            BindingEngineAdmissionError::ReentrantCall => {
                crate::BindingError::reentrant_call(error.to_string())
            }
            BindingEngineAdmissionError::Closed => {
                crate::BindingError::new(crate::BindingStatus::InvalidArgument, error.to_string())
            }
            BindingEngineAdmissionError::InvalidCallbackState
            | BindingEngineAdmissionError::CounterExhausted => {
                crate::BindingError::new(crate::BindingStatus::InternalError, error.to_string())
            }
        }
    }
}

#[derive(Debug, Default)]
enum AdmissionPhase {
    #[default]
    Open,
    Closing,
    Closed,
}

#[derive(Debug, Default)]
struct AdmissionState {
    active_operations: usize,
    callback_active: bool,
    phase: AdmissionPhase,
}

/// Shared safe-Rust admission state for reusable binding engines.
///
/// Transport registries retain ownership of their tokens and foreign objects. This coordinator
/// only linearizes operation admission, synchronous callback entry, and nonblocking close.
#[derive(Debug)]
pub struct BindingEngineAdmission {
    mode: BindingEngineAdmissionMode,
    state: Mutex<AdmissionState>,
}

impl BindingEngineAdmission {
    #[doc(hidden)]
    #[must_use]
    pub fn for_host_callback(has_callback: bool) -> Arc<Self> {
        Self::new(if has_callback {
            BindingEngineAdmissionMode::HostCallback
        } else {
            BindingEngineAdmissionMode::Concurrent
        })
    }

    #[must_use]
    pub fn new(mode: BindingEngineAdmissionMode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            state: Mutex::new(AdmissionState::default()),
        })
    }

    pub fn enter_operation(
        self: &Arc<Self>,
    ) -> Result<BindingOperationAdmission, BindingEngineAdmissionError> {
        let mut state = self.lock_state();
        if !matches!(state.phase, AdmissionPhase::Open) {
            return Err(BindingEngineAdmissionError::Closed);
        }
        if state.callback_active {
            return Err(BindingEngineAdmissionError::ReentrantCall);
        }
        if self.mode == BindingEngineAdmissionMode::HostCallback && state.active_operations != 0 {
            return Err(BindingEngineAdmissionError::Busy);
        }
        state.active_operations = state
            .active_operations
            .checked_add(1)
            .ok_or(BindingEngineAdmissionError::CounterExhausted)?;
        drop(state);
        Ok(BindingOperationAdmission {
            admission: Arc::clone(self),
        })
    }

    pub fn enter_callback(
        self: &Arc<Self>,
    ) -> Result<BindingCallbackAdmission, BindingEngineAdmissionError> {
        let mut state = self.lock_state();
        if !matches!(state.phase, AdmissionPhase::Open) {
            return Err(BindingEngineAdmissionError::Closed);
        }
        if self.mode != BindingEngineAdmissionMode::HostCallback || state.active_operations != 1 {
            return Err(BindingEngineAdmissionError::InvalidCallbackState);
        }
        if state.callback_active {
            return Err(BindingEngineAdmissionError::ReentrantCall);
        }
        state.callback_active = true;
        drop(state);
        Ok(BindingCallbackAdmission {
            admission: Arc::clone(self),
        })
    }

    /// Attempts to retire the engine without waiting.
    ///
    /// Success is a quiescence barrier. An operation that obtained a transport-owned reference
    /// before this call but did not enter admission observes `Closed` afterwards.
    pub fn try_close(self: &Arc<Self>) -> Result<(), BindingEngineAdmissionError> {
        self.try_close_detaching(|| ())
    }

    /// Atomically detaches an owned service graph and destroys it after releasing admission.
    ///
    /// Active operations and callbacks fail immediately without changing state. Once one close has
    /// detached the graph, concurrent and destructor-reentrant closes observe `Closed` immediately.
    /// They never wait for foreign destructors, because a destructor may itself join or otherwise
    /// wait for a thread that is attempting the concurrent close.
    pub fn try_close_detaching<T>(
        self: &Arc<Self>,
        detach: impl FnOnce() -> T,
    ) -> Result<(), BindingEngineAdmissionError> {
        let completion = {
            let mut state = self.lock_state();
            if !matches!(state.phase, AdmissionPhase::Open) {
                return Err(BindingEngineAdmissionError::Closed);
            }
            if state.callback_active {
                return Err(BindingEngineAdmissionError::ReentrantCall);
            }
            if state.active_operations != 0 {
                return Err(BindingEngineAdmissionError::Busy);
            }
            state.phase = AdmissionPhase::Closing;
            CloseCompletion {
                admission: Arc::clone(self),
            }
        };

        // The state transition is the linearization point. Detach and destruction happen after
        // releasing the admission mutex so foreign destructors can never deadlock lifecycle
        // re-entry or a competing close.
        let detached = detach();
        drop(detached);
        drop(completion);
        Ok(())
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, AdmissionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

struct CloseCompletion {
    admission: Arc<BindingEngineAdmission>,
}

impl Drop for CloseCompletion {
    fn drop(&mut self) {
        {
            let mut state = self.admission.lock_state();
            debug_assert!(matches!(state.phase, AdmissionPhase::Closing));
            state.phase = AdmissionPhase::Closed;
        }
    }
}

#[derive(Debug)]
pub struct BindingOperationAdmission {
    admission: Arc<BindingEngineAdmission>,
}

impl Drop for BindingOperationAdmission {
    fn drop(&mut self) {
        let mut state = self.admission.lock_state();
        debug_assert!(
            !state.callback_active,
            "an operation cannot finish while its host callback is active"
        );
        debug_assert!(
            state.active_operations != 0,
            "an operation admission must increment the active count"
        );
        state.active_operations = state.active_operations.saturating_sub(1);
    }
}

#[derive(Debug)]
pub struct BindingCallbackAdmission {
    admission: Arc<BindingEngineAdmission>,
}

impl Drop for BindingCallbackAdmission {
    fn drop(&mut self) {
        let mut state = self.admission.lock_state();
        debug_assert!(
            state.callback_active,
            "a callback admission must mark the callback active"
        );
        state.callback_active = false;
    }
}

/// Owns the reusable engine for transports that destroy its services on close.
pub struct BindingEngineSlot {
    engine: Mutex<Option<Arc<BindingEngine>>>,
    admission: Arc<BindingEngineAdmission>,
}

impl BindingEngineSlot {
    pub fn new(engine: BindingEngine, admission: Arc<BindingEngineAdmission>) -> Self {
        Self {
            engine: Mutex::new(Some(Arc::new(engine))),
            admission,
        }
    }

    /// Runs an operation without holding either the admission or engine lock.
    pub fn with_operation<T>(
        &self,
        run: impl FnOnce(&BindingEngine) -> T,
    ) -> Result<T, BindingEngineAdmissionError> {
        let _operation = self.admission.enter_operation()?;
        let engine = self
            .lock_engine()
            .as_ref()
            .map(Arc::clone)
            .ok_or(BindingEngineAdmissionError::Closed)?;
        Ok(run(&engine))
    }

    /// On accepted close, retires the transport handle before releasing the engine and services.
    pub fn try_close(&self, retire: impl FnOnce()) -> Result<(), BindingEngineAdmissionError> {
        self.admission.try_close_detaching(|| {
            retire();
            self.lock_engine().take()
        })
    }

    fn lock_engine(&self) -> std::sync::MutexGuard<'_, Option<Arc<BindingEngine>>> {
        self.engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BlockingDrop {
        entered: Arc<std::sync::Barrier>,
        release: Arc<std::sync::Barrier>,
    }

    impl Drop for BlockingDrop {
        fn drop(&mut self) {
            self.entered.wait();
            self.release.wait();
        }
    }

    struct ReentrantDrop {
        admission: Arc<BindingEngineAdmission>,
        result: Arc<Mutex<Option<Result<(), BindingEngineAdmissionError>>>>,
    }

    impl Drop for ReentrantDrop {
        fn drop(&mut self) {
            let result = self.admission.try_close();
            *self
                .result
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result);
        }
    }

    struct CrossThreadReentrantDrop {
        admission: Arc<BindingEngineAdmission>,
        result: Arc<Mutex<Option<Result<(), BindingEngineAdmissionError>>>>,
    }

    impl Drop for CrossThreadReentrantDrop {
        fn drop(&mut self) {
            let admission = Arc::clone(&self.admission);
            let (started_sender, started_receiver) = std::sync::mpsc::channel();
            let (result_sender, result_receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                started_sender.send(()).expect("report close thread start");
                let _ = result_sender.send(admission.try_close());
            });
            started_receiver.recv().expect("close thread start");
            *self
                .result
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = result_receiver
                .recv_timeout(std::time::Duration::from_millis(250))
                .ok();
        }
    }

    #[test]
    fn callback_free_operations_are_concurrent_across_threads() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::Concurrent);
        let release = Arc::new(std::sync::Barrier::new(3));
        let (entered_sender, entered_receiver) = std::sync::mpsc::channel();
        let mut threads = Vec::new();

        for _ in 0..2 {
            let admission = Arc::clone(&admission);
            let release = Arc::clone(&release);
            let entered_sender = entered_sender.clone();
            threads.push(std::thread::spawn(move || {
                let operation = admission.enter_operation().expect("concurrent operation");
                entered_sender.send(()).expect("report operation admission");
                release.wait();
                drop(operation);
            }));
        }
        drop(entered_sender);
        entered_receiver.recv().expect("first operation admission");
        entered_receiver.recv().expect("second operation admission");
        assert_eq!(
            admission.try_close(),
            Err(BindingEngineAdmissionError::Busy)
        );

        release.wait();
        for thread in threads {
            thread.join().expect("operation thread");
        }
        admission.try_close().expect("quiescent close");
    }

    #[test]
    fn callback_enabled_competitor_returns_busy() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::HostCallback);
        let operation = admission.enter_operation().expect("first operation");

        assert!(matches!(
            admission.enter_operation(),
            Err(BindingEngineAdmissionError::Busy)
        ));

        drop(operation);
        admission.try_close().expect("quiescent close");
    }

    #[test]
    fn callback_reentry_and_close_are_reentrant_errors() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::HostCallback);
        let operation = admission.enter_operation().expect("operation");
        let callback = admission.enter_callback().expect("callback");

        assert!(matches!(
            admission.enter_operation(),
            Err(BindingEngineAdmissionError::ReentrantCall)
        ));
        assert_eq!(
            admission.try_close(),
            Err(BindingEngineAdmissionError::ReentrantCall)
        );

        drop(callback);
        assert_eq!(
            admission.try_close(),
            Err(BindingEngineAdmissionError::Busy)
        );
        drop(operation);
        admission.try_close().expect("quiescent close");
    }

    #[test]
    fn acquired_reference_cannot_enter_after_successful_close() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::Concurrent);
        let acquired_before_close = Arc::clone(&admission);

        admission.try_close().expect("quiescent close");

        assert!(matches!(
            acquired_before_close.enter_operation(),
            Err(BindingEngineAdmissionError::Closed)
        ));
    }

    #[test]
    fn engine_slot_retires_only_on_accepted_close_before_releasing_services() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::Concurrent);
        let slot = BindingEngineSlot::new(BindingEngine::new(b"{}").unwrap(), admission);

        slot.with_operation(|_| {
            assert_eq!(
                slot.try_close(|| panic!("busy close must not retire the handle")),
                Err(BindingEngineAdmissionError::Busy)
            );
        })
        .unwrap();
        slot.try_close(|| {
            assert!(slot.lock_engine().is_some());
            assert_eq!(
                slot.with_operation(|_| ()),
                Err(BindingEngineAdmissionError::Closed)
            );
        })
        .unwrap();
        assert!(slot.lock_engine().is_none());
        assert_eq!(
            slot.try_close(|| panic!("repeated close must not retire the handle")),
            Err(BindingEngineAdmissionError::Closed)
        );
    }

    #[test]
    fn concurrent_close_returns_closed_while_detached_state_is_destroyed() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::Concurrent);
        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let first_admission = Arc::clone(&admission);
        let first_entered = Arc::clone(&entered);
        let first_release = Arc::clone(&release);
        let first = std::thread::spawn(move || {
            first_admission.try_close_detaching(|| BlockingDrop {
                entered: first_entered,
                release: first_release,
            })
        });

        entered.wait();
        let second_admission = Arc::clone(&admission);
        let (done_sender, done_receiver) = std::sync::mpsc::channel();
        let second = std::thread::spawn(move || {
            done_sender
                .send(second_admission.try_close())
                .expect("report second close");
        });
        assert_eq!(
            done_receiver
                .recv_timeout(std::time::Duration::from_secs(1))
                .expect("a concurrent close must be nonblocking"),
            Err(BindingEngineAdmissionError::Closed)
        );

        release.wait();
        first.join().expect("first close thread").unwrap();
        second.join().expect("second close thread");
    }

    #[test]
    fn detached_state_may_reenter_close_on_the_destroying_thread() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::Concurrent);
        let result = Arc::new(Mutex::new(None));

        admission
            .try_close_detaching(|| ReentrantDrop {
                admission: Arc::clone(&admission),
                result: Arc::clone(&result),
            })
            .expect("outer close");

        assert_eq!(
            result
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take(),
            Some(Err(BindingEngineAdmissionError::Closed))
        );
    }

    #[test]
    fn detached_state_may_wait_for_a_cross_thread_close_without_deadlock() {
        let admission = BindingEngineAdmission::new(BindingEngineAdmissionMode::Concurrent);
        let result = Arc::new(Mutex::new(None));

        admission
            .try_close_detaching(|| CrossThreadReentrantDrop {
                admission: Arc::clone(&admission),
                result: Arc::clone(&result),
            })
            .expect("outer close");

        assert_eq!(
            result
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take(),
            Some(Err(BindingEngineAdmissionError::Closed))
        );
    }

    #[test]
    fn callback_entry_requires_one_callback_enabled_operation() {
        let concurrent = BindingEngineAdmission::new(BindingEngineAdmissionMode::Concurrent);
        let concurrent_operation = concurrent.enter_operation().expect("concurrent operation");
        assert!(matches!(
            concurrent.enter_callback(),
            Err(BindingEngineAdmissionError::InvalidCallbackState)
        ));
        drop(concurrent_operation);

        let callback = BindingEngineAdmission::new(BindingEngineAdmissionMode::HostCallback);
        assert!(matches!(
            callback.enter_callback(),
            Err(BindingEngineAdmissionError::InvalidCallbackState)
        ));
    }
}
