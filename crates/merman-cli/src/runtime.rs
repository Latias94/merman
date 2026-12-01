use std::io::{self, Read, Write};
#[cfg(any(feature = "svg", feature = "ascii"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const STDIN_READ_BUFFER_BYTES: usize = 64 * 1024;
const STDIN_CONTROL_POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Clone)]
pub(crate) struct SharedWriter {
    inner: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl SharedWriter {
    pub(crate) fn new(writer: impl Write + Send + 'static) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Box::new(writer))),
        }
    }

    pub(crate) fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        self.with_writer(|writer| writer.write_all(bytes))
    }

    pub(crate) fn with_writer<T>(&self, operation: impl FnOnce(&mut dyn Write) -> T) -> T {
        let mut writer = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        operation(writer.as_mut())
    }
}

/// Network acquisition service adapter (zero-sized no-op stub when `network-icons` is disabled).
pub(crate) struct NetworkService {
    #[cfg(feature = "network-icons")]
    inner: Box<dyn merman_icon_fetch::NetworkAcquirer>,
}

impl NetworkService {
    pub(crate) fn system() -> Self {
        Self {
            #[cfg(feature = "network-icons")]
            inner: Box::new(merman_icon_fetch::SystemNetworkAcquirer::default()),
        }
    }

    #[cfg(all(test, feature = "network-icons"))]
    pub(crate) fn custom(acquirer: Box<dyn merman_icon_fetch::NetworkAcquirer>) -> Self {
        Self { inner: acquirer }
    }
}

#[cfg(feature = "network-icons")]
impl std::ops::Deref for NetworkService {
    type Target = dyn merman_icon_fetch::NetworkAcquirer;

    fn deref(&self) -> &Self::Target {
        self.inner.as_ref()
    }
}

#[cfg(feature = "network-icons")]
impl std::ops::DerefMut for NetworkService {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.inner.as_mut()
    }
}

/// Output publication service adapter (zero-sized no-op stub when output features are disabled).
pub(crate) struct PublicationService {
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    inner: Box<dyn crate::output::PublicationBackend>,
}

impl PublicationService {
    pub(crate) fn system() -> Self {
        Self {
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            inner: Box::new(crate::output::SystemPublicationBackend),
        }
    }

