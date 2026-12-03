use crate::error::CliError;
use crate::input::{InputLimit, InputReadError, ObservedSize};
use crate::invocation::{IconFlagNames, ResolvedIconSources};
use crate::io::read_named_bytes_file_controlled;
use crate::resources::{ByteLedgerKind, CheckedBytes, CountLedgerKind, ResolvedResourcePolicy};
use crate::runtime::NetworkService;
use merman::svg::{IconPack, IconRegistry, IconRegistryBuilder, IconRegistryResourceLimitId};
#[cfg(feature = "network-icons")]
use merman_icon_fetch::{NetworkAuthorization, NetworkError, NetworkPolicy, SanitizedEndpoint};
use std::fs::{self, Metadata};
use std::path::{Component, Path, PathBuf};

const MAX_LOCAL_ICON_LINKS: usize = 16;

#[derive(Debug, Clone, Copy)]
struct IconPackBodyLimits {
    local: InputLimit,
    #[cfg(feature = "network-icons")]
    remote: InputLimit,
}

pub(super) fn load_icon_registry(
    icon_sources: &ResolvedIconSources,
    flags: IconFlagNames,
    resources: &ResolvedResourcePolicy,
    cwd: &Path,
    control: &merman::OperationControl,
    network: &mut NetworkService,
) -> Result<Option<IconRegistry>, CliError> {
    if icon_sources.packages.is_empty() && icon_sources.named_sources.is_empty() {
        return Ok(None);
    }

    validate_icon_source_count(icon_sources, resources)?;
    let icon_packs = resolve_icon_pack_sources(icon_sources, flags, cwd)?;
    let mut aggregate_bytes = resources.checked_bytes(ByteLedgerKind::AggregateIcons);
    let limits = resources.icons();
    #[cfg(feature = "network-icons")]
    let network_limits = resources.network();

    let mut builder = IconRegistryBuilder::new();
    let mut renderer_input_bytes = 0usize;

    for icon_pack in icon_packs {
        crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
        let renderer_input_remaining =
            renderer_icon_limit(IconRegistryResourceLimitId::MaxInputBytes)
                .checked_sub(renderer_input_bytes)
                .expect("source count and prior reads stay within the renderer input ceiling");
        let json = read_icon_pack_source(
            &icon_pack.source,
            IconPackBodyLimits {
                local: acquisition_body_limit(
                    limits.local_body_bytes,
                    crate::resources::CliResourceLimitId::MaxLocalIconBodyBytes.as_str(),
                ),
                #[cfg(feature = "network-icons")]
                remote: acquisition_body_limit(
                    limits.remote_body_bytes,
                    crate::resources::CliResourceLimitId::MaxRemoteIconBodyBytes.as_str(),
                ),
            },
            &mut aggregate_bytes,
            renderer_input_remaining,
            control,
            #[cfg(feature = "network-icons")]
            NetworkPolicy {
                authorization: network_authorization(
                    icon_sources.allow_network,
                    icon_sources.allow_private_network,
                ),
                max_redirects: network_limits.max_redirects,
                connect_timeout: network_limits.connect_timeout,
                per_hop_timeout: network_limits.per_hop_timeout,
                workflow_timeout: network_limits.workflow_timeout,
                max_body_bytes: None,
                max_body_limit_id: crate::resources::CliResourceLimitId::MaxRemoteIconBodyBytes
                    .as_str(),
            },
            network,
        )?;
        renderer_input_bytes = renderer_input_bytes
            .checked_add(json.len())
            .ok_or_else(|| {
                CliError::InvalidInput("renderer icon input accounting overflowed".to_string())
            })?;
        let label = icon_pack.diagnostic_label();
        let pack = match icon_pack.registration_name.as_deref() {
            Some(registration_name) => {
                IconPack::new(&json).with_registration_name(registration_name)
            }
            None => IconPack::new(&json),
        };
        builder = builder.add_pack(pack).map_err(|error| {
            icon_registry_error(
                format!("Invalid icon pack JSON for `{label}`: {error}"),
                error.kind(),
            )
        })?;
    }

    let registry = builder.build().map_err(|error| {
        icon_registry_error(
            format!("Invalid Iconify registry transaction: {error}"),
            error.kind(),
        )
    })?;
    Ok((!registry.is_empty()).then_some(registry))
}

fn icon_registry_error(message: String, kind: merman::svg::IconRegistryBuildErrorKind) -> CliError {
    if matches!(
        kind,
        merman::svg::IconRegistryBuildErrorKind::AllocationFailed
            | merman::svg::IconRegistryBuildErrorKind::ArithmeticOverflow
    ) {
        CliError::Internal(message)
    } else {
        CliError::InvalidInput(message)
    }
}

pub(super) struct ResolvedIconPackSource {
    registration_name: Option<String>,
    source: IconPackSource,
}

impl ResolvedIconPackSource {
    fn diagnostic_label(&self) -> String {
        self.source.diagnostic_label()
    }
}

enum IconPackSource {
    LocalPath(PathBuf),
    #[cfg(feature = "network-icons")]
    RemoteUrl {
        url: String,
        endpoint: SanitizedEndpoint,
    },
}

impl IconPackSource {
    fn diagnostic_label(&self) -> String {
        match self {
            Self::LocalPath(path) => format!("{path:?}"),
            #[cfg(feature = "network-icons")]
            Self::RemoteUrl { endpoint, .. } => endpoint.to_string(),
        }
    }
}

