//! SSRF-hardened remote icon pack fetcher, DNS/IP scope validator, and
//! cancellation-aware HTTP transport pool.

pub use url::Url;

use hickory_resolver::TokioResolver;
use hickory_resolver::config::{LookupIpStrategy, ResolverOpts};
use merman_model::operation::{OperationCancelled, OperationControl, OperationPhase};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CANCELLATION_POLL_INTERVAL: Duration = Duration::from_millis(25);
const BODY_READ_BYTES: usize = 8 * 1024;
const MAX_SEEN_HOST_ADDRESSES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkAuthorization {
    Denied,
    PublicOnly,
    PrivateAllowed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetworkPolicy {
    pub authorization: NetworkAuthorization,
    pub max_redirects: usize,
    pub connect_timeout: Duration,
    pub per_hop_timeout: Duration,
    pub workflow_timeout: Duration,
    pub max_body_bytes: Option<usize>,
    pub max_body_limit_id: &'static str,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SanitizedEndpoint(String);

impl SanitizedEndpoint {
    pub fn from_url(url: &Url) -> Result<Self, NetworkError> {
        let host = normalized_host(url).ok_or(NetworkError::MissingHost)?;
        let host = match host.parse::<IpAddr>() {
            Ok(IpAddr::V6(address)) => format!("[{address}]"),
            _ => host.to_owned(),
        };
        let port = url
            .port()
            .map(|port| format!(":{port}"))
            .unwrap_or_default();
        Ok(Self(format!("{}://{host}{port}", url.scheme())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SanitizedEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressScope {
    Public,
    Unspecified,
    ThisNetwork,
    Private,
    Shared,
    Loopback,
    LinkLocal,
    ProtocolAssignment,
    Documentation,
    Benchmarking,
    Deprecated,
    Reserved,
    Broadcast,
    Multicast,
    Ipv4Mapped,
    TranslationLocal,
    DiscardOnly,
    Dummy,
    SixToFour,
    SegmentRouting,
    UniqueLocal,
    SiteLocal,
}

impl fmt::Display for AddressScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Public => "public",
            Self::Unspecified => "unspecified",
            Self::ThisNetwork => "this-network",
            Self::Private => "private",
            Self::Shared => "shared",
            Self::Loopback => "loopback",
            Self::LinkLocal => "link-local",
            Self::ProtocolAssignment => "protocol-assignment",
            Self::Documentation => "documentation",
            Self::Benchmarking => "benchmarking",
            Self::Deprecated => "deprecated",
            Self::Reserved => "reserved",
            Self::Broadcast => "broadcast",
            Self::Multicast => "multicast",
            Self::Ipv4Mapped => "IPv4-mapped",
            Self::TranslationLocal => "local-translation",
            Self::DiscardOnly => "discard-only",
            Self::Dummy => "dummy",
            Self::SixToFour => "6to4",
            Self::SegmentRouting => "segment-routing",
            Self::UniqueLocal => "unique-local",
            Self::SiteLocal => "site-local",
        };
        formatter.write_str(label)
    }
}

impl AddressScope {
    fn is_permitted(self, authorization: NetworkAuthorization) -> bool {
        match authorization {
            NetworkAuthorization::Denied => false,
            NetworkAuthorization::PublicOnly => self == Self::Public,
            NetworkAuthorization::PrivateAllowed => matches!(
                self,
                Self::Public
                    | Self::Private
                    | Self::Shared
                    | Self::Loopback
                    | Self::LinkLocal
                    | Self::TranslationLocal
                    | Self::UniqueLocal
                    | Self::SiteLocal
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error(transparent)]
    Cancelled(#[from] OperationCancelled),
    #[error("network access is disabled")]
    Denied,
    #[error("invalid HTTP(S) URL")]
    InvalidUrl,
    #[error("network URL scheme `{scheme}` is not supported; expected http or https")]
    UnsupportedScheme { scheme: String },
    #[error("network URL must include a host")]
    MissingHost,
    #[error("network URL credentials are not allowed for {endpoint}")]
    CredentialsNotAllowed { endpoint: SanitizedEndpoint },
    #[error("network URL port 0 is not allowed for {endpoint}")]
    InvalidPort { endpoint: SanitizedEndpoint },
    #[error("localhost destination {endpoint} requires private network authorization")]
    LocalhostDenied { endpoint: SanitizedEndpoint },
    #[error("network request deadline exceeded while accessing {endpoint}")]
    DeadlineExceeded { endpoint: SanitizedEndpoint },
    #[error("network request timeout is too large")]
    TimeoutOverflow,
    #[error("failed to resolve {endpoint}: {source}")]
    Resolve {
        endpoint: SanitizedEndpoint,
        #[source]
        source: io::Error,
    },
    #[error("DNS returned no addresses for {endpoint}")]
    NoAddresses { endpoint: SanitizedEndpoint },
    #[error("network endpoint {endpoint} resolved to forbidden {scope} address {address}")]
    ForbiddenAddress {
        endpoint: SanitizedEndpoint,
        address: IpAddr,
        scope: AddressScope,
    },
    #[error(
        "network endpoint {endpoint} resolved to {scope} address {address}; private network authorization is required"
    )]
    PrivateAuthorizationRequired {
        endpoint: SanitizedEndpoint,
        address: IpAddr,
        scope: AddressScope,
    },
    #[error("HTTP transport setup failed for {endpoint}")]
    TransportSetup { endpoint: SanitizedEndpoint },
    #[error("HTTP connection timed out for {endpoint}")]
    TransportTimeout { endpoint: SanitizedEndpoint },
    #[error("HTTP connection failed for {endpoint}")]
    TransportConnect { endpoint: SanitizedEndpoint },
    #[error("HTTP request failed for {endpoint}")]
    TransportRequest { endpoint: SanitizedEndpoint },
    #[error("HTTP transport for {endpoint} connected to unapproved address {address}")]
    UnapprovedPeer {
        endpoint: SanitizedEndpoint,
        address: SocketAddr,
    },
    #[error("HTTP transport for {endpoint} did not report a peer address")]
    MissingPeerAddress { endpoint: SanitizedEndpoint },
    #[error("HTTP redirect from {endpoint} did not contain a valid Location header")]
    InvalidRedirectLocation { endpoint: SanitizedEndpoint },
    #[error("HTTP redirect from {endpoint} contains an invalid target URL")]
    InvalidRedirectTarget { endpoint: SanitizedEndpoint },
    #[error("HTTP redirect from {from} to {to} is not allowed because it downgrades HTTPS to HTTP")]
    InsecureRedirectDowngrade {
        from: SanitizedEndpoint,
        to: SanitizedEndpoint,
    },
    #[error("HTTP redirect limit of {max_redirects} exceeded at {endpoint}")]
    TooManyRedirects {
        endpoint: SanitizedEndpoint,
        max_redirects: usize,
    },
    #[error("HTTP redirect loop detected at {endpoint}")]
    RedirectLoop { endpoint: SanitizedEndpoint },
    #[error("HTTP request to {endpoint} returned status {status}")]
    HttpStatus {
        endpoint: SanitizedEndpoint,
        status: u16,
    },
    #[error("HTTP response from {endpoint} exceeds the {max_body_bytes}-byte body limit ({limit})")]
    BodyTooLarge {
        endpoint: SanitizedEndpoint,
        max_body_bytes: usize,
        limit: &'static str,
    },
    #[error("failed to read the HTTP response body from {endpoint}")]
    BodyRead { endpoint: SanitizedEndpoint },
    #[error("failed to allocate memory for the HTTP response body from {endpoint}")]
    BodyAllocation { endpoint: SanitizedEndpoint },
}

impl NetworkError {
    pub const fn is_operational(&self) -> bool {
        matches!(
            self,
            Self::DeadlineExceeded { .. }
                | Self::Resolve { .. }
                | Self::NoAddresses { .. }
                | Self::TransportSetup { .. }
                | Self::TransportTimeout { .. }
                | Self::TransportConnect { .. }
                | Self::TransportRequest { .. }
                | Self::UnapprovedPeer { .. }
                | Self::MissingPeerAddress { .. }
                | Self::InvalidRedirectLocation { .. }
                | Self::InvalidRedirectTarget { .. }
                | Self::InsecureRedirectDowngrade { .. }
                | Self::TooManyRedirects { .. }
                | Self::RedirectLoop { .. }
                | Self::HttpStatus { .. }
                | Self::BodyRead { .. }
                | Self::BodyAllocation { .. }
        )
    }
}

trait AddressResolver {
    fn resolve(
        &mut self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> impl Future<Output = io::Result<Vec<SocketAddr>>> + Send;
}

#[derive(Default)]
struct SystemResolver {
    hickory: Option<TokioResolver>,
}

impl AddressResolver for SystemResolver {
    async fn resolve(
        &mut self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> io::Result<Vec<SocketAddr>> {
        if self.hickory.is_none() {
            // builder_tokio propagates system configuration failures. Do not
            // substitute public recursive resolvers when the host is misconfigured.
            let mut builder = TokioResolver::builder_tokio().map_err(|error| {
                resolver_io_error("failed to read the system DNS configuration", error)
            })?;
            configure_resolver_options(builder.options_mut());
            self.hickory =
                Some(builder.build().map_err(|error| {
                    resolver_io_error("failed to build the DNS resolver", error)
                })?);
        }
        let resolver = self.hickory.as_ref().expect("DNS resolver is initialized");
        // Preserve the spelling from the URL. An explicit trailing dot remains an
        // FQDN, while short, localhost, and .local names retain the operating
        // system's search-domain behavior.
        let lookup = with_lookup_timeout(timeout, async {
            resolver
                .lookup_ip(host)
                .await
                .map_err(|error| resolver_io_error("DNS lookup failed", error))
        })
        .await?;

        Ok(lookup
            .iter()
            .map(|address| SocketAddr::new(address, port))
            .collect())
    }
}

fn configure_resolver_options(options: &mut ResolverOpts) {
    options.attempts = 0;
    options.cache_size = 0;
    options.max_active_requests = 1;
    options.num_concurrent_reqs = 1;
    options.ip_strategy = LookupIpStrategy::Ipv4AndIpv6;
}

async fn with_lookup_timeout<T>(
    timeout: Duration,
    lookup: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::time::timeout(timeout, lookup)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "DNS lookup timed out"))?
}

fn resolver_io_error(context: &str, error: impl fmt::Display) -> io::Error {
    io::Error::other(format!("{context}: {error}"))
}

#[derive(Default)]
struct PrivateRuntime(Option<tokio::runtime::Runtime>);

impl Drop for PrivateRuntime {
    fn drop(&mut self) {
        let Some(runtime) = self.0.take() else {
            return;
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            // Dropping a Tokio Runtime directly inside an active Tokio runtime context
            // panics when its blocking pool waits on shutdown. Shut down on a clean
            // helper thread when possible, falling back to non-blocking shutdown.
            let mut runtime_slot = Some(runtime);
            let spawned = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .name("merman-icon-fetch-rt-drop".to_owned())
                    .spawn_scoped(scope, || {
                        drop(runtime_slot.take());
                    })
                    .is_ok()
            });
            if !spawned && let Some(runtime) = runtime_slot.take() {
                runtime.shutdown_background();
            }
        }
    }
}

struct NetworkWait<'a> {
    control: &'a OperationControl,
    runtime: &'a mut PrivateRuntime,
}

impl<'a> NetworkWait<'a> {
    fn new(control: &'a OperationControl, runtime: &'a mut PrivateRuntime) -> Self {
        Self { control, runtime }
    }

    fn checkpoint(&self) -> Result<(), NetworkError> {
        Ok(self.control.checkpoint_at(OperationPhase::Admission)?)
    }

    fn complete<T, F>(
        &mut self,
        future: F,
        setup_error: impl FnOnce(io::Error) -> NetworkError,
    ) -> Result<T, NetworkError>
    where
        F: Future<Output = T> + Send,
        T: Send,
    {
        self.checkpoint()?;
        let mut setup_error = Some(setup_error);
        if self.runtime.0.is_none() {
            let built = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| setup_error.take().expect("setup error unused")(error))?;
            self.runtime.0 = Some(built);
            self.checkpoint()?;
        }
        let runtime = self
            .runtime
            .0
            .as_ref()
            .expect("network runtime is initialized");
        let control = self.control;
        let poll_with_cancellation = async move {
            // Each timer borrows the same future. A ready result keeps its existing
            // error ordering, while cancellation drops a future that is still pending.
            let mut future = pin!(future);
            loop {
                if let Ok(result) =
                    tokio::time::timeout(CANCELLATION_POLL_INTERVAL, future.as_mut()).await
                {
                    return Ok(result);
                }
                control.checkpoint_at(OperationPhase::Admission)?;
            }
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            // Calling Runtime::block_on directly from inside an active Tokio runtime
            // panics. Run the private runtime's block_on on a scoped helper thread.
            std::thread::scope(|scope| {
                let handle = std::thread::Builder::new()
                    .name("merman-icon-fetch-wait".to_owned())
                    .spawn_scoped(scope, move || runtime.block_on(poll_with_cancellation))
                    .map_err(|error| setup_error.take().expect("setup error unused")(error))?;
                match handle.join() {
                    Ok(result) => result,
                    Err(payload) => std::panic::resume_unwind(payload),
                }
            })
        } else {
            runtime.block_on(poll_with_cancellation)
        }
    }
}

