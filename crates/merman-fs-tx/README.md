# `merman-fs-tx`

Internal workspace crate implementing verified directory identity guards,
atomic file replacement primitives, and crash-recoverable multi-file
publication transactions with dual-slot journaling for `merman-cli`.

This crate is version-locked to the Merman workspace release and is not a
standalone public API. Downstream Rust integrations should depend on `merman`
or invoke `merman-cli`.