pub(crate) fn resolve_local_icon_paths(
    icon_sources: &ResolvedIconSources,
    cwd: &Path,
) -> Result<Vec<PathBuf>, CliError> {
    let mut paths = Vec::new();
    for pack in resolve_icon_pack_sources(icon_sources, icon_sources.flags, cwd)? {
        match pack.source {
            IconPackSource::LocalPath(path) => paths.push(path),
            #[cfg(feature = "network-icons")]
            IconPackSource::RemoteUrl { .. } => {}
        }
    }
    Ok(paths)
}

pub(crate) fn validate_icon_source_count(
    icon_sources: &ResolvedIconSources,
    resources: &ResolvedResourcePolicy,
) -> Result<(), CliError> {
    let total = icon_sources
        .packages
        .len()
        .checked_add(icon_sources.named_sources.len())
        .and_then(|count| u64::try_from(count).ok())
        .ok_or_else(|| CliError::InvalidInput("icon pack count overflow".to_string()))?;
    resources
        .checked_count(CountLedgerKind::IconPacks)
        .try_add(total)
        .map_err(resource_input_error)?;

    let renderer_max = IconRegistryResourceLimitId::MaxPacks.fixed_value();
    if total > renderer_max {
        return Err(CliError::InvalidInput(format!(
            "icon pack count {total} exceeds the {renderer_max}-pack renderer ceiling ({})",
            IconRegistryResourceLimitId::MaxPacks.stable_id()
        )));
    }
    Ok(())
}

fn resolve_icon_pack_sources(
    icon_sources: &ResolvedIconSources,
    flags: IconFlagNames,
    cwd: &Path,
) -> Result<Vec<ResolvedIconPackSource>, CliError> {
    let capacity = icon_sources
        .packages
        .len()
        .checked_add(icon_sources.named_sources.len())
        .ok_or_else(|| CliError::InvalidInput("icon pack count overflow".to_string()))?;
    let mut resolved = Vec::new();
    resolved.try_reserve_exact(capacity).map_err(|_| {
        CliError::InvalidInput("failed to allocate the resolved icon source list".to_string())
    })?;

    for raw_icon_pack in &icon_sources.packages {
        let icon_pack = raw_icon_pack.trim();
        let package = icon_pack.trim_end_matches('/');
        let fallback_to_package =
            package != icon_pack && valid_npm_package_name(package) && !looks_like_path(package);
        if (looks_like_path(icon_pack) || is_file_url(icon_pack))
            && let Some(path) = resolve_local_icon_pack(icon_pack, cwd, fallback_to_package)?
        {
            resolved.push(ResolvedIconPackSource {
                registration_name: None,
                source: IconPackSource::LocalPath(path),
            });
            continue;
        }

        let (package_name, prefix) = normalize_npm_icon_pack(icon_pack, flags.package)?;
        if let Some(path) = find_npm_icon_pack(&package_name, cwd)? {
            resolved.push(ResolvedIconPackSource {
                registration_name: Some(prefix),
                source: IconPackSource::LocalPath(path),
            });
            continue;
        }
        #[cfg(feature = "network-icons")]
        if icon_sources.allow_network {
            resolved.push(ResolvedIconPackSource {
                registration_name: Some(prefix),
                source: remote_source(&format!("https://unpkg.com/{package_name}/icons.json"))?,
            });
            continue;
        }
        return Err(missing_local_icon_pack_error(icon_pack, flags));
    }

    for named_source in &icon_sources.named_sources {
        let Some((prefix, source)) = named_source.split_once('#') else {
            return Err(CliError::InvalidInput(format!(
                "invalid {} value; expected prefix#URL or prefix#icons.json",
                flags.source
            )));
        };
        let prefix = prefix.trim();
        let source = source.trim();
        // This is acquisition-syntax validation, not a second Iconify identifier grammar. It
        // prevents a URL fragment from being misread as `prefix#local-path` and then echoed by a
        // filesystem diagnostic; the renderer builder remains the sole prefix-policy owner.
        if prefix.is_empty()
            || source.is_empty()
            || looks_like_path(prefix)
            || url_scheme(prefix).is_some()
        {
            return Err(CliError::InvalidInput(format!(
                "invalid {} value; expected a safe prefix and a URL or local JSON path",
                flags.source
            )));
        }
        resolved.push(ResolvedIconPackSource {
            registration_name: Some(prefix.to_string()),
            source: icon_pack_source_from_cli(source, cwd, flags)?,
        });
    }

    Ok(resolved)
}

fn missing_local_icon_pack_error(icon_pack: &str, flags: IconFlagNames) -> CliError {
    #[cfg(feature = "network-icons")]
    {
        CliError::InvalidInput(format!(
            "Icon pack `{icon_pack}` from {} was not found in node_modules or as a local JSON path. Install it locally or pass --allow-network to fetch it from unpkg.",
            flags.package
        ))
    }

    #[cfg(not(feature = "network-icons"))]
    {
        CliError::InvalidInput(format!(
            "Icon pack `{icon_pack}` from {} was not found in node_modules or as a local JSON path.\nhelp: {}",
            flags.package,
            network_icons_hint(flags)
        ))
    }
}

