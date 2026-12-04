# Security Threat Model

**Status**: Living document  
**Last updated**: 2026-12-04
**Scope**: `merman-core`, `merman-render`, `merman-export`, `merman`, `merman-bindings-core`, `merman-fs-tx`, `merman-icon-fetch`, `merman-rustdoc`, and `merman-cli`

## Problem

`merman` renders user-authored Mermaid text without a browser. That removes browser-execution
surfaces such as Mermaid runtime callbacks, but the project still emits SVG, CSS, links, optional
HTML labels, raster images, and host-provided theme/icon content.

The main security goal is to make untrusted diagram source safe by default while preserving Mermaid
parity for consumers that intentionally need Mermaid-like SVG output.

## Architecture

```mermaid
flowchart LR
    Source[Untrusted Mermaid source] --> SourceBudget[Source byte budget]
    SourceBudget --> Core[merman-core parser and sanitizer]
    SiteConfig[Trusted host site config] --> Core
    Core --> Model[Semantic model]
    Model --> LayoutBudget[Layout model budget]
    LayoutBudget --> Render[merman-render SVG renderer]
    IconBytes[Untrusted IconifyJSON bytes] --> IconAdmission[Bounded transactional admission]
    IconAdmission --> Icons[Immutable icon registry]
    Icons --> Render
    Render --> Parity[Parity SVG]
    Parity --> SvgBudget[SVG byte budget]
    SvgBudget --> Pipeline[Optional SVG pipeline]
    Pipeline --> ConsumerSvg[Readable or resvg-safe SVG]
    ConsumerSvg --> Raster[PNG/JPG pixmap]
    ConsumerSvg --> Pdf[Vector PDF]
    Raster --> RasterBudget[Final pixel budget]
    Pdf --> PdfBudget[Filter and embedded-image budgets]
```

## Trust Boundaries