struct ApprovedHop<'a> {
    url: &'a Url,
    endpoint: &'a SanitizedEndpoint,
    dns_name: Option<&'a str>,
    addresses: &'a [SocketAddr],
    connect_timeout: Duration,
    timeout: Duration,
}

struct HttpResponse<B> {
    status: u16,
    location: Option<String>,
    content_length: Option<u64>,
    peer_addr: Option<SocketAddr>,
    body: B,
}

enum BodyChunkError {
    Timeout,
    Read,
}

impl From<reqwest::Error> for BodyChunkError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else {
            Self::Read
        }
    }
}

type BodyChunk = Box<dyn AsRef<[u8]> + Send>;

trait HttpBody {
    fn next_chunk(
        &mut self,
    ) -> impl Future<Output = Result<Option<BodyChunk>, BodyChunkError>> + Send;
}

impl HttpBody for reqwest::Response {
    async fn next_chunk(&mut self) -> Result<Option<BodyChunk>, BodyChunkError> {
        Ok(self
            .chunk()
            .await
            .map_err(BodyChunkError::from)?
            .map(|bytes| Box::new(bytes) as BodyChunk))
    }
}

trait HttpTransport {
    type Body: HttpBody + Send;

    fn get(
        &mut self,
        request: ApprovedHop<'_>,
    ) -> impl Future<Output = Result<HttpResponse<Self::Body>, NetworkError>> + Send;
}

#[derive(Default)]
struct PinnedHopDnsResolver {
    pinned: Mutex<Option<(String, Vec<SocketAddr>)>>,
}

impl PinnedHopDnsResolver {
    fn set(&self, dns_name: Option<&str>, addresses: &[SocketAddr]) {
        let mut guard = self
            .pinned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = dns_name.map(|name| (name.to_owned(), addresses.to_vec()));
    }
}

impl reqwest::dns::Resolve for PinnedHopDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let requested = name.as_str().to_owned();
        let resolved = self
            .pinned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(|(domain, addresses)| {
                domain
                    .eq_ignore_ascii_case(&requested)
                    .then(|| addresses.clone())
            });
        Box::pin(async move {
            match resolved {
                Some(addresses) => {
                    let iter: reqwest::dns::Addrs = Box::new(addresses.into_iter());
                    Ok(iter)
                }
                None => Err(Box::new(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("unpinned DNS lookup rejected for {requested}"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>),
            }
        })
    }
}

fn normalized_address_set(addresses: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut normalized = addresses.to_vec();
    normalized.sort_unstable();
    normalized.dedup();
    normalized
}

#[derive(Default)]
struct ReqwestTransport {
    client: Option<reqwest::Client>,
    connect_timeout: Option<Duration>,
    pinned_dns: Arc<PinnedHopDnsResolver>,
    seen_host_addresses: HashMap<String, Vec<SocketAddr>>,
    #[cfg(test)]
    rebuild_count: usize,
}

impl ReqwestTransport {
    fn client_for(&mut self, request: &ApprovedHop<'_>) -> Result<&reqwest::Client, NetworkError> {
        let mut must_rebuild =
            self.client.is_none() || self.connect_timeout != Some(request.connect_timeout);
        let host_entry = request.dns_name.map(|domain| {
            (
                domain.to_ascii_lowercase(),
                normalized_address_set(request.addresses),
            )
        });
        if let Some((key, normalized)) = &host_entry {
            if let Some(previous) = self.seen_host_addresses.get(key) {
                if previous != normalized {
                    // Drop idle sockets if the same host re-resolved to a different IP set.
                    must_rebuild = true;
                }
            } else if self.seen_host_addresses.len() >= MAX_SEEN_HOST_ADDRESSES {
                // Bound tracked hosts and drop idle sockets before clearing DNS history.
                must_rebuild = true;
            }
        }
        self.pinned_dns.set(request.dns_name, request.addresses);
        if must_rebuild {
            let client = reqwest::Client::builder()
                .connect_timeout(request.connect_timeout)
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .no_proxy()
                .referer(false)
                .no_gzip()
                .no_brotli()
                .no_deflate()
                .no_zstd()
                .dns_resolver(Arc::clone(&self.pinned_dns))
                .build()
                .map_err(|_| NetworkError::TransportSetup {
                    endpoint: request.endpoint.clone(),
                })?;
            self.seen_host_addresses.clear();
            if let Some((key, normalized)) = host_entry {
                self.seen_host_addresses.insert(key, normalized);
            }
            self.client = Some(client);
            self.connect_timeout = Some(request.connect_timeout);
            #[cfg(test)]
            {
                self.rebuild_count += 1;
            }
        } else if let Some((key, normalized)) = host_entry {
            self.seen_host_addresses.entry(key).or_insert(normalized);
        }
        Ok(self.client.as_ref().expect("reqwest client is initialized"))
    }
}

impl HttpTransport for ReqwestTransport {
    type Body = reqwest::Response;

