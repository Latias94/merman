# `merman-icon-fetch`

[![Crates.io](https://img.shields.io/crates/v/merman-icon-fetch.svg)](https://crates.io/crates/merman-icon-fetch) [![Documentation](https://docs.rs/merman-icon-fetch/badge.svg)](https://docs.rs/merman-icon-fetch) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Internal workspace crate implementing SSRF-hardened HTTP(S) icon pack retrieval,
DNS resolution pinning, IP scope enforcement, redirect-loop protection, bounded
body streaming, and cancellation-aware transport pooling for `merman-cli`.

This crate is version-locked to the Merman workspace release and is not a
standalone public API. Downstream Rust integrations should depend on `merman`
or invoke `merman-cli`.
