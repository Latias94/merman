# `merman-fs-tx`

[![Crates.io](https://img.shields.io/crates/v/merman-fs-tx.svg)](https://crates.io/crates/merman-fs-tx) [![Documentation](https://docs.rs/merman-fs-tx/badge.svg)](https://docs.rs/merman-fs-tx) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Internal workspace crate implementing verified directory identity guards,
atomic file replacement primitives, and crash-recoverable multi-file
publication transactions with dual-slot journaling for `merman-cli`.

Installing into an absent target uses a no-clobber operation in both publication
and rollback. The journal records the candidate's file identity before the
install. Recovery will delete a newly published target only if its identity and
contents both match. Older journals without this identity remain readable, but
matching contents alone do not authorize deletion. If a filesystem changes the
identity during a move, Windows refreshes it from the still-open file. An
interruption before that refresh can leave recovery evidence for manual review.

This crate is version-locked to the Merman workspace release and is not a
standalone public API. Downstream Rust integrations should depend on `merman`
or invoke `merman-cli`.
