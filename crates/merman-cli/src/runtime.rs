#[cfg(all(windows, any(feature = "svg", feature = "ascii")))]
use std::io::IsTerminal as _;
use std::io::{self, Read, Write};
#[cfg(any(feature = "svg", feature = "ascii"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const STDIN_READ_BUFFER_BYTES: usize = 64 * 1024;
const STDIN_CONTROL_POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Clone)]
pub(crate) enum SharedWriter {
    Stdout,
    Custom(Arc<Mutex<Box<dyn Write + Send>>>),
}

impl SharedWriter {
    pub(crate) fn new(writer: impl Write + Send + 'static) -> Self {
        Self::Custom(Arc::new(Mutex::new(Box::new(writer))))
    }

    pub(crate) fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        self.with_writer(|writer| writer.write_all(bytes))
    }

    pub(crate) fn with_writer<T>(&self, operation: impl FnOnce(&mut dyn Write) -> T) -> T {
        match self {
            Self::Stdout => operation(&mut io::stdout().lock()),
            Self::Custom(writer) => {
                let mut writer = writer
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                operation(writer.as_mut())
            }
        }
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
        stdin_is_terminal: bool,
    ) -> Result<bool, crate::error::CliError> {
        let operation = crate::operation::HostOperation::begin_for(invocation)?;
        let wants_interruptible_stdin = operation.as_ref().is_some_and(|op| {
            op.has_deadline() || cfg!(unix) || (cfg!(windows) && !stdin_is_terminal)
        });
        self.host_operation = operation;
        Ok(wants_interruptible_stdin)
    }

    #[cfg(not(any(feature = "svg", feature = "ascii")))]
    fn begin_for(
        &mut self,
        _invocation: &crate::invocation::ResolvedInvocation,
        _stdin_is_terminal: bool,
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
            stdout: SharedWriter::Stdout,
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
        #[cfg(all(windows, any(feature = "svg", feature = "ascii")))]
        let stdin_is_terminal = io::stdin().is_terminal();
        #[cfg(not(all(windows, any(feature = "svg", feature = "ascii"))))]
        let stdin_is_terminal = false;
        let interruptible = self.operation.begin_for(invocation, stdin_is_terminal)?;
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

/// Abstracts locked stdin access so `InterruptibleStdin` keeps process `io::Stdin`
/// locking semantics in production while remaining directly unit-testable with mock
/// readers.
trait StdinSource: Send + 'static {
    type Reader<'a>: Read
    where
        Self: 'a;

    fn lock_reader(&mut self) -> Self::Reader<'_>;
}

impl StdinSource for io::Stdin {
    type Reader<'a> = io::StdinLock<'a>;

    fn lock_reader(&mut self) -> Self::Reader<'_> {
        self.lock()
    }
}

/// Reads process stdin either directly (zero extra OS thread when no timeout or
/// cooperative interrupt pump is required) or via a lazy background pump that
/// recycles a 64 KiB read buffer so deadlines and cancellation remain responsive.
struct InterruptibleStdin<R = io::Stdin> {
    source: Option<R>,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    interruptible: Arc<AtomicBool>,
    receiver: Option<Receiver<StdinEvent>>,
    recycle: Option<SyncSender<Vec<u8>>>,
    pending: Vec<u8>,
    pending_offset: usize,
    start_failed: bool,
}

impl InterruptibleStdin<io::Stdin> {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn new(interruptible: Arc<AtomicBool>) -> Self {
        Self::with_source(io::stdin(), interruptible)
    }

    #[cfg(not(any(feature = "svg", feature = "ascii")))]
    fn new(interruptible: ()) -> Self {
        Self::with_source(io::stdin(), interruptible)
    }
}

impl<R: StdinSource> InterruptibleStdin<R> {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    fn with_source(source: R, interruptible: Arc<AtomicBool>) -> Self {
        Self {
            source: Some(source),
            interruptible,
            receiver: None,
            recycle: None,
            pending: Vec::new(),
            pending_offset: 0,
            start_failed: false,
        }
    }