fn normalize_npm_icon_pack(icon_pack: &str, flag: &str) -> Result<(String, String), CliError> {
    let trimmed = icon_pack.trim();
    let normalized = trimmed.trim_end_matches('/');
    if !valid_npm_package_name(normalized) {
        if let Some(scheme) = url_scheme(trimmed) {
            let hint = local_colon_path_hint(trimmed, scheme);
            return Err(CliError::InvalidInput(format!(
                "invalid {flag} value; expected an npm package name or local JSON path{hint}"
            )));
        }
        return Err(CliError::InvalidInput(format!(
            "invalid {flag} value {normalized:?}; expected an npm package name or local JSON path"
        )));
    }
    let prefix = normalized.rsplit('/').next().unwrap_or(normalized).trim();
    if prefix.is_empty() || prefix.starts_with('@') {
        return Err(CliError::InvalidInput(format!(
            "invalid {flag} value {normalized:?}; expected an Iconify package such as @iconify-json/logos"
        )));
    }
    Ok((normalized.to_string(), prefix.to_string()))
}

fn find_npm_icon_pack(icon_pack: &str, cwd: &Path) -> Result<Option<PathBuf>, CliError> {
    validate_local_icon_path(cwd)?;
    for dir in cwd.ancestors() {
        let candidate = dir.join("node_modules").join(icon_pack).join("icons.json");
        if let Some((resolved, _)) = inspect_local_icon_path(&candidate)? {
            return Ok(Some(resolved));
        }
    }
    Ok(None)
}

fn icon_pack_source_from_cli(
    source: &str,
    cwd: &Path,
    #[cfg_attr(feature = "network-icons", allow(unused_variables))] flags: IconFlagNames,
) -> Result<IconPackSource, CliError> {
    if let Some(scheme) = url_scheme(source) {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            if !source[scheme.len()..].starts_with("://") {
                return Err(CliError::InvalidInput(format!(
                    "invalid remote icon pack URL{}",
                    local_colon_path_hint(source, scheme)
                )));
            }
            #[cfg(feature = "network-icons")]
            {
                return remote_source(source);
            }
            #[cfg(not(feature = "network-icons"))]
            {
                return Err(CliError::InvalidInput(format!(
                    "remote icon pack URLs require network icon support\nhelp: {}",
                    network_icons_hint(flags)
                )));
            }
        }
        if !scheme.eq_ignore_ascii_case("file") {
            let hint = local_colon_path_hint(source, scheme);
            return Err(CliError::InvalidInput(format!(
                "icon pack URL scheme {:?} is not supported; expected file, http, or https{hint}",
                scheme.to_ascii_lowercase()
            )));
        }
    }

    let path = resolve_local_icon_pack(source, cwd, false)?
        .expect("an explicit local icon pack must resolve or return an error");
    Ok(IconPackSource::LocalPath(path))
}

fn local_colon_path_hint(value: &str, scheme: &str) -> &'static str {
    if value[scheme.len()..].starts_with("://") {
        ""
    } else {
        "\nhelp: Prefix a local path containing ':' with './', for example `./brand:icons.json` or `brand#./brand:icons.json`."
    }
}

#[cfg(not(feature = "network-icons"))]
fn network_icons_hint(flags: IconFlagNames) -> String {
    format!(
        "run `cargo install merman-cli --locked --features network-icons`, use a prebuilt release binary, or pass {} prefix#icons.json for a local icon pack.",
        flags.source
    )
}

#[cfg(feature = "network-icons")]
fn remote_source(source: &str) -> Result<IconPackSource, CliError> {
    let url = url::Url::parse(source).map_err(|_| merman_icon_fetch::NetworkError::InvalidUrl)?;
    let endpoint = SanitizedEndpoint::from_url(&url)?;
    Ok(IconPackSource::RemoteUrl {
        url: url.into(),
        endpoint,
    })
}

fn inspect_local_icon_path(path: &Path) -> Result<Option<(PathBuf, Metadata)>, CliError> {
    validate_local_icon_path(path)?;
    let mut resolved = PathBuf::new();
    let mut remaining_links = MAX_LOCAL_ICON_LINKS;
    // Resolve a drive-relative Windows path using that drive's working directory.
    let mut components = path.components();
    if !path.is_absolute() {
        let base = if !path.has_root()
            && let Some(Component::Prefix(prefix)) = components.clone().next()
        {
            components.next();
            std::path::absolute(prefix.as_os_str())
        } else {
            std::env::current_dir()
        }
        .map_err(|source| icon_path_inspection_error(path, source))?;
        if walk_local_icon_path(&base, &mut resolved, &mut remaining_links)?.is_none() {
            return Ok(None);
        }
    }
    let metadata = walk_local_icon_path(components.as_path(), &mut resolved, &mut remaining_links)?;
    Ok(metadata.map(|metadata| (resolved, metadata)))
}