    async fn get(
        &mut self,
        request: ApprovedHop<'_>,
    ) -> Result<HttpResponse<Self::Body>, NetworkError> {
        let client = self.client_for(&request)?;
        let response = client
            .get(request.url.clone())
            .timeout(request.timeout)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    NetworkError::TransportTimeout {
                        endpoint: request.endpoint.clone(),
                    }
                } else if error.is_connect() {
                    NetworkError::TransportConnect {
                        endpoint: request.endpoint.clone(),
                    }
                } else {
                    NetworkError::TransportRequest {
                        endpoint: request.endpoint.clone(),
                    }
                }
            })?;

        let status = response.status().as_u16();
        let location = if is_redirect_status(status) {
            Some(
                response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .ok_or_else(|| NetworkError::InvalidRedirectLocation {
                        endpoint: request.endpoint.clone(),
                    })?
                    .to_str()
                    .map_err(|_| NetworkError::InvalidRedirectLocation {
                        endpoint: request.endpoint.clone(),
                    })?
                    .to_owned(),
            )
        } else {
            None
        };
        let content_length = response.content_length();
        let peer_addr = response.remote_addr();

        Ok(HttpResponse {
            status,
            location,
            content_length,
            peer_addr,
            body: response,
        })
    }
}

struct FetchGuard {
    deadline: Instant,
    max_redirects: usize,
    redirects: usize,
    visited: HashSet<String>,
}

impl FetchGuard {
    fn new(
        initial_url: &Url,
        timeout: Duration,
        max_redirects: usize,
    ) -> Result<Self, NetworkError> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(NetworkError::TimeoutOverflow)?;
        let mut visited = HashSet::new();
        visited.insert(initial_url.as_str().to_owned());
        Ok(Self {
            deadline,
            max_redirects,
            redirects: 0,
            visited,
        })
    }

    fn remaining(&self, endpoint: &SanitizedEndpoint) -> Result<Duration, NetworkError> {
        let remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero());
        remaining.ok_or_else(|| NetworkError::DeadlineExceeded {
            endpoint: endpoint.clone(),
        })
    }

    fn follow_redirect(
        &mut self,
        target: &Url,
        endpoint: &SanitizedEndpoint,
    ) -> Result<(), NetworkError> {
        if self.redirects >= self.max_redirects {
            return Err(NetworkError::TooManyRedirects {
                endpoint: endpoint.clone(),
                max_redirects: self.max_redirects,
            });
        }
        if !self.visited.insert(target.as_str().to_owned()) {
            return Err(NetworkError::RedirectLoop {
                endpoint: endpoint.clone(),
            });
        }
        self.redirects += 1;
        Ok(())
    }
}

struct HopGuard {
    deadline: Instant,
}

impl HopGuard {
    fn new(
        workflow: &FetchGuard,
        endpoint: &SanitizedEndpoint,
        timeout: Duration,
    ) -> Result<Self, NetworkError> {
        let timeout = timeout.min(workflow.remaining(endpoint)?);
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(NetworkError::TimeoutOverflow)?;
        Ok(Self { deadline })
    }

    fn remaining(
        &self,
        workflow: &FetchGuard,
        endpoint: &SanitizedEndpoint,
    ) -> Result<Duration, NetworkError> {
        let hop_remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| NetworkError::DeadlineExceeded {
                endpoint: endpoint.clone(),
            })?;
        Ok(hop_remaining.min(workflow.remaining(endpoint)?))
    }
}

pub trait NetworkAcquirer {
    fn fetch(
        &mut self,
        raw_url: &str,
        policy: NetworkPolicy,
        control: &OperationControl,
    ) -> Result<Vec<u8>, NetworkError>;
}

#[derive(Default)]
pub struct SystemNetworkAcquirer {
    transport: ReqwestTransport,
    resolver: SystemResolver,
    // Keep runtime last so transport and resolver drop while the runtime is still alive.
    runtime: PrivateRuntime,
}

impl NetworkAcquirer for SystemNetworkAcquirer {
    fn fetch(
        &mut self,
        raw_url: &str,
        policy: NetworkPolicy,
        control: &OperationControl,
    ) -> Result<Vec<u8>, NetworkError> {
        fetch_http_body_with_runtime(
            raw_url,
            policy,
            control,
            &mut self.runtime,
            &mut self.resolver,
            &mut self.transport,
        )
    }
}

#[cfg(test)]
fn fetch_http_body_with<R, T>(
    raw_url: &str,
    policy: NetworkPolicy,
    control: &OperationControl,
    resolver: &mut R,
    transport: &mut T,
) -> Result<Vec<u8>, NetworkError>
where
    R: AddressResolver,
    T: HttpTransport,
{
    let mut runtime = PrivateRuntime::default();
    fetch_http_body_with_runtime(raw_url, policy, control, &mut runtime, resolver, transport)
}

fn fetch_http_body_with_runtime<R, T>(
    raw_url: &str,
    policy: NetworkPolicy,
    control: &OperationControl,
    runtime: &mut PrivateRuntime,
    resolver: &mut R,
    transport: &mut T,
) -> Result<Vec<u8>, NetworkError>
where
    R: AddressResolver,
    T: HttpTransport,
{
    if policy.authorization == NetworkAuthorization::Denied {
        return Err(NetworkError::Denied);
    }

    let mut current_url = parse_and_validate_url(raw_url)?;
    let mut guard = FetchGuard::new(&current_url, policy.workflow_timeout, policy.max_redirects)?;
    let mut wait = NetworkWait::new(control, runtime);

    loop {
        let endpoint = SanitizedEndpoint::from_url(&current_url)?;
        let hop_guard = HopGuard::new(&guard, &endpoint, policy.per_hop_timeout)?;
        let resolve_timeout = hop_guard.remaining(&guard, &endpoint)?;
        let (dns_name, addresses) = resolve_and_authorize(
            &current_url,
            &endpoint,
            policy.authorization,
            resolve_timeout,
            resolver,
            &mut wait,
        )?;
        let request_timeout = hop_guard.remaining(&guard, &endpoint)?;
        let response = wait.complete(
            transport.get(ApprovedHop {
                url: &current_url,
                endpoint: &endpoint,
                dns_name: dns_name.as_deref(),
                addresses: &addresses,
                connect_timeout: request_timeout.min(policy.connect_timeout),
                timeout: request_timeout,
            }),
            |_| NetworkError::TransportSetup {
                endpoint: endpoint.clone(),
            },
        )??;
        hop_guard.remaining(&guard, &endpoint)?;
        validate_peer(&endpoint, &addresses, response.peer_addr)?;

        if is_redirect_status(response.status) {
            let location = response.location.as_deref().ok_or_else(|| {
                NetworkError::InvalidRedirectLocation {
                    endpoint: endpoint.clone(),
                }
            })?;
            let next_url =
                current_url
                    .join(location)
                    .map_err(|_| NetworkError::InvalidRedirectTarget {
                        endpoint: endpoint.clone(),
                    })?;
            let next_url = validate_url(next_url)?;
            let next_endpoint = SanitizedEndpoint::from_url(&next_url)?;
            if current_url.scheme() == "https" && next_url.scheme() == "http" {
                return Err(NetworkError::InsecureRedirectDowngrade {
                    from: endpoint,
                    to: next_endpoint,
                });
            }
            guard.follow_redirect(&next_url, &next_endpoint)?;
            current_url = next_url;
            continue;
        }

        if !(200..300).contains(&response.status) {
            return Err(NetworkError::HttpStatus {
                endpoint,
                status: response.status,
            });
        }
        if let (Some(length), Some(max_body_bytes)) =
            (response.content_length, policy.max_body_bytes)
            && length > max_body_bytes as u64
        {
            return Err(NetworkError::BodyTooLarge {
                endpoint,
                max_body_bytes,
                limit: policy.max_body_limit_id,
            });
        }
        return read_limited_body(
            response.body,
            &endpoint,
            policy.max_body_bytes,
            policy.max_body_limit_id,
            &guard,
            &hop_guard,
            &mut wait,
        );
    }
}

fn parse_and_validate_url(raw_url: &str) -> Result<Url, NetworkError> {
    let url = Url::parse(raw_url).map_err(|_| NetworkError::InvalidUrl)?;
    validate_url(url)
}

fn validate_url(mut url: Url) -> Result<Url, NetworkError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(NetworkError::UnsupportedScheme {
            scheme: url.scheme().to_owned(),
        });
    }
    let endpoint = SanitizedEndpoint::from_url(&url)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(NetworkError::CredentialsNotAllowed { endpoint });
    }
    if url.port() == Some(0) {
        return Err(NetworkError::InvalidPort { endpoint });
    }
    url.set_fragment(None);
    Ok(url)
}

fn resolve_and_authorize<R: AddressResolver>(
    url: &Url,
    endpoint: &SanitizedEndpoint,
    authorization: NetworkAuthorization,
    timeout: Duration,
    resolver: &mut R,
    wait: &mut NetworkWait<'_>,
) -> Result<(Option<String>, Vec<SocketAddr>), NetworkError> {
    let host = normalized_host(url).ok_or(NetworkError::MissingHost)?;
    let port = url
        .port_or_known_default()
        .expect("validated HTTP(S) URLs always have a default port");

    let (dns_name, mut addresses) = match host.parse::<IpAddr>() {
        Ok(address) => (None, vec![SocketAddr::new(address, port)]),
        Err(_) => {
            if is_localhost_name(host) && authorization == NetworkAuthorization::PublicOnly {
                return Err(NetworkError::LocalhostDenied {
                    endpoint: endpoint.clone(),
                });
            }
            let resolve_error = |source| NetworkError::Resolve {
                endpoint: endpoint.clone(),
                source,
            };
            let addresses = wait
                .complete(resolver.resolve(host, port, timeout), resolve_error)?
                .map_err(resolve_error)?;
            (Some(host.to_owned()), addresses)
        }
    };

    for address in &mut addresses {
        address.set_port(port);
    }
    if addresses.is_empty() {
        return Err(NetworkError::NoAddresses {
            endpoint: endpoint.clone(),
        });
    }

    for address in &addresses {
        let scope = classify_address(address.ip());
        if !scope.is_permitted(authorization) {
            if authorization == NetworkAuthorization::PublicOnly
                && scope.is_permitted(NetworkAuthorization::PrivateAllowed)
            {
                return Err(NetworkError::PrivateAuthorizationRequired {
                    endpoint: endpoint.clone(),
                    address: address.ip(),
                    scope,
                });
            }
            return Err(NetworkError::ForbiddenAddress {
                endpoint: endpoint.clone(),
                address: address.ip(),
                scope,
            });
        }
    }

    Ok((dns_name, addresses))
}