    #[cfg(not(any(feature = "svg", feature = "ascii")))]
    fn with_source(source: R, _interruptible: ()) -> Self {
        Self {
            source: Some(source),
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
        self.pending.clear();
        self.pending_offset = 0;
        let source = self
            .source
            .as_mut()
            .ok_or_else(|| io::Error::other("stdin acquisition source is unavailable"))?;
        if destination.len() >= STDIN_READ_BUFFER_BYTES {
            return source.lock_reader().read(destination);
        }
        // Take `pending` out before zero-filling scratch capacity so an error
        // (such as EINTR) or unwind can never leave unvalidated NUL bytes visible
        // as buffered stdin data.
        let mut buffer = std::mem::take(&mut self.pending);
        if buffer.capacity() < STDIN_READ_BUFFER_BYTES {
            buffer.reserve_exact(STDIN_READ_BUFFER_BYTES);
        }
        buffer.resize(STDIN_READ_BUFFER_BYTES, 0);
        let result = source.lock_reader().read(&mut buffer);
        match result {
            Ok(count) => {
                buffer.truncate(count);
                self.pending = buffer;
                if count == 0 {
                    return Ok(0);
                }
                Ok(copy_pending(
                    &self.pending,
                    &mut self.pending_offset,
                    destination,
                ))
            }
            Err(error) => {
                buffer.clear();
                self.pending = buffer;
                Err(error)
            }
        }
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

impl<R: StdinSource> Read for InterruptibleStdin<R> {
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
        self.pending.clear();
        self.pending_offset = 0;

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

fn pump_stdin<R: StdinSource>(
    mut source: R,
    sender: &SyncSender<StdinEvent>,
    recycle: &Receiver<Vec<u8>>,
) {
    let mut source = source.lock_reader();
    loop {
        let mut buffer = recycle
            .try_recv()
            .unwrap_or_else(|_| Vec::with_capacity(STDIN_READ_BUFFER_BYTES));
        buffer.clear();
        if buffer.capacity() < STDIN_READ_BUFFER_BYTES {
            buffer.reserve_exact(STDIN_READ_BUFFER_BYTES);
        }
        buffer.resize(STDIN_READ_BUFFER_BYTES, 0);
        let result = loop {
            match source.read(&mut buffer) {
                Ok(count) => break Ok(count),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => break Err(error),
            }
        };
        match result {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    enum ReadStep {
        Bytes(&'static [u8]),
        Error(io::ErrorKind),
        Eof,
    }

    struct ScriptedStdin {
        steps: VecDeque<ReadStep>,
    }

    impl ScriptedStdin {
        fn new(steps: impl IntoIterator<Item = ReadStep>) -> Self {
            Self {
                steps: steps.into_iter().collect(),
            }
        }
    }

    impl Read for ScriptedStdin {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.steps.pop_front() {
                Some(ReadStep::Bytes(bytes)) => {
                    let count = buf.len().min(bytes.len());
                    buf[..count].copy_from_slice(&bytes[..count]);
                    Ok(count)
                }
                Some(ReadStep::Error(kind)) => Err(io::Error::from(kind)),
                Some(ReadStep::Eof) | None => Ok(0),
            }
        }
    }

    impl StdinSource for ScriptedStdin {
        type Reader<'a> = &'a mut Self;

        fn lock_reader(&mut self) -> Self::Reader<'_> {
            self
        }
    }

    fn new_direct_stdin(
        steps: impl IntoIterator<Item = ReadStep>,
    ) -> InterruptibleStdin<ScriptedStdin> {
        let source = ScriptedStdin::new(steps);
        #[cfg(any(feature = "svg", feature = "ascii"))]
        {
            InterruptibleStdin::with_source(source, Arc::new(AtomicBool::new(false)))
        }
        #[cfg(not(any(feature = "svg", feature = "ascii")))]
        {
            InterruptibleStdin::with_source(source, ())
        }
    }

    #[test]
    fn read_direct_eintr_leaves_pending_empty_and_injects_no_nul_bytes() {
        let mut stdin = new_direct_stdin([
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Bytes(b"flowchart LR\nA-->B\n"),
            ReadStep::Eof,
        ]);

        let mut chunk = [0u8; 8];
        for _ in 0..2 {
            let err = stdin.read_direct(&mut chunk).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::Interrupted);
            assert!(
                stdin.pending.is_empty(),
                "failed read_direct must leave pending empty"
            );
            assert_eq!(stdin.pending_offset, 0);
        }

        let mut collected = Vec::new();
        loop {
            match stdin.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => collected.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => panic!("unexpected read error: {err}"),
            }
        }
        assert_eq!(collected, b"flowchart LR\nA-->B\n");
        assert!(!collected.contains(&0));
    }

    #[test]
    fn interruptible_stdin_read_retries_after_eintr_before_and_after_buffered_chunks() {
        let mut stdin = new_direct_stdin([
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Bytes(b"hello "),
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Error(io::ErrorKind::WouldBlock),
            ReadStep::Bytes(b"world!"),
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Eof,
        ]);

        let mut collected = Vec::new();
        let mut chunk = [0u8; 4];
        loop {
            match stdin.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => collected.extend_from_slice(&chunk[..n]),
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    assert!(stdin.pending.is_empty());
                    assert_eq!(stdin.pending_offset, 0);
                }
                Err(err) => panic!("unexpected read error: {err}"),
            }
        }

        assert_eq!(collected, b"hello world!");
        assert!(!collected.contains(&0));
    }

    #[test]
    fn read_direct_reserves_full_buffer_capacity_from_smaller_initial_capacity() {
        let mut stdin = new_direct_stdin([
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Bytes(b"ok"),
            ReadStep::Eof,
        ]);
        stdin.pending = Vec::with_capacity(1_000);

        let mut chunk = [0u8; 8];
        let err = stdin.read(&mut chunk).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(stdin.pending.is_empty());
        assert!(
            stdin.pending.capacity() >= STDIN_READ_BUFFER_BYTES,
            "expected capacity >= {STDIN_READ_BUFFER_BYTES}, got {}",
            stdin.pending.capacity()
        );

        let n = stdin.read(&mut chunk).expect("retry should succeed");
        assert_eq!(&chunk[..n], b"ok");
        assert_eq!(stdin.read(&mut chunk).expect("eof"), 0);
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn interruptible_stdin_pumped_mode_survives_eintr_without_nul_bytes() {
        let source = ScriptedStdin::new([
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Bytes(b"pumped "),
            ReadStep::Error(io::ErrorKind::Interrupted),
            ReadStep::Bytes(b"stdin"),
            ReadStep::Eof,
        ]);
        let mut stdin = InterruptibleStdin::with_source(source, Arc::new(AtomicBool::new(true)));

        let mut collected = Vec::new();
        let mut chunk = [0u8; 4];
        loop {
            match stdin.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => collected.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => panic!("unexpected pumped read error: {err}"),
            }
        }
        assert_eq!(collected, b"pumped stdin");
        assert!(!collected.contains(&0));
    }

    #[cfg(all(windows, feature = "svg"))]
    impl StdinSource for io::PipeReader {
        type Reader<'a> = &'a mut Self;

        fn lock_reader(&mut self) -> Self::Reader<'_> {
            self
        }
    }