fn walk_local_icon_path(
    path: &Path,
    resolved: &mut PathBuf,
    remaining_links: &mut usize,
) -> Result<Option<Metadata>, CliError> {
    validate_local_icon_path(path)?;
    let mut components = path.components();
    if !path.has_root() && matches!(components.clone().next(), Some(Component::Prefix(_))) {
        return Err(CliError::InvalidInput("local icon pack links must use fully qualified drive paths or relative paths without a drive prefix".to_string()));
    }
    let mut metadata = None;
    while let Some(component) = components.next() {
        match component {
            Component::Prefix(_) => {
                resolved.clear();
                resolved.push(component.as_os_str());
                metadata = None;
            }
            Component::RootDir => {
                resolved.push(component.as_os_str());
                metadata = None;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
                metadata = None;
            }
            Component::Normal(name) => {
                resolved.push(name);
                let Some(current) = inspect_icon_component(resolved)? else {
                    return Ok(None);
                };
                metadata = if is_icon_link(&current) {
                    *remaining_links = remaining_links.checked_sub(1).ok_or_else(|| {
                        CliError::InvalidInput(format!(
                            "local icon pack exceeds {MAX_LOCAL_ICON_LINKS} symlink or reparse-point hops at {}",
                            crate::error::safe_path(&*resolved)
                        ))
                    })?;
                    let target = fs::read_link(&*resolved)
                        .map_err(|source| icon_path_inspection_error(resolved, source))?;
                    resolved.pop();
                    walk_local_icon_path(&target, resolved, remaining_links)?
                } else {
                    Some(current)
                };
                let Some(current) = &metadata else {
                    return Ok(None);
                };
                if components.clone().next().is_some() && !current.is_dir() {
                    return Err(icon_path_inspection_error(
                        resolved,
                        std::io::ErrorKind::NotADirectory.into(),
                    ));
                }
            }
        }
    }
    match metadata {
        Some(metadata) => Ok(Some(metadata)),
        None => inspect_icon_component(resolved),
    }
}

fn inspect_icon_component(path: &Path) -> Result<Option<Metadata>, CliError> {
    validate_local_icon_path(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(icon_path_inspection_error(path, source)),
    }
}

fn is_icon_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn icon_path_inspection_error(path: &Path, source: std::io::Error) -> CliError {
    CliError::file(crate::error::FileOperation::Inspect, path, source)
}

fn read_icon_pack_source(
    source: &IconPackSource,
    body_limits: IconPackBodyLimits,
    aggregate_bytes: &mut CheckedBytes,
    renderer_input_remaining: usize,
    control: &merman::OperationControl,
    #[cfg(feature = "network-icons")] network_policy: NetworkPolicy,
    network: &mut NetworkService,
) -> Result<Vec<u8>, CliError> {
    #[cfg(not(feature = "network-icons"))]
    let _ = network;
    crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
    let remaining = aggregate_bytes.remaining();
    let bytes = match source {
        IconPackSource::LocalPath(path) => {
            let limit =
                effective_body_limit(body_limits.local, remaining, renderer_input_remaining);
            let (resolved, _) = inspect_local_icon_path(path)?.ok_or_else(|| {
                CliError::auxiliary_input(InputReadError::NotFound {
                    resource: format!("local icon pack {}", crate::error::safe_path(path)),
                })
            })?;
            read_named_bytes_file_controlled(resolved, "icon pack", limit, control)
                .map_err(|error| with_aggregate_icon_usage(error, aggregate_bytes))?
        }
        #[cfg(feature = "network-icons")]
        IconPackSource::RemoteUrl { url, .. }
            if network_policy.authorization != NetworkAuthorization::Denied =>
        {
            let mut policy = network_policy;
            let limit =
                effective_body_limit(body_limits.remote, remaining, renderer_input_remaining);
            policy.max_body_bytes = limit.max_bytes;
            policy.max_body_limit_id = limit.stable_id;
            network
                .fetch(url, policy, control)
                .map_err(|error| match error {
                    NetworkError::Cancelled(cancelled) => CliError::cancelled(cancelled),
                    error => error.into(),
                })?
        }
        #[cfg(feature = "network-icons")]
        IconPackSource::RemoteUrl { .. } => {
            return Err(CliError::InvalidInput(
                "Remote icon pack sources require --allow-network before merman-cli will fetch HTTP(S)"
                    .to_string(),
            ));
        }
    };
    crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
    aggregate_bytes
        .try_add(bytes.len() as u64)
        .map_err(resource_input_error)?;
    Ok(bytes)
}

fn with_aggregate_icon_usage(error: CliError, aggregate_bytes: &CheckedBytes) -> CliError {
    let CliError::Input { role, mut error } = error else {
        return error;
    };
    if let InputReadError::LimitExceeded {
        resource,
        actual,
        limit,
        limit_id,
        ..
    } = error.as_mut()
        && *limit_id == crate::resources::CliResourceLimitId::MaxAggregateIconBytes.as_str()
        && let Some(maximum) = aggregate_bytes.max()
        && let Ok(maximum) = usize::try_from(maximum)
    {
        *resource = format!("total icon pack input (including {resource})");
        *limit = maximum;
        let total = actual.bytes().checked_add(aggregate_bytes.used());
        *actual = match (*actual, total) {
            (ObservedSize::Exact(_), Some(total)) => ObservedSize::Exact(total),
            (_, total) => ObservedSize::AtLeast(total.unwrap_or(u64::MAX)),
        };
    }
    CliError::Input { role, error }
}

/// Returns an RFC 3986 URL scheme (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`)
/// when `value` begins with `<scheme>:`. A single ASCII letter followed by `:` is
/// treated as a Windows drive prefix (`C:\...`, `C:/...`), not a URL scheme.
fn url_scheme(value: &str) -> Option<&str> {
    let (scheme, _) = value.split_once(':')?;
    let mut bytes = scheme.bytes();
    let first = bytes.next()?;
    if scheme.len() < 2 || !first.is_ascii_alphabetic() {
        return None;
    }
    bytes
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        .then_some(scheme)
}