fn validate_peer(
    endpoint: &SanitizedEndpoint,
    approved_addresses: &[SocketAddr],
    peer_addr: Option<SocketAddr>,
) -> Result<(), NetworkError> {
    let Some(peer_addr) = peer_addr else {
        return Err(NetworkError::MissingPeerAddress {
            endpoint: endpoint.clone(),
        });
    };
    if approved_addresses.contains(&peer_addr) {
        return Ok(());
    }
    Err(NetworkError::UnapprovedPeer {
        endpoint: endpoint.clone(),
        address: peer_addr,
    })
}

fn read_limited_body(
    mut reader: impl HttpBody,
    endpoint: &SanitizedEndpoint,
    max_body_bytes: Option<usize>,
    max_body_limit_id: &'static str,
    workflow_guard: &FetchGuard,
    hop_guard: &HopGuard,
    wait: &mut NetworkWait<'_>,
) -> Result<Vec<u8>, NetworkError> {
    let mut body = Vec::new();
    let read_error = || NetworkError::BodyRead {
        endpoint: endpoint.clone(),
    };

    loop {
        hop_guard.remaining(workflow_guard, endpoint)?;
        let chunk = wait
            .complete(reader.next_chunk(), |_| read_error())?
            .map_err(|error| match error {
                BodyChunkError::Timeout => NetworkError::TransportTimeout {
                    endpoint: endpoint.clone(),
                },
                BodyChunkError::Read => read_error(),
            })?;
        hop_guard.remaining(workflow_guard, endpoint)?;
        let Some(chunk) = chunk else {
            return Ok(body);
        };

        // Reqwest may buffer a larger frame. Keep the same bounded application reads
        // of at most BODY_READ_BYTES or the remaining allowance plus one byte.
        let mut pending = (*chunk).as_ref();
        while !pending.is_empty() {
            let read_length = max_body_bytes.map_or(BODY_READ_BYTES, |limit| {
                BODY_READ_BYTES.min((limit - body.len()).saturating_add(1))
            });
            let (bytes, rest) = pending.split_at(pending.len().min(read_length));
            if let Some(max_body_bytes) = max_body_bytes
                && bytes.len() > max_body_bytes - body.len()
            {
                return Err(NetworkError::BodyTooLarge {
                    endpoint: endpoint.clone(),
                    max_body_bytes,
                    limit: max_body_limit_id,
                });
            }
            body.try_reserve(bytes.len())
                .map_err(|_| NetworkError::BodyAllocation {
                    endpoint: endpoint.clone(),
                })?;
            body.extend_from_slice(bytes);
            pending = rest;
            if !pending.is_empty() {
                hop_guard.remaining(workflow_guard, endpoint)?;
                wait.checkpoint()?;
            }
        }
    }
}

fn normalized_host(url: &Url) -> Option<&str> {
    let host = url.host_str()?;
    Some(
        host.strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host),
    )
}

fn is_localhost_name(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    host.eq_ignore_ascii_case("localhost")
        || host
            .to_ascii_lowercase()
            .strip_suffix(".localhost")
            .is_some()
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

// This mirrors the IANA IPv4 and IPv6 special-purpose registries reviewed on
// 2026-07-27. Keep the date visible: global-reachability assignments can change.
// Multicast and deprecated IPv6 site-local space are additionally non-public
// for HTTP acquisition even though they are maintained in separate registries.
fn classify_address(address: IpAddr) -> AddressScope {
    match address {
        IpAddr::V4(address) => classify_ipv4(address),
        IpAddr::V6(address) => classify_ipv6(address),
    }
}

fn classify_ipv4(address: Ipv4Addr) -> AddressScope {
    let [a, b, c, d] = address.octets();

    if address.is_unspecified() {
        AddressScope::Unspecified
    } else if a == 0 {
        AddressScope::ThisNetwork
    } else if a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) {
        AddressScope::Private
    } else if a == 100 && (64..=127).contains(&b) {
        AddressScope::Shared
    } else if a == 127 {
        AddressScope::Loopback
    } else if a == 169 && b == 254 {
        AddressScope::LinkLocal
    } else if a == 192 && b == 0 && c == 0 && !matches!(d, 9 | 10) {
        AddressScope::ProtocolAssignment
    } else if (a == 192 && b == 0 && c == 2)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
    {
        AddressScope::Documentation
    } else if a == 192 && b == 88 && c == 99 {
        AddressScope::Deprecated
    } else if a == 198 && matches!(b, 18 | 19) {
        AddressScope::Benchmarking
    } else if (224..=239).contains(&a) {
        AddressScope::Multicast
    } else if address == Ipv4Addr::BROADCAST {
        AddressScope::Broadcast
    } else if a >= 240 {
        AddressScope::Reserved
    } else {
        AddressScope::Public
    }
}

fn classify_ipv6(address: Ipv6Addr) -> AddressScope {
    let segments = address.segments();
    let value = u128::from_be_bytes(address.octets());

    if address.is_unspecified() {
        AddressScope::Unspecified
    } else if address.is_loopback() {
        AddressScope::Loopback
    } else if matches!(segments, [0, 0, 0, 0, 0, 0, _, _]) {
        // Deprecated IPv4-compatible IPv6 addresses (::/96, RFC 4291).
        AddressScope::Deprecated
    } else if matches!(segments, [0, 0, 0, 0, 0, 0xffff, _, _]) {
        AddressScope::Ipv4Mapped
    } else if matches!(segments, [0, 0, 0, 0, 0xffff, 0, _, _]) {
        // SIIT IPv4-translated addresses (::ffff:0:0:0/96, RFC 2765).
        AddressScope::Reserved
    } else if let [0x0064, 0xff9b, 0, 0, 0, 0, hi, lo] = segments {
        // NAT64 Well-Known Prefix (64:ff9b::/96, RFC 6052): classify by embedded IPv4.
        classify_ipv4(Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo)))
    } else if matches!(segments, [0x64, 0xff9b, 1, _, _, _, _, _]) {
        AddressScope::TranslationLocal
    } else if matches!(segments, [0x100, 0, 0, 0, _, _, _, _]) {
        AddressScope::DiscardOnly
    } else if matches!(segments, [0x100, 0, 0, 1, _, _, _, _]) {
        AddressScope::Dummy
    } else if matches!(segments, [0x2001, 2, 0, _, _, _, _, _]) {
        AddressScope::Benchmarking
    } else if matches!(
        segments,
        [0x2001, second, _, _, _, _, _, _] if (0x10..=0x1f).contains(&second)
    ) {
        AddressScope::Deprecated
    } else if matches!(segments, [0x2001, second, _, _, _, _, _, _] if second < 0x200)
        && !is_public_ietf_protocol_assignment(value, segments)
    {
        AddressScope::ProtocolAssignment
    } else if matches!(segments, [0x2002, _, _, _, _, _, _, _]) {
        AddressScope::SixToFour
    } else if matches!(segments, [0x2001, 0x0db8, _, _, _, _, _, _])
        || (segments[0] == 0x3fff && (segments[1] & 0xf000) == 0)
    {
        AddressScope::Documentation
    } else if segments[0] == 0x5f00 {
        AddressScope::SegmentRouting
    } else if (segments[0] & 0xfe00) == 0xfc00 {
        AddressScope::UniqueLocal
    } else if (segments[0] & 0xffc0) == 0xfe80 {
        AddressScope::LinkLocal
    } else if (segments[0] & 0xffc0) == 0xfec0 {
        AddressScope::SiteLocal
    } else if (segments[0] & 0xff00) == 0xff00 {
        AddressScope::Multicast
    } else if (segments[0] & 0xe000) == 0x2000 {
        // Only IANA Global Unicast (2000::/3, after special-use exclusions above)
        // and public-IPv4 NAT64 (64:ff9b::/96) are publicly routable.
        AddressScope::Public
    } else {
        AddressScope::Reserved
    }
}