    #[cfg(all(test, any(feature = "fixes", feature = "svg", feature = "ascii")))]
    pub(crate) fn custom(backend: Box<dyn crate::output::PublicationBackend>) -> Self {
        Self { inner: backend }
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    pub(crate) fn as_mut(&mut self) -> &mut dyn crate::output::PublicationBackend {
        self.inner.as_mut()
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
impl std::ops::Deref for PublicationService {
    type Target = dyn crate::output::PublicationBackend;

    fn deref(&self) -> &Self::Target {
        self.inner.as_ref()
    }
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
impl std::ops::DerefMut for PublicationService {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.inner.as_mut()
    }
}

/// Cooperative cancellation / deadline host adapter (zero-sized no-op stub without render features).
struct OperationService {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    host_operation: Option<crate::operation::HostOperation>,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    fallback_control: merman::OperationControl,
}

impl OperationService {
    fn new() -> Self {
        Self {
            #[cfg(any(feature = "svg", feature = "ascii"))]
            host_operation: None,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            fallback_control: merman::OperationControl::new(),
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn begin_for(
        &mut self,
        invocation: &crate::invocation::ResolvedInvocation,
    ) -> Result<bool, crate::error::CliError> {
        let operation = crate::operation::HostOperation::begin_for(invocation)?;
        let wants_interruptible_stdin = operation
            .as_ref()
            .is_some_and(|op| op.has_deadline() || cfg!(unix));
        self.host_operation = operation;
        Ok(wants_interruptible_stdin)
    }

    #[cfg(not(any(feature = "svg", feature = "ascii")))]
    fn begin_for(
        &mut self,
        _invocation: &crate::invocation::ResolvedInvocation,
    ) -> Result<bool, crate::error::CliError> {
        Ok(false)
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn control(&self) -> &merman::OperationControl {
        self.host_operation
            .as_ref()
            .map(crate::operation::HostOperation::control)
            .unwrap_or(&self.fallback_control)
    }

    fn finish(&mut self) {
        #[cfg(any(feature = "svg", feature = "ascii"))]
        {
            self.host_operation = None;
        }
    }
}

struct StdinInterruptHandle {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    flag: Option<Arc<AtomicBool>>,
}

impl StdinInterruptHandle {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn new_system() -> (Self, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        (
            Self {
                flag: Some(Arc::clone(&flag)),
            },
            flag,
        )
    }

    #[cfg(not(any(feature = "svg", feature = "ascii")))]
    fn new_system() -> (Self, ()) {
        (Self {}, ())
    }

    #[cfg(test)]
    fn none() -> Self {
        Self {
            #[cfg(any(feature = "svg", feature = "ascii"))]
            flag: None,
        }
    }

    fn set(
        &self,
        #[cfg_attr(not(any(feature = "svg", feature = "ascii")), allow(unused_variables))] enabled: bool,
    ) {
        #[cfg(any(feature = "svg", feature = "ascii"))]
        if let Some(flag) = &self.flag {
            flag.store(enabled, Ordering::Release);
        }
    }
}

/// Unified host runtime context consolidating standard I/O and feature-gated service adapters.
pub(crate) struct RunContext {
    pub(crate) stdin: Box<dyn Read + Send>,
    pub(crate) stdout: SharedWriter,
    pub(crate) stderr: SharedWriter,
    #[cfg_attr(
        not(any(feature = "svg", feature = "ascii")),
        allow(
            dead_code,
            reason = "Zero-sized stub when render features are disabled."
        )
    )]
    pub(crate) network: NetworkService,
    #[cfg_attr(
        not(any(feature = "fixes", feature = "svg", feature = "ascii")),
        allow(
            dead_code,
            reason = "Zero-sized stub when publication features are disabled."
        )
    )]
    pub(crate) publication: PublicationService,
    operation: OperationService,
    stdin_interruptible: StdinInterruptHandle,
}

impl RunContext {
    pub(crate) fn system() -> Self {
        let (stdin_interruptible, stdin_flag) = StdinInterruptHandle::new_system();
        Self {
            stdin: Box::new(InterruptibleStdin::new(stdin_flag)),
            stdout: SharedWriter::new(io::stdout()),
            stderr: SharedWriter::new(io::stderr()),
            network: NetworkService::system(),
            publication: PublicationService::system(),
            operation: OperationService::new(),
            stdin_interruptible,
        }
    }

    pub(crate) fn begin_operation(
        &mut self,
        invocation: &crate::invocation::ResolvedInvocation,
    ) -> Result<(), crate::error::CliError> {
        let interruptible = self.operation.begin_for(invocation)?;
        self.stdin_interruptible.set(interruptible);
        Ok(())
    }

    pub(crate) fn finish_operation(&mut self) {
        self.stdin_interruptible.set(false);
        self.operation.finish();
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(crate) fn operation_control(&self) -> &merman::OperationControl {
        self.operation.control()
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        stdin: Box<dyn Read + Send>,
        stdout: SharedWriter,
        stderr: SharedWriter,
    ) -> Self {
        Self {
            stdin,
            stdout,
            stderr,
            network: NetworkService::system(),
            publication: PublicationService::system(),
            operation: OperationService::new(),
            stdin_interruptible: StdinInterruptHandle::none(),
        }
    }

    #[cfg(all(test, any(feature = "fixes", feature = "svg", feature = "ascii")))]
    pub(crate) fn with_publication(
        mut self,
        publication: Box<dyn crate::output::PublicationBackend>,
    ) -> Self {
        self.publication = PublicationService::custom(publication);
        self
    }

    #[cfg(all(test, feature = "network-icons"))]
    pub(crate) fn with_network(
        mut self,
        network: Box<dyn merman_icon_fetch::NetworkAcquirer>,
    ) -> Self {
        self.network = NetworkService::custom(network);
        self
    }
}

/// Reads process stdin either directly (zero extra OS thread when no timeout or
/// cooperative interrupt pump is required) or via a lazy background pump that
/// recycles a 64 KiB read buffer so deadlines and cancellation remain responsive.
struct InterruptibleStdin {
    source: Option<io::Stdin>,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    interruptible: Arc<AtomicBool>,
    receiver: Option<Receiver<StdinEvent>>,
    recycle: Option<SyncSender<Vec<u8>>>,
    pending: Vec<u8>,
    pending_offset: usize,
    start_failed: bool,
}

impl InterruptibleStdin {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn new(interruptible: Arc<AtomicBool>) -> Self {
        Self {
            source: Some(io::stdin()),
            interruptible,
            receiver: None,
            recycle: None,
            pending: Vec::new(),
            pending_offset: 0,
            start_failed: false,
        }
    }

    #[cfg(not(any(feature = "svg", feature = "ascii")))]
    fn new(_interruptible: ()) -> Self {
        Self {
            source: Some(io::stdin()),
            receiver: None,
            recycle: None,
            pending: Vec::new(),
            pending_offset: 0,
            start_failed: false,
        }
    }

    fn wants_pump(&self) -> bool {
        #[cfg(any(feature = "svg", feature = "ascii"))]
        {
            self.interruptible.load(Ordering::Acquire)
        }
        #[cfg(not(any(feature = "svg", feature = "ascii")))]
        {
            false
        }
    }

    fn read_direct(&mut self, destination: &mut [u8]) -> io::Result<usize> {
        let source = self
            .source
            .as_mut()
            .ok_or_else(|| io::Error::other("stdin acquisition source is unavailable"))?;
        if destination.len() >= STDIN_READ_BUFFER_BYTES {
            return source.lock().read(destination);
        }
        if self.pending.capacity() < STDIN_READ_BUFFER_BYTES {
            self.pending
                .reserve(STDIN_READ_BUFFER_BYTES - self.pending.capacity());
        }
        self.pending.resize(STDIN_READ_BUFFER_BYTES, 0);
        let count = source.lock().read(&mut self.pending)?;
        self.pending.truncate(count);
        self.pending_offset = 0;
        if count == 0 {
            return Ok(0);
        }
        Ok(copy_pending(
            &self.pending,
            &mut self.pending_offset,
            destination,
        ))
    }

    fn start(&mut self) -> io::Result<()> {
        if self.receiver.is_some() {
            return Ok(());
        }
        if self.start_failed {
            return Err(io::Error::other("stdin acquisition worker is unavailable"));
        }
        let source = self
            .source
            .take()
            .ok_or_else(|| io::Error::other("stdin acquisition worker has no source"))?;
        let (sender, receiver) = mpsc::sync_channel(1);
        let (recycle_tx, recycle_rx) = mpsc::sync_channel(2);
        let _ = recycle_tx.try_send(Vec::with_capacity(STDIN_READ_BUFFER_BYTES));
        let _ = recycle_tx.try_send(Vec::with_capacity(STDIN_READ_BUFFER_BYTES));
        match std::thread::Builder::new()
            .name("merman-cli-stdin".to_string())
            .spawn(move || pump_stdin(source, &sender, &recycle_rx))
        {
            Ok(handle) => {
                drop(handle);
                self.receiver = Some(receiver);
                self.recycle = Some(recycle_tx);
                Ok(())
            }
            Err(error) => {
                self.start_failed = true;
                Err(error)
            }
        }
    }
}

impl Read for InterruptibleStdin {
    fn read(&mut self, destination: &mut [u8]) -> io::Result<usize> {
        if destination.is_empty() {
            return Ok(0);
        }
        if self.pending_offset < self.pending.len() {
            return Ok(copy_pending(
                &self.pending,
                &mut self.pending_offset,
                destination,
            ));
        }

        if self.receiver.is_none() && !self.wants_pump() {
            return self.read_direct(destination);
        }

        if let Some(recycle) = &self.recycle
            && self.pending.capacity() >= STDIN_READ_BUFFER_BYTES
        {
            let mut returned = std::mem::take(&mut self.pending);
            returned.clear();
            self.pending_offset = 0;
            let _ = recycle.try_send(returned);
        }

        self.start()?;
        let receiver = self
            .receiver
            .as_ref()
            .expect("a successful stdin start installs its receiver");
        match receiver.recv_timeout(STDIN_CONTROL_POLL_INTERVAL) {
            Ok(StdinEvent::Bytes(bytes)) => {
                self.pending = bytes;
                self.pending_offset = 0;
                Ok(copy_pending(
                    &self.pending,
                    &mut self.pending_offset,
                    destination,
                ))
            }
            Ok(StdinEvent::End) | Err(RecvTimeoutError::Disconnected) => Ok(0),
            Ok(StdinEvent::Error(error)) => Err(error),
            Err(RecvTimeoutError::Timeout) => Err(io::ErrorKind::Interrupted.into()),
        }
    }
}

enum StdinEvent {
    Bytes(Vec<u8>),
    End,
    Error(io::Error),
}

fn pump_stdin(source: io::Stdin, sender: &SyncSender<StdinEvent>, recycle: &Receiver<Vec<u8>>) {
    let mut source = source.lock();
    loop {
        let mut buffer = recycle
            .try_recv()
            .unwrap_or_else(|_| Vec::with_capacity(STDIN_READ_BUFFER_BYTES));
        buffer.resize(STDIN_READ_BUFFER_BYTES, 0);
        match source.read(&mut buffer) {
            Ok(0) => {
                let _ = sender.send(StdinEvent::End);
                break;
            }
            Ok(count) => {
                buffer.truncate(count);
                if sender.send(StdinEvent::Bytes(buffer)).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                let _ = sender.send(StdinEvent::Error(error));
                break;
            }
        }
    }
}

fn copy_pending(pending: &[u8], offset: &mut usize, destination: &mut [u8]) -> usize {
    let count = destination.len().min(pending.len().saturating_sub(*offset));
    let end = offset.saturating_add(count);
    destination[..count].copy_from_slice(&pending[*offset..end]);
    *offset = end;
    count
}
