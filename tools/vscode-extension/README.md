# Merman VS Code Extension

[![VS Code >= 1.145.0](https://img.shields.io/badge/VS%20Code-%3E%3D1.145.0-59636e.svg)](https://code.visualstudio.com/) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Merman for VS Code provides local Mermaid authoring backed by `merman-lsp` and `merman-cli`. It is designed for Tree-sitter-backed syntax highlighting plus parser-backed diagnostics, completion, hover, symbols, rename, references, code actions, preview, and export without login, telemetry, cloud sync, or remote AI.

The planned extension version `0.1.0` prepares the current-source Merman CLI and LSP runtime (Mermaid `12.4.1` baseline, Theme v2, and Shoal preview support) and requires VS Code `1.145.0` or later. It has not yet been published. See the [extension changelog](CHANGELOG.md) and [Mermaid 12.4 migration](../../docs/migrations/mermaid-12-4.md).

## What it supports

- Mermaid source files: `.mmd`, `.mermaid`
- Markdown-family documents: `markdown`, `.markdown`, `.mdx` Mermaid fences through the same LSP
- Tree-sitter-backed syntax highlighting together with parser-backed completion, hover, symbols, references, rename, readable diagnostics, and safe quick fixes where Merman analysis provides fix metadata
- Static Mermaid snippets for common diagram skeletons, plus LSP snippets for context-sensitive helper inserts and diagram templates
- Source-scoped CodeLens actions above Mermaid files and Markdown/MDX Mermaid fences for preview and a compact `Export / Copy` menu
- Preview panel for the active `.mmd`, `.mermaid`, or current Markdown/MDX Mermaid fence, with scoped diagnostic status, multi-fence selection, zoom, display mode/theme/background controls, and local SVG copy/export controls
- Local SVG and PNG export for Mermaid files and the active Markdown/MDX Mermaid fence, including an export picker with open-after-export options
- Local runtime launch through one shared resolver:
  - packaged `bin/<platform>-<arch>/merman-lsp` and `merman-cli`
  - user-configured absolute executable paths
  - explicit Cargo development fallback when enabled in settings
- Snapshot-affecting analysis settings forwarded through `initialize` before documents open; the
  full settings projection follows runtime contract negotiation through
  `workspace/didChangeConfiguration`
- The bundled analysis settings manifest exposes server-owned profile, severity, and rule catalogs
  as open baseline examples; the connected server's typed contract remains authoritative and may add
  values without requiring an extension update
- Rule catalog and config schema inspection commands backed by the custom LSP requests

## Quick start

### Packaged install

Install the platform-specific VSIX produced by the GitHub workflow for your operating system and architecture. Each VSIX includes its matching runtime binaries, so normal use does not require Rust.

### Extension development

Use Node.js `24.21.0` and npm `12.2.1` or later; CI pins those exact versions. npm's
native dependency patches require the checked-in v4 lockfile and are applied even
with `--ignore-scripts`.

1. Install the locked extension dependencies and build:

   ```bash
   cd tools/vscode-extension
   npm ci
   npm run build
   ```

2. Launch an extension development window:

   ```bash
   code --extensionDevelopmentPath="$PWD"
   ```

3. For workspace development, either prepare packaged binaries under `bin/<platform>-<arch>/` or enable the Cargo fallbacks in the extension development window:

   ```json
   {
     "merman.server.useCargoRun": true,
     "merman.server.cargoArgs": [
       "--no-default-features",
       "--features",
       "stdio"
     ],
     "merman.cli.useCargoRun": true
   }
   ```

   Cargo fallback runs `cargo run -p merman-lsp --no-default-features --features stdio --` and `cargo run -p merman-cli --` from a trusted workspace. Use `merman.server.cargoArgs` and `merman.cli.cargoArgs` for extra Cargo flags such as `--profile` or `--features`.

4. Open a `.mmd`, `.mermaid`, `.md`, `.markdown`, or `.mdx` file and edit a Mermaid diagram.

The scoped `vscode-languageclient` override selects minimatch `11.0.10` to address
[GHSA-g3hv-75wg-m249](https://github.com/advisories/GHSA-g3hv-75wg-m249) and
subsequent `minimatch` `11.0.x` advisories.
Client `11.0.0` still calls `Minimatch.makeRe()`, which minimatch 11 removed. The
[local client patch](patches/vscode-languageclient@11.0.0.patch) replaces those two
preflight calls with an empty compiled-pattern check, preserving rejection of
empty and comment patterns. The actual client consumers are covered by
`scripts/languageclient-glob.test.mjs`. Remove the override and patch together
when a released client admits the patched matcher and supports its API.

The existing esbuild step bundles the patched client into `dist/extension.js`.
Packaged VSIX users need neither npm nor an installation script to apply it.

## Commands

- `Merman: Restart Language Server`
- `Merman: Open Preview`
- `Merman: Export...`
- `Merman: Export SVG`
- `Merman: Export PNG`
- `Merman: Copy SVG`
- `Merman: Copy PNG` (uses the local platform clipboard when available, otherwise falls back to PNG export)
- `Merman: Show Rule Catalog`
- `Merman: Show Config Schema`

Mermaid files and Markdown/MDX Mermaid fences also show low-noise CodeLens source actions for `Preview` and `Export / Copy`. `Export / Copy` opens export and copy commands for the same stable source id. Markdown fence actions carry that stable fence id, so they do not retarget when the cursor moves before the command runs.

The extension intentionally coexists with VS Code's built-in Mermaid support in Markdown preview, external Mermaid preview extensions, and project lint tools. Use Merman for semantic editing, `.mmd` files, optional fence-aware diagnostics, local preview inspection, and export; it does not replace VS Code's Markdown preview renderer or repository lint policy.

Preview SVG uses the same generated DOM safety policy as `@mermanjs/web`; see [`docs/security/RENDERING_SECURITY.md`](https://github.com/Latias94/merman/blob/main/docs/security/RENDERING_SECURITY.md) for host responsibilities when SVG is inserted into a browser or editor webview.

The packaged extension is a local capability surface over `merman-lsp` and `merman-cli`, not a claim that every project should adopt an LSP-first Mermaid workflow. Users can keep preview/export only, language intelligence without diagnostics, or the full local authoring stack.

## Coexistence modes

Use Merman only for local preview and export without starting the language server:

```json
{
  "merman.languageIntelligence.enabled": false
}
```

Keep Merman language intelligence while another preview extension owns editor actions:

```json
{
  "merman.sourceActions.enabled": false
}
```

Keep Merman syntax highlighting, completion, hover, symbols, references, and rename while another linter owns VS Code Problems:

```json
{
  "merman.diagnostics.enabled": false
}
```

The extension consumes standard LSP semantic tokens from `merman-lsp`; their syntax captures come from the canonical Tree-sitter Mermaid query. Token legend negotiation remains standard LSP behavior owned by `vscode-languageclient`, while completion, hover, navigation, rename, and diagnostics continue to come from Merman's strict semantic analysis.

Analysis-setting constraints in `package.json` are projected by `cargo run -p xtask -- gen-editor-language-contract` from `merman_analysis::AnalysisConfigContract`. The same command maintains the independent parser-owned rename-policy contract used by Rust and Web analysis payload types; the extension does not copy that policy table or maintain a private semantic-token descriptor.

JavaScript lint tools that want Merman parser-backed evidence can use `@mermanjs/web-analysis` `analyzeDocument(source, uri, options)` without adopting the LSP. See `docs/integrations/` for adapter guidance and coexistence examples.

## Preview behavior

The preview panel keeps a stable webview shell while diagram content, compact diagnostic status, source choices, and editor selection updates are delivered through VS Code webview messages. Moving the cursor inside the currently rendered source does not rerender the diagram or reset pan/zoom state.

Detailed diagnostics and fixes belong to VS Code's native Problems, editor underline, hover, and quick-fix lightbulb surfaces. The preview status is a secondary navigation aid to the first diagnostic in the active source, not a duplicate Problems list.

The preview does not provide its own pin controls, account/sync controls, AI repair controls, or a second quick-fix panel. Source selection is automatic for Mermaid files and current Markdown/MDX fences, with an explicit source picker only when a document has multiple Mermaid fences.

When edits require a rerender, the previous SVG stays visible while the new render runs. If rendering fails, the old SVG remains inspectable and the error appears as an overlay. Zoom is applied by resizing the SVG surface from its `viewBox` instead of scaling the whole canvas layer, so the preview continues to inspect vector output rather than a PNG snapshot.

With a supporting CLI, Shoal SVG previews reuse placement hints from the last successful render of
the same source. The preview session keeps those hints in memory and exchanges them with the CLI
through temporary files. Text previews and exports run independently.

Set `merman.preview.fitWidth` to a target such as `640` CSS pixels to opt in to experimental
width adaptation in SVG previews. It uses the diagram's current layout and requires Shoal or Kanban.
The result may exceed the target if the layout cannot fit. `0` disables adaptation. Older CLIs
omit the adaptation, and source exports use their usual layout.

### Themes and appearance

The **Theme** selector groups the CLI catalog into **Merman Themes** and **Mermaid Classic (Parity)**. Merman presets show their supported light and dark appearances. Themes with both appearances offer **Follow editor**, **Light**, and **Dark**. Follow editor maps VS Code's light and dark themes, including high-contrast variants, to the corresponding diagram appearance. A single-appearance theme uses its default and remembers your preference for themes that support both.

**Source / default** preserves the source's authored theme or uses the Mermaid default. Mermaid Classic entries use literal IDs such as `forest` or `neo-dark`. Choosing a preset, classic theme, or custom file applies that theme in the preview without editing the diagram source.

Choose **Custom File** to load the Merman v2 document at `merman.preview.themeFile`. To try a file in the current panel, use **Import theme…**. The extension runs `merman-cli theme check - --json` before adopting the file and shows the CLI's validation diagnostics on failure. A file with light and dark appearances and no `default_appearance` is checked using the selected appearance. **Follow editor** uses the current editor appearance for that check.

For persistent settings, use one of these alternatives:

```json
{
  "merman.preview.diagramTheme": "studio",
  "merman.preview.appearance": "follow-editor"
}
```

```json
{
  "merman.preview.diagramTheme": "file",
  "merman.preview.themeFile": "themes/reading.theme.json",
  "merman.preview.appearance": "dark"
}
```

Relative paths resolve from the source document's workspace folder. A configured file follows that source as a preview moves between workspaces. A locked preview keeps its own source. Changing `merman.preview.themeFile` checks the new file before adopting it. **Refresh Preview** rereads the configured file to pick up saved edits. A rejected reload keeps the previous diagram visible and pauses copy and export until a valid render completes.

An imported theme stays in memory for the panel across source changes and refreshes. Import the file again to apply edits. New panels load the configured defaults.

SVG, Unicode, and ASCII use the same selected Merman theme and appearance. Mermaid Classic themes style the SVG preview. Unicode and ASCII use the CLI's default terminal palette for Classic selections. Copy and export from the preview use the appearance and file contents captured for the displayed diagram. Document commands from the command palette, editor title, and CodeLens use the settings for that document.

The extension reads the catalog with `merman-cli theme list --json`. With an older CLI, it uses the legacy capability catalog to offer Mermaid Classic themes. Merman v2 presets and custom files require a CLI with v2 theme support.

### Background

`merman.preview.background` defaults to **`theme`**, which uses the selected theme or source canvas. `paper`, `transparent`, and `dark` use the CLI's `--background` option for SVG preview and image export.

**Viewer backing** (`merman.preview.viewerBackground`) controls the surface behind the diagram. Its automatic setting follows the appearance of the currently displayed output.

## Settings

Merman contributes native VS Code settings grouped under Runtime, Language Intelligence, Analysis, Preview and Export, and Development.

- `merman.server.path`: absolute path to a prebuilt `merman-lsp`
- `merman.server.useCargoRun`: development-only fallback through Cargo; `merman-lsp` requires the `stdio` feature shown above
- `merman.server.cargoArgs`: development-only Cargo flags before `--`
- `merman.server.args`: extra server args after the executable; restricted setting that requires VS Code Workspace Trust
- `merman.cli.path`: absolute path to a prebuilt `merman-cli`
- `merman.cli.useCargoRun`: development-only fallback through `cargo run -p merman-cli --`
- `merman.cli.cargoArgs`: development-only Cargo flags before `--`
- `merman.trace.server`: VS Code LSP trace level
- `merman.languageIntelligence.enabled`: start local `merman-lsp` language intelligence
- `merman.diagnostics.enabled`: publish Merman diagnostics to VS Code Problems
- `merman.sourceActions.enabled`: show source-scoped Merman CodeLens actions
- `merman.preview.diagramTheme`: default theme for new preview panels
- `merman.preview.appearance`: `follow-editor`, `light`, or `dark` for Merman themes
- `merman.preview.themeFile`: Merman v2 document path when the theme is `file`
- `merman.preview.displayMode`: default `svg`, `ascii`, or `unicode` preview mode
- `merman.preview.fitWidth`: experimental SVG placement target in CSS pixels, `0` (default) to disable
- `merman.preview.background`: rendered canvas override, `theme` (default), `paper`, `transparent`, or `dark`
- `merman.preview.viewerBackground`: viewer-only backing, `auto` (default), `paper`, `transparent`, or `dark`
- `merman.analysis.*`: analysis/lint settings forwarded to `merman-lsp`

## Packaging

Build release binaries, copy them into the extension runtime folder, and produce a local `.vsix`:

```bash
python3 scripts/artifact_profile_recipe.py lsp-stdio-release --build-host --locked
python3 scripts/artifact_profile_recipe.py cli-release --build-host --locked
cd tools/vscode-extension
npm run build
npm run prepare:binaries
target="$(node -p "process.platform + '-' + process.arch")"
npm run package -- --target "$target" --out "merman-vscode-${target}.vsix"
```

`npm run package` expects `npm run prepare:binaries` to have populated `bin/<platform>-<arch>/`, and the `--target` argument should match that platform key. Use this wrapper instead of invoking `vsce package` directly. The extension uses an independent version track beginning at `0.1.0`; the workspace version identifies the bundled `merman-lsp` and `merman-cli` binaries for provenance and does not determine the VSIX version. The development-only Cargo fallbacks are disabled by default so a packaged VSIX does not silently depend on a Rust workspace.

The GitHub Actions workflow `.github/workflows/vscode-extension.yml` runs the same package smoke on Linux, macOS, and Windows. Each artifact contains one platform-specific VSIX file, such as:

- `merman-vscode-linux-x64.vsix`
- `merman-vscode-darwin-arm64.vsix`
- `merman-vscode-darwin-x64.vsix`
- `merman-vscode-win32-x64.vsix`

The GitHub artifact envelope is named `merman-vscode-<extension-version>-runtime-<runtime-version>-<runtime-channel>-<source-sha>-<target>`. This keeps the independently versioned extension, its bundled Merman runtime, and the exact source revision observable without rewriting the VSIX manifest.

Verify a packaged VSIX with `npm run verify:vsix -- --vsix <file> --platform <target> --target <target>`. Each VSIX includes runtime binaries for its operating system and architecture; distribute the matching artifact for the target host.