fn is_public_ietf_protocol_assignment(value: u128, segments: [u16; 8]) -> bool {
    const PCP_ANYCAST: u128 = 0x2001_0001_0000_0000_0000_0000_0000_0001;
    const TURN_ANYCAST: u128 = 0x2001_0001_0000_0000_0000_0000_0000_0002;
    const DNS_SD_ANYCAST: u128 = 0x2001_0001_0000_0000_0000_0000_0000_0003;

    matches!(value, PCP_ANYCAST | TURN_ANYCAST | DNS_SD_ANYCAST)
        || matches!(segments, [0x2001, 3, _, _, _, _, _, _])
        || matches!(segments, [0x2001, 4, 0x112, _, _, _, _, _])
        || matches!(
            segments,
            [0x2001, second, _, _, _, _, _, _] if (0x20..=0x3f).contains(&second)
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::operation::CancelReason;
    use std::collections::{HashMap, VecDeque};
    use std::future::{pending, poll_fn};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    const PUBLIC_V4: &str = "93.184.216.34";
    const PARTIAL_ICON_RESPONSE: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{";

    struct FakeResolver {
        answers: HashMap<String, Vec<SocketAddr>>,
        calls: Vec<String>,
    }

    impl FakeResolver {
        fn new(answers: impl IntoIterator<Item = (&'static str, Vec<SocketAddr>)>) -> Self {
            Self {
                answers: answers
                    .into_iter()
                    .map(|(host, addresses)| (host.to_owned(), addresses))
                    .collect(),
                calls: Vec::new(),
            }
        }
    }

    impl AddressResolver for FakeResolver {
        async fn resolve(
            &mut self,
            host: &str,
            _port: u16,
            _timeout: Duration,
        ) -> io::Result<Vec<SocketAddr>> {
            self.calls.push(host.to_owned());
            self.answers
                .get(host)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing fake DNS answer"))
        }
    }

    struct FakeBody(VecDeque<Vec<u8>>);

    impl HttpBody for FakeBody {
        async fn next_chunk(&mut self) -> Result<Option<BodyChunk>, BodyChunkError> {
            Ok(self.0.pop_front().map(|bytes| Box::new(bytes) as BodyChunk))
        }
    }

    struct FakeTransport {
        responses: VecDeque<HttpResponse<FakeBody>>,
        calls: Vec<String>,
        preserve_missing_peer_addr: bool,
    }

    impl FakeTransport {
        fn new(responses: impl IntoIterator<Item = HttpResponse<FakeBody>>) -> Self {
            Self {
                responses: responses.into_iter().collect(),
                calls: Vec::new(),
                preserve_missing_peer_addr: false,
            }
        }

        fn preserving_missing_peer_addr(
            responses: impl IntoIterator<Item = HttpResponse<FakeBody>>,
        ) -> Self {
            Self {
                responses: responses.into_iter().collect(),
                calls: Vec::new(),
                preserve_missing_peer_addr: true,
            }
        }
    }

    impl HttpTransport for FakeTransport {
        type Body = FakeBody;

        async fn get(
            &mut self,
            request: ApprovedHop<'_>,
        ) -> Result<HttpResponse<Self::Body>, NetworkError> {
            self.calls.push(request.url.as_str().to_owned());
            let mut response =
                self.responses
                    .pop_front()
                    .ok_or_else(|| NetworkError::TransportRequest {
                        endpoint: request.endpoint.clone(),
                    })?;
            if response.peer_addr.is_none() && !self.preserve_missing_peer_addr {
                response.peer_addr = request.addresses.first().copied();
            }
            Ok(response)
        }
    }

    fn response(status: u16, location: Option<&str>, body: &[u8]) -> HttpResponse<FakeBody> {
        HttpResponse {
            status,
            location: location.map(str::to_owned),
            content_length: Some(body.len() as u64),
            peer_addr: None,
            body: FakeBody(VecDeque::from([body.to_vec()])),
        }
    }

    fn socket(address: &str) -> SocketAddr {
        SocketAddr::new(address.parse().expect("valid test IP address"), 443)
    }

    fn public_policy(max_redirects: usize, max_body_bytes: usize) -> NetworkPolicy {
        NetworkPolicy {
            authorization: NetworkAuthorization::PublicOnly,
            max_redirects,
            connect_timeout: Duration::from_secs(1),
            per_hop_timeout: Duration::from_secs(2),
            workflow_timeout: Duration::from_secs(5),
            max_body_bytes: Some(max_body_bytes),
            max_body_limit_id: "test_body_bytes",
        }
    }

    fn loopback_policy(per_hop_timeout: Duration) -> NetworkPolicy {
        NetworkPolicy {
            authorization: NetworkAuthorization::PrivateAllowed,
            per_hop_timeout,
            workflow_timeout: per_hop_timeout,
            ..public_policy(0, 2)
        }
    }

    #[test]
    fn configures_the_production_resolver_for_bounded_uncached_lookups() {
        let mut options = ResolverOpts::default();

        configure_resolver_options(&mut options);

        assert_eq!(options.attempts, 0);
        assert_eq!(options.cache_size, 0);
        assert_eq!(options.max_active_requests, 1);
        assert_eq!(options.num_concurrent_reqs, 1);
        assert_eq!(options.ip_strategy, LookupIpStrategy::Ipv4AndIpv6);
    }

    #[test]
    fn lookup_timeout_cancels_the_entire_pending_lookup() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("test runtime");

        let error = runtime
            .block_on(with_lookup_timeout(
                Duration::ZERO,
                std::future::pending::<io::Result<()>>(),
            ))
            .expect_err("a pending lookup must respect the outer timeout");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn cancelled_dns_drops_the_pending_lookup_before_transport() {
        struct StalledResolver<'a> {
            control: &'a OperationControl,
            dropped: &'a AtomicBool,
        }

        struct MarkDropped<'a>(&'a AtomicBool);
        impl Drop for MarkDropped<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        impl AddressResolver for StalledResolver<'_> {
            async fn resolve(
                &mut self,
                _host: &str,
                _port: u16,
                timeout: Duration,
            ) -> io::Result<Vec<SocketAddr>> {
                let _mark_dropped = MarkDropped(self.dropped);
                self.control.cancel();
                with_lookup_timeout(timeout, pending()).await
            }
        }

        let control = OperationControl::new();
        let dropped = AtomicBool::new(false);
        let mut transport = FakeTransport::new([]);
        let error = fetch_http_body_with(
            "https://icons.example/icons.json",
            public_policy(0, 4),
            &control,
            &mut StalledResolver {
                control: &control,
                dropped: &dropped,
            },
            &mut transport,
        )
        .unwrap_err();

        assert_cancelled(error, CancelReason::Requested);
        assert!(dropped.load(Ordering::Acquire));
        assert!(transport.calls.is_empty());
    }

    #[test]
    fn ready_dns_error_keeps_precedence_over_concurrent_cancellation() {
        struct FailingResolver<'a>(&'a OperationControl);

        impl AddressResolver for FailingResolver<'_> {
            async fn resolve(
                &mut self,
                _host: &str,
                _port: u16,
                _timeout: Duration,
            ) -> io::Result<Vec<SocketAddr>> {
                self.0.cancel();
                Err(io::ErrorKind::NotFound.into())
            }
        }

        let control = OperationControl::new();
        let mut transport = FakeTransport::new([]);
        let error = fetch_http_body_with(
            "https://icons.example/icons.json",
            public_policy(0, 4),
            &control,
            &mut FailingResolver(&control),
            &mut transport,
        )
        .unwrap_err();

        assert!(matches!(error, NetworkError::Resolve { source, .. }
            if source.kind() == io::ErrorKind::NotFound));
        assert!(transport.calls.is_empty());
    }

    struct CancellingTransport<'a>(&'a OperationControl, CancelReason);

    struct CancellingBody<'a> {
        control: &'a OperationControl,
        reason: CancelReason,
        response: reqwest::Response,
        received_prefix: bool,
    }

    impl<'a> HttpTransport for CancellingTransport<'a> {
        type Body = CancellingBody<'a>;

        async fn get(
            &mut self,
            request: ApprovedHop<'_>,
        ) -> Result<HttpResponse<Self::Body>, NetworkError> {
            let HttpResponse {
                status,
                location,
                content_length,
                peer_addr,
                body,
            } = ReqwestTransport::default().get(request).await?;
            Ok(HttpResponse {
                status,
                location,
                content_length,
                peer_addr,
                body: CancellingBody {
                    control: self.0,
                    reason: self.1,
                    response: body,
                    received_prefix: false,
                },
            })
        }
    }

    impl HttpBody for CancellingBody<'_> {
        async fn next_chunk(&mut self) -> Result<Option<BodyChunk>, BodyChunkError> {
            let chunk = if self.received_prefix {
                let mut next = pin!(self.response.chunk());
                poll_fn(|cx| {
                    let result = next.as_mut().poll(cx);
                    if result.is_pending() {
                        match self.reason {
                            CancelReason::Requested => {
                                self.control.cancel();
                            }
                            CancelReason::DeadlineExceeded => {
                                self.control.set_deadline(Duration::ZERO);
                            }
                        }
                    }
                    result
                })
                .await?
            } else {
                self.response.chunk().await?
            };
            self.received_prefix |= chunk.as_ref().is_some_and(|bytes| !bytes.is_empty());
            Ok(chunk.map(|bytes| Box::new(bytes) as BodyChunk))
        }
    }

    #[test]
    fn cancelling_stalled_http_headers_and_body_closes_the_connection() {
        for (stall_in_body, reason) in [
            (false, CancelReason::Requested),
            (true, CancelReason::Requested),
            (true, CancelReason::DeadlineExceeded),
        ] {
            let control = OperationControl::new();
            let server_control = control.clone();
            let (url, server) = spawn_icon_server(move |mut stream| {
                if stall_in_body {
                    stream.write_all(PARTIAL_ICON_RESPONSE).unwrap();
                } else {
                    server_control.cancel();
                }
                assert_client_closed(stream);
            });
            let policy = loopback_policy(Duration::from_secs(30));

            let result = if stall_in_body {
                fetch_http_body_with(
                    &url,
                    policy,
                    &control,
                    &mut FakeResolver::new([]),
                    &mut CancellingTransport(&control, reason),
                )
            } else {
                SystemNetworkAcquirer::default().fetch(&url, policy, &control)
            };

            server.join().unwrap();
            assert_cancelled(result.unwrap_err(), reason);
        }
    }

    #[test]
    fn delayed_http_headers_and_body_complete_without_cancellation() {
        let (url, server) = spawn_icon_server(|mut stream| {
            let delay = CANCELLATION_POLL_INTERVAL * 2;
            thread::sleep(delay);
            stream.write_all(PARTIAL_ICON_RESPONSE).unwrap();
            thread::sleep(delay);
            stream.write_all(b"}").unwrap();
            assert_client_closed(stream);
        });

        let result = SystemNetworkAcquirer::default().fetch(
            &url,
            loopback_policy(Duration::from_secs(5)),
            &OperationControl::new(),
        );

        server.join().unwrap();
        assert_eq!(result.unwrap(), b"{}");
    }

    #[test]
    fn stalled_http_headers_and_body_keep_their_network_timeout_errors() {
        for stall_in_body in [false, true] {
            let (url, server) = spawn_icon_server(move |mut stream| {
                if stall_in_body {
                    stream.write_all(PARTIAL_ICON_RESPONSE).unwrap();
                }
                assert_client_closed(stream);
            });

            let result = SystemNetworkAcquirer::default().fetch(
                &url,
                loopback_policy(Duration::from_secs(1)),
                &OperationControl::new(),
            );

            server.join().unwrap();
            let error = result.unwrap_err();
            assert!(
                matches!(&error, NetworkError::TransportTimeout { .. }),
                "unexpected network timeout (stall_in_body={stall_in_body}): {error:?}"
            );
        }
    }

    #[test]
    fn dropped_http_connection_is_not_a_timeout() {
        for drop_in_body in [false, true] {
            let (url, server) = spawn_icon_server(move |mut stream| {
                if drop_in_body {
                    stream.write_all(PARTIAL_ICON_RESPONSE).unwrap();
                }
            });
            let result = SystemNetworkAcquirer::default().fetch(
                &url,
                loopback_policy(Duration::from_secs(5)),
                &OperationControl::new(),
            );
            server.join().unwrap();
            let error = result.unwrap_err();
            assert!(
                matches!(
                    (drop_in_body, &error),
                    (false, NetworkError::TransportRequest { .. })
                        | (true, NetworkError::BodyRead { .. })
                ),
                "unexpected error on dropped connection (drop_in_body={drop_in_body}): {error:?}"
            );
        }
    }

    fn spawn_icon_server(
        serve: impl FnOnce(TcpStream) + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/icons.json", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            serve(accept_icon_request(&listener));
            let duplicate = listener.accept();
            assert!(
                matches!(&duplicate, Err(error) if error.kind() == io::ErrorKind::WouldBlock),
                "expected a single icon request, got {duplicate:?}"
            );
        });
        (url, server)
    }

    fn accept_icon_request(listener: &TcpListener) -> TcpStream {
        let fixture_timeout = Duration::from_secs(5);
        let deadline = Instant::now() + fixture_timeout;
        listener.set_nonblocking(true).unwrap();
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for icon request"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept icon request: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(fixture_timeout)).unwrap();
        stream.set_write_timeout(Some(fixture_timeout)).unwrap();
        let mut request = BufReader::new(&mut stream);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        assert!(
            line.starts_with("GET /icons.json "),
            "unexpected request {line:?}"
        );
        while line != "\r\n" {
            line.clear();
            assert_ne!(request.read_line(&mut line).unwrap(), 0);
        }
        stream
    }

    fn assert_client_closed(mut stream: TcpStream) {
        match stream.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) => {}
            result => panic!("client did not close the connection: {result:?}"),
        }
    }

    fn assert_cancelled(error: NetworkError, reason: CancelReason) {
        assert!(
            matches!(&error, NetworkError::Cancelled(cancelled)
                if cancelled.reason == reason && cancelled.phase == OperationPhase::Admission),
            "expected {reason:?} cancellation at admission, got {error:?}"
        );
    }

    #[test]
    fn rejects_credentials_without_echoing_them() {
        let error =
            parse_and_validate_url("https://alice:secret@example.com/icons.json?token=private")
                .expect_err("credentials must be rejected");

        let message = error.to_string();
        assert!(matches!(error, NetworkError::CredentialsNotAllowed { .. }));
        assert_eq!(
            message,
            "network URL credentials are not allowed for https://example.com"
        );
        assert!(!message.contains("alice"));
        assert!(!message.contains("secret"));
        assert!(!message.contains("icons.json"));
        assert!(!message.contains("token"));
    }

    #[test]
    fn sanitized_endpoint_omits_path_query_fragment_and_credentials() {
        let url =
            Url::parse("https://alice:secret@example.com:8443/a/b?token=private#fragment").unwrap();
        let endpoint = SanitizedEndpoint::from_url(&url).unwrap();

        assert_eq!(endpoint.as_str(), "https://example.com:8443");

        let ipv6 = Url::parse("http://[2001:db8::1]:8080/private").unwrap();
        assert_eq!(
            SanitizedEndpoint::from_url(&ipv6).unwrap().as_str(),
            "http://[2001:db8::1]:8080"
        );
    }

    #[test]
    fn classifies_ipv4_special_ranges_from_the_iana_snapshot() {
        let cases = [
            ("93.184.216.34", AddressScope::Public),
            ("0.0.0.0", AddressScope::Unspecified),
            ("0.1.2.3", AddressScope::ThisNetwork),
            ("10.0.0.1", AddressScope::Private),
            ("100.64.0.1", AddressScope::Shared),
            ("127.0.0.1", AddressScope::Loopback),
            ("169.254.1.1", AddressScope::LinkLocal),
            ("172.31.255.255", AddressScope::Private),
            ("192.0.0.8", AddressScope::ProtocolAssignment),
            ("192.0.0.9", AddressScope::Public),
            ("192.0.0.10", AddressScope::Public),
            ("192.0.2.1", AddressScope::Documentation),
            ("192.88.99.1", AddressScope::Deprecated),
            ("192.168.1.1", AddressScope::Private),
            ("198.18.0.1", AddressScope::Benchmarking),
            ("198.51.100.1", AddressScope::Documentation),
            ("203.0.113.1", AddressScope::Documentation),
            ("224.0.0.1", AddressScope::Multicast),
            ("240.0.0.1", AddressScope::Reserved),
            ("255.255.255.255", AddressScope::Broadcast),
        ];

        for (address, expected) in cases {
            assert_eq!(
                classify_address(address.parse().unwrap()),
                expected,
                "{address}"
            );
        }
    }

    #[test]
    fn classifies_ipv6_special_ranges_from_the_iana_snapshot() {
        let cases = [
            ("2606:4700:4700::1111", AddressScope::Public),
            ("::", AddressScope::Unspecified),
            ("::1", AddressScope::Loopback),
            ("::127.0.0.1", AddressScope::Deprecated),
            ("::169.254.169.254", AddressScope::Deprecated),
            ("::93.184.216.34", AddressScope::Deprecated),
            ("::ffff:127.0.0.1", AddressScope::Ipv4Mapped),
            ("::ffff:0:127.0.0.1", AddressScope::Reserved),
            ("::ffff:0:169.254.169.254", AddressScope::Reserved),
            ("64:ff9b::93.184.216.34", AddressScope::Public),
            ("64:ff9b::169.254.169.254", AddressScope::LinkLocal),
            ("64:ff9b::127.0.0.1", AddressScope::Loopback),
            ("64:ff9b::10.0.0.1", AddressScope::Private),
            ("64:ff9b::1", AddressScope::ThisNetwork),
            ("64:ff9b::", AddressScope::Unspecified),
            ("64:ff9b::224.0.0.1", AddressScope::Multicast),
            ("64:ff9b:0:1::1", AddressScope::Reserved),
            ("64:ff9b:1::1", AddressScope::TranslationLocal),
            ("100::1", AddressScope::DiscardOnly),
            ("100:0:0:1::1", AddressScope::Dummy),
            ("1000::1", AddressScope::Reserved),
            ("2001::1", AddressScope::ProtocolAssignment),
            ("2001:1::1", AddressScope::Public),
            ("2001:1::2", AddressScope::Public),
            ("2001:1::3", AddressScope::Public),
            ("2001:2::1", AddressScope::Benchmarking),
            ("2001:2:1::1", AddressScope::ProtocolAssignment),
            ("2001:3::1", AddressScope::Public),
            ("2001:4:112::1", AddressScope::Public),
            ("2001:10::1", AddressScope::Deprecated),
            ("2001:20::1", AddressScope::Public),
            ("2001:30::1", AddressScope::Public),
            ("2001:db8::1", AddressScope::Documentation),
            ("2002::1", AddressScope::SixToFour),
            ("3fff::1", AddressScope::Documentation),
            ("3fff:1000::1", AddressScope::Public),
            ("4000::1", AddressScope::Reserved),
            ("5f00::1", AddressScope::SegmentRouting),
            ("fc00::1", AddressScope::UniqueLocal),
            ("fe00::1", AddressScope::Reserved),
            ("fe80::1", AddressScope::LinkLocal),
            ("fec0::1", AddressScope::SiteLocal),
            ("ff02::1", AddressScope::Multicast),
        ];

        for (address, expected) in cases {
            assert_eq!(
                classify_address(address.parse().unwrap()),
                expected,
                "{address}"
            );
        }
    }

    #[test]
    fn rejects_public_to_private_redirect_before_the_second_request() {
        let mut resolver = FakeResolver::new([
            ("public.example", vec![socket(PUBLIC_V4)]),
            ("private.example", vec![socket("10.0.0.7")]),
        ]);
        let mut transport = FakeTransport::new([
            response(302, Some("https://private.example/icons.json"), b""),
            response(200, None, br#"{"icons":{}}"#),
        ]);

        let error = fetch_http_body_with(
            "https://public.example/start",
            public_policy(5, 1024),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect_err("private redirect target must be rejected");

        assert!(matches!(
            error,
            NetworkError::PrivateAuthorizationRequired {
                scope: AddressScope::Private,
                ..
            }
        ));
        assert_eq!(resolver.calls, ["public.example", "private.example"]);
        assert_eq!(transport.calls, ["https://public.example/start"]);
    }

    #[test]
    fn applies_one_redirect_cap_to_the_whole_request() {
        let mut resolver = FakeResolver::new([
            ("one.example", vec![socket(PUBLIC_V4)]),
            ("two.example", vec![socket(PUBLIC_V4)]),
        ]);
        let mut transport = FakeTransport::new([
            response(301, Some("https://two.example/next"), b""),
            response(308, Some("https://one.example/end"), b""),
        ]);

        let error = fetch_http_body_with(
            "https://one.example/start",
            public_policy(1, 1024),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect_err("the second redirect must exceed the shared cap");

        assert!(matches!(
            error,
            NetworkError::TooManyRedirects {
                max_redirects: 1,
                ..
            }
        ));
        assert_eq!(transport.calls.len(), 2);
    }

    #[test]
    fn recognizes_only_fetch_redirect_statuses() {
        for status in [301, 302, 303, 307, 308] {
            assert!(is_redirect_status(status), "{status}");
        }
        for status in [200, 300, 304, 305, 306, 309, 400] {
            assert!(!is_redirect_status(status), "{status}");
        }
    }

    #[test]
    fn detects_a_redirect_loop_before_repeating_transport() {
        let mut resolver = FakeResolver::new([("one.example", vec![socket(PUBLIC_V4)])]);
        let mut transport = FakeTransport::new([response(302, Some("/start"), b"")]);

        let error = fetch_http_body_with(
            "https://one.example/start",
            public_policy(5, 1024),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect_err("the initial URL must not be revisited");

        assert!(matches!(error, NetworkError::RedirectLoop { .. }));
        assert_eq!(transport.calls, ["https://one.example/start"]);
    }

    #[test]
    fn resolves_relative_redirects_with_url_join() {
        let mut resolver = FakeResolver::new([("cdn.example", vec![socket(PUBLIC_V4)])]);
        let mut transport = FakeTransport::new([
            response(307, Some("../icons.json?token=kept"), b""),
            response(200, None, br#"{"icons":{}}"#),
        ]);

        let body = fetch_http_body_with(
            "https://cdn.example/packages/v1/start",
            public_policy(3, 1024),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .unwrap();

        assert_eq!(body, br#"{"icons":{}}"#);
        assert_eq!(
            transport.calls,
            [
                "https://cdn.example/packages/v1/start",
                "https://cdn.example/packages/icons.json?token=kept",
            ]
        );
    }

    #[test]
    fn rejects_mixed_public_and_private_dns_before_transport() {
        let mut resolver = FakeResolver::new([(
            "mixed.example",
            vec![socket(PUBLIC_V4), socket("127.0.0.1")],
        )]);
        let mut transport = FakeTransport::new([]);

        let error = fetch_http_body_with(
            "https://mixed.example/icons.json",
            public_policy(3, 1024),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect_err("mixed-scope DNS must reject the entire hop");

        assert!(matches!(
            error,
            NetworkError::PrivateAuthorizationRequired {
                scope: AddressScope::Loopback,
                ..
            }
        ));
        assert!(transport.calls.is_empty());
    }

    #[test]
    fn reads_only_one_byte_beyond_the_body_limit() {
        let mut resolver = FakeResolver::new([("cdn.example", vec![socket(PUBLIC_V4)])]);
        for tail in [b"34".as_slice(), b"345"] {
            let mut response = response(200, None, b"");
            response.content_length = None;
            response.body = FakeBody(VecDeque::from([b"12".to_vec(), Vec::new(), tail.to_vec()]));
            let mut transport = FakeTransport::new([response]);

            let result = fetch_http_body_with(
                "https://cdn.example/icons.json",
                public_policy(0, 4),
                &OperationControl::new(),
                &mut resolver,
                &mut transport,
            );

            if tail.len() == 2 {
                assert_eq!(result.unwrap(), b"1234");
            } else {
                assert!(matches!(
                    result.unwrap_err(),
                    NetworkError::BodyTooLarge {
                        max_body_bytes: 4,
                        limit: "test_body_bytes",
                        ..
                    }
                ));
            }
        }
    }

    #[test]
    fn supports_an_explicitly_unbounded_trusted_body_policy() {
        let mut resolver = FakeResolver::new([("cdn.example", vec![socket(PUBLIC_V4)])]);
        let body = vec![b'x'; 3 * 8 * 1024 + 17];
        let mut response = response(200, None, &body);
        response.content_length = None;
        let mut transport = FakeTransport::new([response]);
        let mut policy = public_policy(0, 1);
        policy.max_body_bytes = None;

        let actual = fetch_http_body_with(
            "https://cdn.example/icons.json",
            policy,
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect("the trusted unbounded policy should stream the complete body");

        assert_eq!(actual, body);
    }

    #[test]
    fn classifies_network_failures_for_stable_exit_codes() {
        let endpoint = SanitizedEndpoint("https://example.com".to_owned());

        assert!(
            NetworkError::TransportTimeout {
                endpoint: endpoint.clone()
            }
            .is_operational()
        );
        assert!(
            NetworkError::MissingPeerAddress {
                endpoint: endpoint.clone(),
            }
            .is_operational()
        );
        assert!(
            NetworkError::InsecureRedirectDowngrade {
                from: endpoint.clone(),
                to: SanitizedEndpoint("http://example.com".to_owned()),
            }
            .is_operational()
        );
        assert!(
            NetworkError::HttpStatus {
                endpoint: endpoint.clone(),
                status: 503,
            }
            .is_operational()
        );
        assert!(
            !NetworkError::ForbiddenAddress {
                endpoint: endpoint.clone(),
                address: "127.0.0.1".parse().unwrap(),
                scope: AddressScope::Loopback,
            }
            .is_operational()
        );
        assert!(
            NetworkError::TooManyRedirects {
                endpoint,
                max_redirects: 3,
            }
            .is_operational()
        );
    }

    #[test]
    fn private_authorization_allows_loopback_but_not_multicast() {
        let policy = NetworkPolicy {
            authorization: NetworkAuthorization::PrivateAllowed,
            max_redirects: 0,
            connect_timeout: Duration::from_secs(1),
            per_hop_timeout: Duration::from_secs(2),
            workflow_timeout: Duration::from_secs(5),
            max_body_bytes: Some(32),
            max_body_limit_id: "test_body_bytes",
        };
        let mut resolver = FakeResolver::new([]);
        let mut transport = FakeTransport::new([response(200, None, br#"{"icons":{}}"#)]);

        let body = fetch_http_body_with(
            "http://127.0.0.1:8080/icons.json",
            policy,
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .unwrap();
        assert_eq!(body, br#"{"icons":{}}"#);

        let mut transport = FakeTransport::new([]);
        let error = fetch_http_body_with(
            "http://224.0.0.1/icons.json",
            policy,
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect_err("multicast is not a private unicast destination");
        assert!(matches!(
            error,
            NetworkError::ForbiddenAddress {
                scope: AddressScope::Multicast,
                ..
            }
        ));
    }

    #[test]
    fn rejects_ipv6_nat64_and_translation_ssrf_targets_under_public_policy() {
        let blocked_cases = [
            ("64:ff9b::169.254.169.254", AddressScope::LinkLocal, true),
            ("64:ff9b::127.0.0.1", AddressScope::Loopback, true),
            ("64:ff9b::10.0.0.1", AddressScope::Private, true),
            ("64:ff9b::1", AddressScope::ThisNetwork, false),
            ("::127.0.0.1", AddressScope::Deprecated, false),
            ("::169.254.169.254", AddressScope::Deprecated, false),
            ("::ffff:0:127.0.0.1", AddressScope::Reserved, false),
            ("::ffff:0:169.254.169.254", AddressScope::Reserved, false),
            ("1000::1", AddressScope::Reserved, false),
            ("4000::1", AddressScope::Reserved, false),
        ];

        for (address, expected_scope, requires_private) in blocked_cases {
            let mut resolver = FakeResolver::new([("ssrf.example", vec![socket(address)])]);
            let mut transport = FakeTransport::new([]);
            let error = match fetch_http_body_with(
                "https://ssrf.example/icons.json",
                public_policy(0, 64),
                &OperationControl::new(),
                &mut resolver,
                &mut transport,
            ) {
                Ok(_) => panic!("{address} must be blocked under PublicOnly"),
                Err(error) => error,
            };

            if requires_private {
                assert!(
                    matches!(
                        error,
                        NetworkError::PrivateAuthorizationRequired { scope, .. }
                            if scope == expected_scope
                    ),
                    "{address}: expected PrivateAuthorizationRequired({expected_scope}), got {error:?}"
                );
            } else {
                assert!(
                    matches!(
                        error,
                        NetworkError::ForbiddenAddress { scope, .. }
                            if scope == expected_scope
                    ),
                    "{address}: expected ForbiddenAddress({expected_scope}), got {error:?}"
                );
            }
            assert!(
                transport.calls.is_empty(),
                "{address} must never reach transport"
            );
        }

        let mut resolver =
            FakeResolver::new([("nat64.example", vec![socket("64:ff9b::93.184.216.34")])]);
        let mut transport = FakeTransport::new([response(200, None, br#"{"icons":{}}"#)]);
        let body = fetch_http_body_with(
            "https://nat64.example/icons.json",
            public_policy(0, 64),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect("public-IPv4 NAT64 target must be allowed under PublicOnly");
        assert_eq!(body, br#"{"icons":{}}"#);
    }

    #[test]
    fn rejects_missing_peer_address_fail_closed() {
        let endpoint = SanitizedEndpoint("https://cdn.example".to_owned());
        let approved = [socket(PUBLIC_V4)];

        let missing_err = validate_peer(&endpoint, &approved, None)
            .expect_err("missing peer address must fail closed");
        assert!(matches!(
            missing_err,
            NetworkError::MissingPeerAddress { ref endpoint } if endpoint.as_str() == "https://cdn.example"
        ));

        let unapproved_err = validate_peer(&endpoint, &approved, Some(socket("10.0.0.1")))
            .expect_err("unapproved peer address must be rejected");
        assert!(matches!(
            unapproved_err,
            NetworkError::UnapprovedPeer { address, .. } if address == socket("10.0.0.1")
        ));

        let mut resolver = FakeResolver::new([("cdn.example", vec![socket(PUBLIC_V4)])]);
        let mut transport =
            FakeTransport::preserving_missing_peer_addr([response(200, None, br#"{"icons":{}}"#)]);
        let error = fetch_http_body_with(
            "https://cdn.example/icons.json",
            public_policy(0, 64),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect_err("transport response without peer address must be rejected");
        assert!(matches!(error, NetworkError::MissingPeerAddress { .. }));
    }

    #[test]
    fn rejects_https_to_http_redirect_downgrade() {
        let mut resolver = FakeResolver::new([
            ("secure.example", vec![socket(PUBLIC_V4)]),
            ("insecure.example", vec![socket(PUBLIC_V4)]),
        ]);
        let mut transport = FakeTransport::new([
            response(
                302,
                Some("http://insecure.example/icons.json?secret=1"),
                b"",
            ),
            response(200, None, br#"{"icons":{}}"#),
        ]);

        let error = fetch_http_body_with(
            "https://secure.example/start?token=abc",
            public_policy(5, 1024),
            &OperationControl::new(),
            &mut resolver,
            &mut transport,
        )
        .expect_err("HTTPS to HTTP redirect downgrade must be rejected");

        assert!(matches!(
            &error,
            NetworkError::InsecureRedirectDowngrade { from, to }
                if from.as_str() == "https://secure.example"
                    && to.as_str() == "http://insecure.example"
        ));
        let message = error.to_string();
        assert!(!message.contains("secret"));
        assert!(!message.contains("token"));
        assert_eq!(resolver.calls, ["secure.example"]);
        assert_eq!(transport.calls, ["https://secure.example/start?token=abc"]);
    }

    #[test]
    fn allows_non_downgrading_redirect_scheme_transitions() {
        let cases = [
            ("http://one.example/start", "http://two.example/icons.json"),
            ("http://one.example/start", "https://two.example/icons.json"),
            (
                "https://one.example/start",
                "https://two.example/icons.json",
            ),
        ];

        for (start, target) in cases {
            let mut resolver = FakeResolver::new([
                ("one.example", vec![socket(PUBLIC_V4)]),
                ("two.example", vec![socket(PUBLIC_V4)]),
            ]);
            let mut transport = FakeTransport::new([
                response(302, Some(target), b""),
                response(200, None, br#"{"icons":{}}"#),
            ]);

            let body = fetch_http_body_with(
                start,
                public_policy(3, 1024),
                &OperationControl::new(),
                &mut resolver,
                &mut transport,
            )
            .unwrap_or_else(|error| {
                panic!("redirect {start} -> {target} must be permitted: {error:?}")
            });
            assert_eq!(body, br#"{"icons":{}}"#);
            assert_eq!(transport.calls, [start, target]);
        }
    }

    #[test]
    fn fetches_without_panicking_inside_current_thread_and_multi_thread_tokio_runtimes() {
        let runtimes = [
            (
                "current_thread",
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("current-thread runtime"),
            ),
            (
                "multi_thread",
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("multi-thread runtime"),
            ),
        ];

        for (kind, runtime) in runtimes {
            runtime.block_on(async {
                let (url, server) = spawn_icon_server(|mut stream| {
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                        )
                        .unwrap();
                });

                let mut acquirer = SystemNetworkAcquirer::default();
                let body = acquirer
                    .fetch(
                        &url,
                        loopback_policy(Duration::from_secs(5)),
                        &OperationControl::new(),
                    )
                    .unwrap_or_else(|error| {
                        panic!("fetch inside {kind} Tokio runtime failed: {error:?}")
                    });
                assert_eq!(body, b"{}");
                server.join().unwrap();

                let mut resolver = FakeResolver::new([("cdn.example", vec![socket(PUBLIC_V4)])]);
                let mut transport = FakeTransport::new([response(200, None, br#"{"icons":{}}"#)]);
                let resolved_body = fetch_http_body_with(
                    "https://cdn.example/icons.json",
                    public_policy(0, 64),
                    &OperationControl::new(),
                    &mut resolver,
                    &mut transport,
                )
                .unwrap_or_else(|error| {
                    panic!("resolved fetch inside {kind} Tokio runtime failed: {error:?}")
                });
                assert_eq!(resolved_body, br#"{"icons":{}}"#);
                assert_eq!(resolver.calls, ["cdn.example"]);

                // Verify dropping SystemNetworkAcquirer inside an active Tokio runtime
                // also succeeds without panicking.
                drop(acquirer);
            });
        }
    }

    #[test]
    fn reuses_reqwest_client_when_dns_answers_reorder_and_rebuilds_on_change_or_cap() {
        let mut transport = ReqwestTransport::default();
        let addr_a = socket("93.184.216.34");
        let addr_b = socket("93.184.216.35");
        let addr_c = socket("93.184.216.36");
        let url = Url::parse("https://cdn.example/icons.json").unwrap();
        let endpoint = SanitizedEndpoint::from_url(&url).unwrap();
        let connect_timeout = Duration::from_secs(1);

        fn make_hop<'a>(
            url: &'a Url,
            endpoint: &'a SanitizedEndpoint,
            dns_name: &'a str,
            addresses: &'a [SocketAddr],
            connect_timeout: Duration,
        ) -> ApprovedHop<'a> {
            ApprovedHop {
                url,
                endpoint,
                dns_name: Some(dns_name),
                addresses,
                connect_timeout,
                timeout: Duration::from_secs(2),
            }
        }

        transport
            .client_for(&make_hop(
                &url,
                &endpoint,
                "cdn.example",
                &[addr_a, addr_b],
                connect_timeout,
            ))
            .unwrap();
        assert_eq!(transport.rebuild_count, 1);
        assert_eq!(transport.seen_host_addresses.len(), 1);

        // Reordered and duplicated DNS answers for the same host must reuse the client.
        transport
            .client_for(&make_hop(
                &url,
                &endpoint,
                "CDN.EXAMPLE",
                &[addr_b, addr_a, addr_b],
                connect_timeout,
            ))
            .unwrap();
        assert_eq!(transport.rebuild_count, 1);
        assert_eq!(transport.seen_host_addresses.len(), 1);

        // Changing the resolved IP set for the same host must rebuild the client.
        transport
            .client_for(&make_hop(
                &url,
                &endpoint,
                "cdn.example",
                &[addr_a, addr_c],
                connect_timeout,
            ))
            .unwrap();
        assert_eq!(transport.rebuild_count, 2);
        assert_eq!(transport.seen_host_addresses.len(), 1);

        // Fill up to MAX_SEEN_HOST_ADDRESSES distinct hosts without triggering extra rebuilds.
        let mut transport = ReqwestTransport::default();
        for index in 0..MAX_SEEN_HOST_ADDRESSES {
            let host = format!("host-{index}.example");
            transport
                .client_for(&make_hop(
                    &url,
                    &endpoint,
                    &host,
                    &[addr_a, addr_b],
                    connect_timeout,
                ))
                .unwrap();
        }
        assert_eq!(transport.rebuild_count, 1);
        assert_eq!(transport.seen_host_addresses.len(), MAX_SEEN_HOST_ADDRESSES);

        // Revisiting an existing host at capacity with reordered IPs must not rebuild.
        transport
            .client_for(&make_hop(
                &url,
                &endpoint,
                "host-0.example",
                &[addr_b, addr_a],
                connect_timeout,
            ))
            .unwrap();
        assert_eq!(transport.rebuild_count, 1);
        assert_eq!(transport.seen_host_addresses.len(), MAX_SEEN_HOST_ADDRESSES);

        // Exceeding MAX_SEEN_HOST_ADDRESSES with a new host must clear history and rebuild.
        transport
            .client_for(&make_hop(
                &url,
                &endpoint,
                "overflow.example",
                &[addr_a],
                connect_timeout,
            ))
            .unwrap();
        assert_eq!(transport.rebuild_count, 2);
        assert_eq!(transport.seen_host_addresses.len(), 1);
        assert!(
            transport
                .seen_host_addresses
                .contains_key("overflow.example")
        );
    }
}