fn is_windows_drive_path(value: &str) -> bool {
    matches!(value.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
}

fn looks_like_path(value: &str) -> bool {
    if url_scheme(value).is_some() {
        return false;
    }
    is_windows_drive_path(value)
        || Path::new(value)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        || value.starts_with('.')
        || value.contains('\\')
        || value.contains('/') && !valid_npm_package_name(value)
        || Path::new(value).is_absolute()
}

fn is_file_url(value: &str) -> bool {
    url_scheme(value).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file"))
}

fn resolve_local_icon_pack(
    value: &str,
    cwd: &Path,
    fallback_to_package: bool,
) -> Result<Option<PathBuf>, CliError> {
    let path = local_icon_path(value, cwd)?;
    match inspect_local_icon_path(&path)? {
        Some((resolved, metadata)) if metadata.is_dir() => {
            let icons = resolved.join("icons.json");
            if let Some((resolved, metadata)) = inspect_local_icon_path(&icons)?
                && metadata.is_file()
            {
                Ok(Some(resolved))
            } else {
                Err(CliError::InvalidInput(format!(
                    "local icon pack directory requires a regular icons.json file at {}",
                    crate::error::safe_path(&icons)
                )))
            }
        }
        Some((resolved, _)) => Ok(Some(resolved)),
        None if fallback_to_package => Ok(None),
        None => Err(CliError::auxiliary_input(InputReadError::NotFound {
            resource: format!("local icon pack {}", crate::error::safe_path(&path)),
        })),
    }
}

fn local_icon_path(value: &str, cwd: &Path) -> Result<PathBuf, CliError> {
    let path = if is_file_url(value) {
        let invalid_url = || CliError::InvalidInput("invalid local icon pack file URL".to_string());
        let url = url::Url::parse(value).map_err(|_| invalid_url())?;
        if url
            .host_str()
            .is_some_and(|host| !host.eq_ignore_ascii_case("localhost"))
        {
            return Err(CliError::InvalidInput(
                "icon pack file URLs must use a local host".to_string(),
            ));
        }
        url.to_file_path().map_err(|()| invalid_url())?
    } else {
        PathBuf::from(value)
    };
    validate_local_icon_path(&path)?;
    Ok(crate::io::anchored_absolute(&path, cwd))
}

fn validate_local_icon_path(path: &Path) -> Result<(), CliError> {
    if let Some(value) = path.to_str()
        && is_file_url(value)
    {
        let url = url::Url::parse(value).map_err(|_| nonlocal_icon_path_error())?;
        if url
            .host_str()
            .is_some_and(|host| !host.eq_ignore_ascii_case("localhost"))
        {
            return Err(nonlocal_icon_path_error());
        }
    }

    let bytes = path.as_os_str().as_encoded_bytes();
    if matches!(bytes, [b'/' | b'\\', b'?', b'?', b'/' | b'\\', ..]) {
        return Err(nonlocal_icon_path_error());
    }
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(component)) = path.components().next() {
        use std::path::Prefix;

        // A verbatim drive path still addresses a local volume. Other namespaces can
        // address network shares or devices, including the GLOBALROOT namespace.
        return match component.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => Ok(()),
            _ => Err(nonlocal_icon_path_error()),
        };
    }

    if matches!(bytes, [b'/' | b'\\', b'/' | b'\\', ..]) {
        return Err(nonlocal_icon_path_error());
    }
    Ok(())
}

fn nonlocal_icon_path_error() -> CliError {
    CliError::InvalidInput(
        "network paths and device paths cannot be used for local icon packs".to_string(),
    )
}

fn effective_body_limit(
    per_body: InputLimit,
    aggregate_remaining: Option<u64>,
    renderer_input_remaining: usize,
) -> InputLimit {
    let aggregate_remaining =
        aggregate_remaining.map(|remaining| usize::try_from(remaining).unwrap_or(usize::MAX));
    let limit = narrower_input_limit(
        per_body,
        InputLimit::new(
            crate::resources::CliResourceLimitId::MaxAggregateIconBytes.as_str(),
            aggregate_remaining,
        ),
    );
    narrower_input_limit(
        limit,
        InputLimit::new(
            IconRegistryResourceLimitId::MaxInputBytes.stable_id(),
            Some(renderer_input_remaining),
        ),
    )
}

fn acquisition_body_limit(cli_limit: Option<usize>, cli_limit_id: &'static str) -> InputLimit {
    narrower_input_limit(
        InputLimit::new(cli_limit_id, cli_limit),
        InputLimit::new(
            IconRegistryResourceLimitId::MaxPackBytes.stable_id(),
            Some(renderer_icon_limit(
                IconRegistryResourceLimitId::MaxPackBytes,
            )),
        ),
    )
}

fn narrower_input_limit(left: InputLimit, right: InputLimit) -> InputLimit {
    match (left.max_bytes, right.max_bytes) {
        (_, Some(right_max)) if left.max_bytes.is_none_or(|left_max| right_max < left_max) => right,
        _ => left,
    }
}

fn renderer_icon_limit(id: IconRegistryResourceLimitId) -> usize {
    usize::try_from(id.fixed_value()).expect("renderer icon limits must fit usize")
}

