# `merman-icon-fetch`

Internal workspace crate implementing SSRF-hardened HTTP(S) icon pack retrieval,
DNS resolution pinning, IP scope enforcement, redirect-loop protection, bounded
body streaming, and cancellation-aware transport pooling for `merman-cli`.

This crate is version-locked to the Merman workspace release and is not a
standalone public API. Downstream Rust integrations should depend on `merman`
or invoke `merman-cli`.
