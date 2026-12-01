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

pub(crate) struct ExecutionContext {
    pub(crate) stdin: Box<dyn Read + Send>,
    pub(crate) stdout: SharedWriter,
    pub(crate) stderr: SharedWriter,
    #[cfg(feature = "network-icons")]
    pub(crate) network: Box<dyn crate::network::NetworkAcquirer>,
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    pub(crate) publication: Box<dyn crate::output::PublicationBackend>,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    stdin_interruptible: Option<Arc<AtomicBool>>,
}

impl ExecutionContext {
    pub(crate) fn system() -> Self {
        #[cfg(any(feature = "svg", feature = "ascii"))]
        let stdin_interruptible = Arc::new(AtomicBool::new(false));
        Self {
            stdin: Box::new(InterruptibleStdin::new(
                #[cfg(any(feature = "svg", feature = "ascii"))]
                Arc::clone(&stdin_interruptible),
            )),
            stdout: SharedWriter::new(io::stdout()),
            stderr: SharedWriter::new(io::stderr()),
            #[cfg(feature = "network-icons")]
            network: Box::new(crate::network::SystemNetworkAcquirer::default()),
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            publication: Box::new(crate::output::SystemPublicationBackend),
            #[cfg(any(feature = "svg", feature = "ascii"))]
            stdin_interruptible: Some(stdin_interruptible),
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(crate) fn enable_interruptible_stdin(&mut self) {
        if let Some(flag) = &self.stdin_interruptible {
            flag.store(true, Ordering::Release);
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        stdin: Box<dyn Read + Send>,
        stdout: SharedWriter,
        stderr: SharedWriter,
        #[cfg(feature = "network-icons")] network: Box<dyn crate::network::NetworkAcquirer>,
        #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))] publication: Box<
            dyn crate::output::PublicationBackend,
        >,
    ) -> Self {
        Self {
            stdin,
            stdout,
            stderr,
            #[cfg(feature = "network-icons")]
            network,
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            publication,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            stdin_interruptible: None,
        }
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
    fn new(#[cfg(any(feature = "svg", feature = "ascii"))] interruptible: Arc<AtomicBool>) -> Self {
        Self {
            source: Some(io::stdin()),
            #[cfg(any(feature = "svg", feature = "ascii"))]
            interruptible,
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