| Boundary | Trust level | Notes |
| --- | --- | --- |
| Mermaid source text | Untrusted | Includes labels, click URLs, class/style directives, frontmatter, and `%%{init}%%`. |
| Diagram-level config | Untrusted by default | The generated Mermaid config shape admits known directive and frontmatter config keys. The default `secure` policy protects host controls including `securityLevel`, `maxEdges`, `themeCSS`, and `dompurifyConfig`. Source typography and `themeVariables` pass a shared CSS-value admission boundary. A trusted host may additionally lock them through its own secure list. See [ADR-0020](../adr/0020-sanitization-and-security-level.md#source-presentation-admission-2026-09-16). |
| Trusted Rust/native CLI site config | Trusted host capability | The host may set protected values, including Mermaid `themeCSS`, and add keys to the default `secure` list. Malformed lists are ignored. An explicit upstream replay mode is reserved for trusted parity fixtures. Scoped SVG CSS and cascade policy still require the corresponding renderer capability. |
| Bindings, Web, and editor JSON `site_config` | Bounded, untrusted input | Bindings and editor analysis share Core's site configuration validator. It rejects host-only security, parser-limit, and stylesheet settings, including their snake-case spellings, and validates CSS-bearing values before the site layer is installed. General SVG options separately reject `scoped_css`/`scopedCss` and `css_override_policy`/`cssOverridePolicy`. |
| Host theme and custom SVG pipeline | Trusted input to a bounded output contract | Custom postprocessors can inject arbitrary draft SVG/CSS. A `resvg_safe` terminal preset runs after every custom pass; parity/readable output may preserve host content. |
| Iconify pack bytes | Untrusted | The host chooses the source, but Merman treats encoded bytes, JSON structure, identifiers, geometry, aliases, and SVG bodies as untrusted. Fixed renderer-owned limits apply before an immutable registry is published. |
| Immutable icon registry | Validated reusable state, not browser-safe output evidence | Construction performs bounded schema-aware JSON admission, strict XML validation, and deterministic ID-plan creation. Rendering scopes IDs, assembles the icon SVG, sanitizes under the effective Mermaid configuration, and validates the sanitizer result. The resulting parity/readable SVG still needs a browser insertion policy. |
| Parity SVG output | Not a browser sanitizer | It preserves Mermaid-like DOM shape and may contain CSS or `<foreignObject>` needed for parity. |
| `ResvgCompatibleSvg` / `resvg_safe` output | Sealed, rendering-resource-closed cleanup | The terminal finalizer removes known non-browser SVG consumer hazards, active SVG constructs, and external non-navigation rendering resources, then parses and validates the residual contract. Anchor navigation remains metadata outside the raster-resource contract. This is not a complete browser XSS sanitizer. |

## Current Mitigations

| Threat | Mitigation | Coverage |
| --- | --- | --- |
| Diagram config introduces unknown keys, prototype-pollution keys, or unsafe dictionary values | Init directives are checked against the generated Mermaid `12.4.1` key shape; dictionary-style values use narrow upstream validators. | Core sanitizer unit tests and the end-to-end directive config test. |
| Diagram config downgrades `securityLevel` or injects CSS through config | The eight-key default site policy protects host authority and arbitrary stylesheets (including `themeCSS` and `dompurifyConfig`). A shared CSS3-tokenized value boundary admits source typography/theme values for both init and frontmatter, rejecting declaration, resource, and entity injection before theme calculation. The upstream artifact remains six-key data. | Core config, parse metadata, and public render API tests. |
| Script or data URLs in labels and links | Mermaid-compatible `format_url` and `sanitize_url` logic, strict by default. | Core URL tests plus SVG integration tests. |
| HTML/script in labels | DOMPurify `3.4.18`-aligned text sanitizer backed by generated allowlists when full sanitization is enabled. | Core sanitizer tests. |
| `<foreignObject>`, active SVG content, and unsupported CSS in export paths | `SvgPipeline::readable()` adds text fallbacks; the terminal `SvgPipeline::resvg_safe()` stage strips foreignObject, active SVG/SMIL elements, event attributes, unsafe URL attributes, unsafe style/presentation URL values, and unsupported CSS, then parses the final XML. Low-level Outlined SVG, PNG, JPG, and PDF APIs require `ResvgCompatibleSvg`. | Pipeline tests, compile-fail construction proof, and public API regression tests. |
| Default `usvg` resolves Mermaid image paths from the host filesystem | `resvg_safe` removes absolute, relative, UNC, remote, malformed data, and aliased SVG/XLink/XML attribute references. Structural references are limited to same-document fragments; ordinary images require an approved inline raster data URL whose encoding is syntactically decodable; `feImage` accepts either form. Merman's exporters independently disable `usvg` string-href resolution. | Attribute/CSS/finalizer unit tests, Flowchart integration coverage, and exporter resolver tests. |
| Huge source, layout model, labels, or SVG output | Shared render resource budgets limit source bytes, Flowchart layout cardinality, Venn pairwise expansion, Swimlane line-hop segment-pair work, aggregate label bytes, and SVG bytes before and after SVG postprocessing. | Render, bindings, Typst, and security regression tests. |
| Huge or malformed PNG/JPG output | `RasterOptions` plans fit, scale, final dimensions, and the default 4096-by-4096 / 16,777,216-pixel limits before pixmap allocation. Embedded image headers are checked before decode. Raster unbounded mode does not disable render or decoded-image budgets, and large SVG generation remains governed by the separate render resource profile. | Raster tests, public API regression tests, and CLI behavior. |
| Inline browser raster exhaustion or animation | The shared Web/VS Code DOM policy caps base64 and decoded file bytes plus per-image and aggregate canvas pixels before allocation or DOM insertion. Bounded PNG/GIF/JPEG/WebP structure scans reject APNG, multi-frame or application-controlled GIF, animated WebP, inconsistent dimensions, and unsupported frame containers without attempting pixel decode. | Focused VS Code TypeScript safety tests, Web DOM-safety smoke tests, and generated-policy freshness. |
| Browser navigation is confused with automatic resource loading | The self-contained DOM policy rejects both capabilities. The separate navigable Web policy permits only Mermaid-compatible user-activated navigation on SVG anchors while continuing to reject external image, use, filter, CSS, tracking, script, and event-handler capabilities. | Web DOM-safety matrix plus Playground desktop/mobile link-interaction smoke coverage. |
| Recursive SVG backend exhaustion | Terminal validation resolves same-document `<use>` references and rejects cycles, expanded node counts, and expanded depth before `usvg`; repeated inline images are charged once per expanded occurrence. The sealed XML tree and resolved `usvg` tree retain non-optional node and depth capabilities. Native preparation and encoding use a bounded 8 MiB worker stack. Raw vector SVG remains available for valid diagrams beyond this export capability. | Terminal SVG validation, expanded-tree and repeated-image adversarial tests, and native PNG/PDF depth smoke tests. |
| Expensive vector PDF internals | `PdfOptions` is independent of the PNG/JPG pixel limit. Page geometry remains vector, while localized filter bitmaps have an aggregate 33,554,432-pixel default budget and embedded raster images have separate per-image and aggregate budgets. | PDF planning tests, public API regression tests, and CLI behavior. |
| Parser/layout denial of service | Shared render budgets plus diagram-specific guards such as nesting and Gantt exclude expansion limits. Parser nesting limits remain separate because they protect recursive parse/config surfaces before layout budgets exist. | Core/render unit tests. |
| Raw style declaration breakouts | SVG style declaration helpers reject or escape known declaration and selector breakouts. | Render CSS tests. |
| Malicious or oversized Iconify packs | The consuming builder checks pack and aggregate bytes before decoding; bounds JSON depth, members, and keys; validates ASCII identifiers and finite geometry; accounts icons, aliases, retained bodies, XML plans, and build work with checked arithmetic; resolves aliases iteratively; rejects DTDs, entities, processing instructions, malformed XML, duplicate JSON keys, duplicate IDs, and graph collisions; and publishes no partial mutable registry. | Renderer unit and public contract tests, binding service tests, [complete-collection and synthetic calibration](../performance/ICON_REGISTRY_CALIBRATION_2026-08-04.md), and exact/plus-one fixtures. |
| Active content in admitted icon bodies | Every insertion uses XML-aware deterministic ID scoping, SVG assembly, effective-config sanitization, and post-sanitizer XML validation. Script, event attributes, style elements, `foreignObject`, and dangerous SVG/XLink URLs are removed under both strict and loose configurations; ambiguous sanitizer output fails closed. | Icon threat-matrix tests and SVG/export security regressions. |
| SSRF / redirect / private-network icon fetch (`--allow-network`) | `merman-icon-fetch` resolves DNS once, blocks loopback, link-local, private, and IPv4-mapped/special IPv6 ranges (including across HTTP redirects), bounds response size, and redacts sensitive headers/URLs in diagnostics. | `merman-icon-fetch` SSRF and redirect unit tests. |
| Symlink / TOCTOU file overwrite in CLI batch or `fix` | `merman-fs-tx` uses directory-descriptor (`openat`/dirfd) atomic transactions on Unix and path-validated replacement on Windows, refusing symlink traversal and hard-link aliases when writing outputs or backups. | `merman-fs-tx` and CLI transaction/output-integrity tests. |
| Crate-escaping `include_mmd!` reads during Rustdoc macro expansion | `merman-rustdoc` resolves `include_mmd!` paths strictly within the consuming crate root (`CARGO_MANIFEST_DIR`), rejecting parent-directory traversal and escaping symlinks. | `merman-rustdoc` path-containment tests. |

## Known Residual Risks

| Risk | Impact | Required host action |
| --- | --- | --- |
| Inline parity SVG in a browser with untrusted source | Browser SVG/HTML/CSS interpretation may create XSS or UI-redress risk if a future renderer path leaks active content. | Apply `assertSelfContainedSvgForDom()` or `assertNavigableSvgForDom()` in the Web host, preserve the opaque admission until the real mount boundary, and enforce CSP/isolation appropriate to the product. `ResvgCompatibleSvg` is not browser admission. |
| Trusted site CSS is malicious or compromised | Host CSS can affect rendered output and may include browser-sensitive CSS. | Treat site config and host themes as code. Do not accept them from untrusted users. |
| Policy-allowed references remain loadable downstream | Merman performs no filesystem, package, environment, or network acquisition while constructing or rendering an SDK icon registry. A downstream browser or custom SVG consumer can still resolve a reference that the selected Mermaid/output policy intentionally permits. | Use `assertSelfContainedSvgForDom()` / `assertNavigableSvgForDom()` with the matching `prepare*SvgForDomMount()` helper, CSP, a sandboxed iframe, or the `resvg_safe` export path according to the destination. Do not equate “Merman made no acquisition I/O” with “no later consumer can perform I/O.” |
| `securityLevel = loose` in site config | Loose mode intentionally preserves more Mermaid behavior, including custom links. | Do not enable loose mode for untrusted diagrams unless the embedding context is already sandboxed. |
| `resvg_safe` is mistaken for a complete sanitizer | It targets renderer compatibility, not every browser XSS vector. | Use defense in depth for web embedding: CSP, sandboxing, and a dedicated sanitizer. |
| A host rasterizes sealed SVG without inline-image decode budgets | `resvg_safe` closes resource locations but intentionally allows approved inline raster data URLs; a compact image can still declare expensive dimensions. | Use Merman's PNG/JPG/PDF APIs or apply equivalent encoded-byte, header, frame, per-image pixel, and aggregate pixel limits before the host rasterizer. |
| Dependency vulnerabilities | Parser, XML/HTML, image, and raster dependencies may receive future advisories. | `Security Audit` CI runs `cargo audit` on dependency changes and weekly; triage RustSec and upstream Mermaid advisories against this document. |
| Accepted large graph still consumes CPU inside a layout engine | Cardinality and byte limits reduce worst cases but do not preempt CPU once a graph is admitted. | Use tighter `resources` profiles for untrusted surfaces; add cooperative deadlines as follow-up if host workloads need hard CPU caps. |

## Failure and lifecycle policy

User-controlled syntax, configuration, graph topology, and nesting must fail through the owning
typed error contract rather than reachable `unwrap`, `expect`, or panics. Generated/static data
invariants and tests have different preconditions from untrusted library inputs.

Review depth and resource bounds across construction, projection, cloning, destruction, recovery,
and early exit. An iterative parser alone does not bound a recursive destructor or serializer.
Use explicit traversal and the existing operation/resource controls where input can amplify work;
test representative boundary inputs and cancellation without claiming unlimited-depth support.
Cancellation and resource exhaustion retain their terminal classification. A malformed model or
failed backend must not silently become successful partial output.

## Output Guidance

| Use case | Recommended path | Extra controls |
| --- | --- | --- |
| Golden parity tests | Default typed `RenderTarget::Svg` request | Only compare or store as artifact; do not expose as trusted browser HTML. |
| Editor preview for untrusted markdown | Parity/readable SVG followed by `assertSelfContainedSvgForDom()` or `assertNavigableSvgForDom()`; keep the returned capability opaque and use the matching `prepareSelfContainedSvgForDomMount()` or `prepareNavigableSvgForDomMount()` helper on the actual parsed root and owner document; resvg-safe cleanup is optional preprocessing, not DOM admission | `base-uri 'none'` where possible, CSP, no user-controlled site config, stable diagram IDs, and host-owned iframe/origin isolation where required. |
| Server-side PNG/JPG | Raster APIs, which apply the resvg-safe pipeline and `RasterOptions` pixmap budgets | Keep budgets enabled for untrusted input; use `with_fit_to` for previews and `with_unbounded_size` only for trusted oversized exports. Embedded-image budgets remain independent. |
| Server-side vector PDF | PDF APIs with `PdfOptions` | Select an explicit page policy. Keep filter-rasterization and embedded-image budgets enabled for untrusted input; do not use PNG/JPG unbounded settings as a PDF policy. |
| Trusted internal design system diagrams | Typed SVG request, optionally with a host theme pipeline | Keep trusted theme/icon sources reviewable. |
| User-uploaded Iconify packs | Construct a bounded immutable registry, then render with strict/default configuration | Keep the fixed constructor limits, use a DOM insertion policy plus CSP/sandbox for browser output, or prefer `resvg_safe`/raster export. |

## Alternatives Considered

### Option A: Keep Mermaid parity as default and document explicit security boundaries

**Decision**: Chosen.  
**Pros**: Preserves baseline comparisons, avoids surprising DOM drift, and lets hosts pick the
right output contract.  
**Cons**: Consumers must understand that parity SVG is not a universal browser sanitizer.

### Option B: Always run a strict SVG sanitizer before returning SVG

**Decision**: Rejected for the default path.  
**Pros**: Simpler consumer story for untrusted web embedding.  
**Cons**: Breaks Mermaid DOM parity, removes legitimate Mermaid features such as HTML labels, and
would make upstream fixture comparison less meaningful.

### Option C: Add a future `untrusted_web_svg` preset

**Decision**: Deferred.  
**Pros**: Could provide a stricter browser-embedding contract than `resvg_safe`.  
**Cons**: Requires a precise browser SVG security policy and broader regression corpus; premature
without consumer demand and sanitizer validation.

## Security Regression Checklist

- Diagram-level `%%{init}%%` cannot override default secure keys for effective rendering.
- Init directives reject unknown, null, `__`, `proto`, and `constr` keys while retaining legal
  function and explicit-`undefined` keys from the generated shape.
- Dictionary-style `nodeColors`, `filenameIcons`, and `extensionIcons` preserve valid user keys but
  reject suspicious keys and invalid values.
- Strict-mode click URLs do not emit `javascript:` or other unsafe hrefs.
- Loose HTML labels rendered through `resvg_safe` do not retain `<foreignObject>` or active HTML.
- `resvg_safe` strips unsupported CSS patterns such as `@keyframes`, `:root`, and animation
  declarations, plus active SVG elements, event attributes, unsafe URL attributes, and unsafe
  style/presentation URL values in raw SVG and rendered icon fragments. It also strips external
  image, filter, paint, cursor, and structural resources while leaving anchor navigation outside
  the raster-resource contract.
- Terminal SVG validation resolves local fragment references with the same IRI grammar as `usvg`.
  It rejects cyclic `<use>` expansion and conservatively charges local filter, mask, and clip-path
  definitions once per `<use>`-expanded source element before embedded data URLs are decoded.
- Raster tests keep enforcing size limits for unusually large `viewBox` values before PNG/JPG
  pixmap allocation, while still allowing the same finite geometry through the uncapped SVG path.
- PDF tests keep vector page sizing independent from PNG/JPG limits and enforce separate aggregate
  filter-bitmap and embedded-image decode budgets.
- Resource-limit tests keep enforcing source bytes, Flowchart model cardinality, aggregate label
  bytes, and SVG bytes through Rust and binding surfaces.
- New diagram families identify label, URL, style, and config merge points during admission.

## Success Criteria

| Metric | Target | Measurement |
| --- | --- | --- |
| Secure-key regression coverage | Public render API covered | `cargo nextest run -p merman --features svg --test security_regression` |
| URL sanitizer coverage | Unsafe URL cases stay blocked in strict mode | Core URL tests plus SVG regression tests |
| SVG cleanup coverage | `resvg_safe` output remains XML-parseable and free of known raster hazards | Pipeline and integration tests |
| Raster budget coverage | Oversized intrinsic SVGs do not allocate unbounded PNG/JPG pixmaps | `cargo nextest run -p merman --all-features --test security_regression` |
| PDF budget coverage | Oversized vector page geometry remains supported while filter bitmaps and embedded raster images stay within independent defaults | `cargo nextest run -p merman --all-features --test security_regression` plus PDF planning tests |
| Render resource budget coverage | Oversized source/model/SVG failures classify as resource limits | `cargo nextest run -p merman --features svg --test security_regression`; `cargo nextest run -p merman-bindings-core --features svg,layout-elk` |
| Advisory triage | Every relevant RustSec or upstream Mermaid advisory maps to mitigation, non-applicability, or follow-up | `Security Audit` CI plus updates to this document and `CHANGELOG.md` |