    #[cfg(all(windows, feature = "svg"))]
    #[test]
    fn redirected_stdin_checks_cancellation_without_a_deadline_or_eof() {
        use clap::Parser as _;

        let invocation = crate::invocation::resolve(
            crate::cli::Cli::try_parse_from(["merman-cli", "render", "-", "--format=svg"]).unwrap(),
            &crate::invocation::InvocationFacts {
                cwd: Some(std::path::PathBuf::from(".")),
                stdin_is_terminal: false,
                stdout_is_terminal: false,
                color: Default::default(),
            },
        )
        .unwrap();
        let mut operation = OperationService::new();
        let interruptible = operation.begin_for(&invocation, false).unwrap();
        assert!(
            interruptible,
            "cooperative Ctrl-C requires polling a redirected pipe"
        );
        assert!(!operation.host_operation.as_ref().unwrap().has_deadline());

        let (reader, keep_open) = io::pipe().unwrap();
        let mut stdin =
            InterruptibleStdin::with_source(reader, Arc::new(AtomicBool::new(interruptible)));
        assert_eq!(
            stdin.read(&mut [0]).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        operation.control().cancel();
        let error = crate::io::read_input_controlled(
            Some(std::path::Path::new("-")),
            true,
            crate::input::InputLimit::new("max_source_bytes", Some(1024)),
            &mut stdin,
            &SharedWriter::new(io::sink()),
            operation.control(),
        )
        .unwrap_err();
        assert!(matches!(error.as_cancelled(), Some(cancelled)
            if cancelled.reason == merman::CancelReason::Requested));
        assert_eq!(error.exit_code(), std::process::ExitCode::from(130));
        drop(keep_open);
    }
}