fn resource_input_error(error: impl std::fmt::Display) -> CliError {
    CliError::InvalidInput(error.to_string())
}

fn valid_npm_package_name(value: &str) -> bool {
    let mut segments = value.split('/');
    let first = segments.next().unwrap_or_default();
    let second = segments.next();
    if segments.next().is_some() {
        return false;
    }
    if let Some(name) = first.strip_prefix('@') {
        return !name.is_empty()
            && second.is_some_and(valid_package_segment)
            && valid_package_segment(name);
    }
    second.is_none() && valid_package_segment(first)
}

fn valid_package_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'-' | b'_' | b'.' | b'~')
        })
}

#[cfg(feature = "network-icons")]
fn network_authorization(allow_network: bool, allow_private_network: bool) -> NetworkAuthorization {
    if allow_private_network {
        NetworkAuthorization::PrivateAllowed
    } else if allow_network {
        NetworkAuthorization::PublicOnly
    } else {
        NetworkAuthorization::Denied
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman::svg::IconRegistryBuildErrorKind;

    #[test]
    fn icon_registry_internal_failures_use_the_operational_exit_category() {
        for kind in [
            IconRegistryBuildErrorKind::AllocationFailed,
            IconRegistryBuildErrorKind::ArithmeticOverflow,
        ] {
            let error = icon_registry_error("internal registry failure".to_string(), kind);
            assert!(matches!(&error, CliError::Internal(_)));
            assert_eq!(error.exit_code(), std::process::ExitCode::from(3));
        }
    }

    #[test]
    fn icon_registry_content_failures_remain_invalid_input() {
        let error = icon_registry_error(
            "invalid registry content".to_string(),
            IconRegistryBuildErrorKind::InvalidJson,
        );
        assert!(matches!(&error, CliError::InvalidInput(_)));
        assert_eq!(error.exit_code(), std::process::ExitCode::from(2));
    }

    #[test]
    fn looks_like_path_distinguishes_case_insensitive_url_schemes_from_windows_drives() {
        for url in [
            "https://example.com/icons.json",
            "HTTPS://example.com/icons.json",
            "HTTP://example.com/icons.json",
            "FILE:///tmp/icons.json",
            "FILE:///C:/path/icons.json",
            "ftp://example.com/icons.json",
            "FTP://example.com/icons.json",
            "custom+scheme://example.com/icons.json",
            "data:application/json,{}",
        ] {
            assert!(
                !looks_like_path(url),
                "URL {url:?} must not be classified as a local path"
            );
        }

        for path in [
            r"C:\path\icons.json",
            "C:/path/icons.json",
            r"D:\packs\custom",
            "c:icons.json",
            "./icons.json",
            "../packs/icons.json",
            "/tmp/icons.json",
            "icons.json",
            "ICONS.JSON",
            "dir/foo:bar.json",
        ] {
            assert!(
                looks_like_path(path),
                "path {path:?} must be classified as a local path"
            );
        }

        assert!(!looks_like_path("@iconify-json/logos"));
        assert!(!looks_like_path("logos"));
    }

    #[test]
    fn icon_pack_source_from_cli_handles_case_insensitive_url_schemes() {
        let cwd = Path::new("workspace");
        let flags = IconFlagNames::default();

        let https = icon_pack_source_from_cli("HTTPS://example.com/icons.json", cwd, flags);
        #[cfg(feature = "network-icons")]
        match https.expect("uppercase HTTPS URL should resolve as remote") {
            IconPackSource::RemoteUrl { url, endpoint } => {
                assert_eq!(url, "https://example.com/icons.json");
                assert_eq!(endpoint.as_str(), "https://example.com");
            }
            IconPackSource::LocalPath(path) => {
                panic!("uppercase HTTPS URL was misclassified as local path {path:?}");
            }
        }
        #[cfg(not(feature = "network-icons"))]
        {
            let err = https.err().expect("remote URL requires network-icons");
            assert!(
                err.to_string().contains("network icon support"),
                "unexpected error: {err}"
            );
        }

        for unsupported in [
            "ftp://example.com/icons.json",
            "FTP://example.com/icons.json",
        ] {
            let err = match icon_pack_source_from_cli(unsupported, cwd, flags) {
                Ok(_) => panic!("{unsupported} must be rejected as an unsupported scheme"),
                Err(err) => err,
            };
            assert!(
                err.to_string()
                    .contains("icon pack URL scheme \"ftp\" is not supported"),
                "unexpected error for {unsupported}: {err}"
            );
        }
    }

    fn explicit_icon_source(value: &str, named: bool) -> ResolvedIconSources {
        let mut sources = ResolvedIconSources::default();
        if named {
            sources.named_sources.push(format!("brand#{value}"));
        } else {
            sources.packages.push(value.to_owned());
        }
        sources
    }

    #[test]
    fn remote_file_urls_and_nonlocal_paths_fail_before_inspection() {
        let cases = [
            (
                "file://remote.invalid/share/icons.json",
                "must use a local host",
            ),
            ("FiLe://127.0.0.1/share/icons.json", "must use a local host"),
            ("file://[::1]/share/icons.json", "must use a local host"),
            (
                r"\\remote.invalid\share\icons.json",
                "network paths and device paths",
            ),
            (
                "//remote.invalid/share/icons.json",
                "network paths and device paths",
            ),
            (
                r"\\?\UNC\remote.invalid\share\icons.json",
                "network paths and device paths",
            ),
            (
                r"\??\UNC\remote.invalid\share\icons.json",
                "network paths and device paths",
            ),
            (r"\\.\pipe\icons.json", "network paths and device paths"),
            (
                r"\\?\GLOBALROOT\Device\icons.json",
                "network paths and device paths",
            ),
        ];
        for (value, diagnostic) in cases {
            for named in [false, true] {
                let sources = explicit_icon_source(value, named);
                let error = resolve_local_icon_paths(&sources, Path::new(".")).unwrap_err();
                assert!(matches!(error, CliError::InvalidInput(_)), "{error}");
                assert!(error.to_string().contains(diagnostic), "{value}: {error}");
            }
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn local_icon_resolution_checks_intermediate_links_before_following_them() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_dir as symlink;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("store/logos")).unwrap();
        let pack = root.join("store/logos/icons.json");
        fs::write(&pack, "{}").unwrap();
        let modules = root.join("node_modules");
        if let Err(error) = symlink("store", &modules) {
            #[cfg(windows)]
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                return;
            }
            panic!("create directory alias: {error}");
        }
        assert_eq!(find_npm_icon_pack("logos", root).unwrap(), Some(pack));

        let remote = root.join("remote");
        symlink(r"\\remote.invalid\share", &remote).unwrap();
        let bad_pack = root.join("remote/logos/icons.json");
        for result in [
            inspect_local_icon_path(&bad_pack).map(|result| result.map(|(path, _)| path)),
            resolve_local_icon_pack("./remote/logos/icons.json", root, false),
        ] {
            let error = result.unwrap_err();
            assert!(matches!(error, CliError::InvalidInput(_)), "{error}");
            assert!(
                error.to_string().contains("network paths and device paths"),
                "{error}"
            );
        }
        #[cfg(windows)]
        fs::remove_dir(&modules).unwrap();
        #[cfg(unix)]
        fs::remove_file(&modules).unwrap();
        symlink("remote", &modules).unwrap();
        assert!(matches!(
            find_npm_icon_pack("logos", root),
            Err(CliError::InvalidInput(_))
        ));

        symlink("cycle", root.join("cycle")).unwrap();
        let error = inspect_local_icon_path(&root.join("cycle/icons.json")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("16 symlink or reparse-point hops"),
            "{error}"
        );
    }

    #[test]
    fn local_file_urls_and_uppercase_json_resolve_through_both_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let icons = tmp.path().join("ICONS.JSON");
        std::fs::write(&icons, r#"{"prefix":"brand","icons":{}}"#).unwrap();
        let url = url::Url::from_file_path(&icons).unwrap();
        let localhost = url.as_str().replacen("file://", "FILE://LOCALHOST", 1);
        for value in ["ICONS.JSON", url.as_str(), &localhost] {
            for named in [false, true] {
                let sources = explicit_icon_source(value, named);
                assert_eq!(
                    resolve_local_icon_paths(&sources, tmp.path())
                        .unwrap()
                        .as_slice(),
                    std::slice::from_ref(&icons)
                );
            }
        }
    }

    #[test]
    fn named_source_rejects_uppercase_url_fragment_without_leaking_secrets() {
        let cwd = Path::new("workspace");
        let sources = ResolvedIconSources {
            flags: IconFlagNames::default(),
            packages: Vec::new(),
            named_sources: vec![
                "HTTPS://alice:super-secret@example.invalid/private?token=hidden#fragment"
                    .to_string(),
            ],
            #[cfg(feature = "network-icons")]
            allow_network: false,
            #[cfg(feature = "network-icons")]
            allow_private_network: false,
        };
        let err = match resolve_icon_pack_sources(&sources, sources.flags, cwd) {
            Ok(_) => panic!("malformed URL fragment must be rejected"),
            Err(err) => err.to_string(),
        };
        for secret in ["alice", "super-secret", "private", "hidden", "fragment"] {
            assert!(
                !err.contains(secret),
                "error leaked secret {secret:?}: {err}"
            );
        }
    }

    #[cfg(feature = "network-icons")]
    #[test]
    fn icon_pack_package_name_is_trimmed_before_unpkg_url_interpolation() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let sources = ResolvedIconSources {
            flags: IconFlagNames::default(),
            packages: vec![
                "  @iconify-json/logos/  ".to_string(),
                "  logos/  ".to_string(),
            ],
            named_sources: Vec::new(),
            allow_network: true,
            allow_private_network: false,
        };
        let resolved =
            resolve_icon_pack_sources(&sources, sources.flags, tmp.path()).expect("resolve");
        assert_eq!(resolved.len(), 2);

        assert_eq!(resolved[0].registration_name.as_deref(), Some("logos"));
        match &resolved[0].source {
            IconPackSource::RemoteUrl { url, endpoint } => {
                assert_eq!(url, "https://unpkg.com/@iconify-json/logos/icons.json");
                assert_eq!(endpoint.as_str(), "https://unpkg.com");
            }
            IconPackSource::LocalPath(path) => panic!("expected unpkg URL, got {path:?}"),
        }

        assert_eq!(resolved[1].registration_name.as_deref(), Some("logos"));
        match &resolved[1].source {
            IconPackSource::RemoteUrl { url, endpoint } => {
                assert_eq!(url, "https://unpkg.com/logos/icons.json");
                assert_eq!(endpoint.as_str(), "https://unpkg.com");
            }
            IconPackSource::LocalPath(path) => panic!("expected unpkg URL, got {path:?}"),
        }
    }

    #[test]
    fn trailing_slashes_preserve_explicit_local_icon_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("icons");
        std::fs::create_dir(&local).unwrap();
        let icons_json = local.join("icons.json");
        std::fs::write(&icons_json, r#"{"prefix":"brand","icons":{}}"#).unwrap();
        let absolute = format!("{}/", local.display());
        let url = url::Url::from_directory_path(&local).unwrap();
        for value in ["icons/", "./icons/", &absolute, url.as_str()] {
            for named in [false, true] {
                let sources = explicit_icon_source(value, named);
                assert_eq!(
                    resolve_local_icon_paths(&sources, tmp.path())
                        .unwrap()
                        .as_slice(),
                    std::slice::from_ref(&icons_json)
                );
            }
        }
    }

    #[test]
    fn explicit_icon_pack_directories_require_a_regular_icons_json() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("empty-pack");
        std::fs::create_dir(&local).unwrap();
        let url = url::Url::from_directory_path(&local).unwrap();
        for make_directory in [false, true] {
            if make_directory {
                std::fs::create_dir(local.join("icons.json")).unwrap();
            }
            for (value, named) in [("./empty-pack/", false), (url.as_str(), true)] {
                let sources = explicit_icon_source(value, named);
                let error = resolve_local_icon_paths(&sources, tmp.path()).unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("requires a regular icons.json file"),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn local_icon_path_with_colon_suggests_explicit_relative_path() {
        let cwd = Path::new("workspace");
        let sources = ResolvedIconSources {
            named_sources: vec!["brand#brand:icons.json".to_owned()],
            ..ResolvedIconSources::default()
        };
        let error = resolve_icon_pack_sources(&sources, sources.flags, cwd)
            .err()
            .unwrap();
        assert!(error.to_string().contains("brand#./brand:icons.json"));
        assert_eq!(
            local_icon_path("./brand:icons.json", cwd).unwrap(),
            cwd.join("./brand:icons.json")
        );
    }

    #[test]
    fn colon_path_hint_distinguishes_packages_drives_and_real_urls() {
        let flags = IconFlagNames::default();
        let cwd = Path::new("workspace");
        let sources = ResolvedIconSources {
            packages: vec!["brand:icons.json".to_owned()],
            ..ResolvedIconSources::default()
        };
        let error = resolve_icon_pack_sources(&sources, flags, cwd)
            .err()
            .unwrap();
        assert!(error.to_string().contains("`./brand:icons.json`"));

        let sources = ResolvedIconSources {
            named_sources: vec!["brand#http:icons.json".to_owned()],
            ..ResolvedIconSources::default()
        };
        let error = resolve_icon_pack_sources(&sources, flags, cwd)
            .err()
            .unwrap();
        assert!(error.to_string().contains("with './'"));

        for drive_path in [r"C:\icons\icons.json", "C:/icons/icons.json"] {
            assert_eq!(url_scheme(drive_path), None);
            assert_eq!(
                local_icon_path(drive_path, cwd).unwrap(),
                crate::io::anchored_absolute(Path::new(drive_path), cwd)
            );
        }
        let url = "https://example.com/icons.json";
        assert!(
            !normalize_npm_icon_pack(url, flags.package)
                .unwrap_err()
                .to_string()
                .contains("with './'")
        );
        #[cfg(feature = "network-icons")]
        assert!(
            matches!(icon_pack_source_from_cli(url, cwd, flags), Ok(IconPackSource::RemoteUrl { url: parsed, .. }) if parsed == url)
        );
        #[cfg(not(feature = "network-icons"))]
        assert!(
            !icon_pack_source_from_cli(url, cwd, flags)
                .err()
                .unwrap()
                .to_string()
                .contains("with './'")
        );
    }

    #[test]
    fn icon_pack_package_name_with_trailing_slash_resolves_local_node_modules() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let pack_dir = tmp
            .path()
            .join("node_modules")
            .join("@iconify-json")
            .join("logos");
        std::fs::create_dir_all(&pack_dir).expect("mkdir");
        let icons_json = pack_dir.join("icons.json");
        std::fs::write(&icons_json, r#"{"prefix":"logos","icons":{}}"#).expect("write");
        let unscoped = tmp.path().join("node_modules/logos");
        std::fs::create_dir(&unscoped).unwrap();
        let unscoped_icons_json = unscoped.join("icons.json");
        std::fs::copy(&icons_json, &unscoped_icons_json).unwrap();

        let sources = ResolvedIconSources {
            flags: IconFlagNames::default(),
            packages: vec!["  @iconify-json/logos/  ".to_string(), "logos/".to_string()],
            named_sources: Vec::new(),
            #[cfg(feature = "network-icons")]
            allow_network: false,
            #[cfg(feature = "network-icons")]
            allow_private_network: false,
        };
        let resolved =
            resolve_icon_pack_sources(&sources, sources.flags, tmp.path()).expect("resolve");
        assert_eq!(resolved.len(), 2);
        for (pack, expected) in resolved.iter().zip([icons_json, unscoped_icons_json]) {
            assert_eq!(pack.registration_name.as_deref(), Some("logos"));
            assert!(matches!(&pack.source, IconPackSource::LocalPath(path) if path == &expected));
        }
    }
}
