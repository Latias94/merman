# merman-core-preprocess

The source-edit engine used by `merman-core`. It applies ordered UTF-8 edits with cooperative
cancellation and maps ranges in the rewritten text back to the original byte offsets.

It owns the shared token cursor, line-ending scanner, Langium string and declaration scanners,
and source decoding for frontmatter and directives. The `yaml` feature admits bounded YAML
materialization and projects decoded frontmatter configuration. The `directive-config` feature
decodes bounded JSON5 arguments. `yaml-editor` enables local key ranges and authored order for
the selected decoders, including order hints for frontmatter compatibility fields.
The Grid placement module merges decoded values with their authored order and coordinate
origins, filters source placement shapes, and validates configured coordinates.
`merman-core` selects when those checks run and owns detector-dependent configuration,
general source admission, public diagnostics, and editor facts.

This crate exposes a workspace-internal service provider interface (SPI). It is published in
lockstep with Merman and expects an exact version match with the Merman crates that use it.

Use `merman-core` for the public parsing API.
