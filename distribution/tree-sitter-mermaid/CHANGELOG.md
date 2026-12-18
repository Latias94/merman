# Changelog

## 0.3.7 - 2026-12-18

- Add tolerant grammar rules and portable, Neovim, Helix, and Zed editor queries for the `json` / `yaml` diagram family while retaining ABI 15 and the `cc >= 1.10.0` minimum.

## 0.3.6 - 2026-12-04

- Align `frontmatter` delimiter and body nodes with strict same-indentation fence rules and update portable, Neovim, Helix, and Zed editor queries.
- Accept both Agentflow headers, mixed quoted and plain Flowchart labels, class shorthand before node metadata, and Mermaid 12.4.1 grammar/query updates.
- Advance the pinned Tree-sitter CLI, Rust runtime, and Web runtime toolchain to `0.27.2` while retaining ABI 15 and the `cc >= 1.10.0` minimum.

## 0.3.5 - 2026-11-22

- Highlight node IDs that start with a dot, including `...`, in Flowchart, Swimlane, and Agentflow. Compact edges such as `.a-.->.b` in Flowchart keep the full operator highlighted.
- Preserve literal ampersands in Flowchart node IDs and keep surrounding whitespace outside arrow and edge-label captures. Recognize compact arrows in additional endpoint and label forms.
- Parse and highlight `direction` as a node ID in Flowchart, Swimlane, and Agentflow. Direction statements recognize value prefixes such as `LR` in `LRfoo` across line breaks and whole-line comments. When a statement contains several `direction` pairs, highlight the last pair at the highest matching priority (`TB`, `BT`, `RL`, `LR`, `TD`).

## 0.3.4 - 2026-11-12

- Keep generic suffixes attached to backtick-quoted Class names in declarations and compact relationship endpoints.
- Recognize compact Class relationship operators without consuming their hyphens or dots as part of the source name. Ordinary and trailing hyphens remain valid in class names.

## 0.3.3 - 2026-11-06

- Refresh the npm development-tool lockfile to semver 7.8.6 and undici 8.12.4.
