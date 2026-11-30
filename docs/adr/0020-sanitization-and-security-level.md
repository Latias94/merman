# ADR-0020: Sanitization and `securityLevel`

## Status

Accepted

## Context

Mermaid uses `common.sanitizeText*` and `utils.formatUrl` to make diagram labels, tooltips, and links
safe-by-default. This behavior is driven by `securityLevel` and other config flags like
`flowchart.htmlLabels`.

For a 1:1 Mermaid clone, these transformations must happen consistently in the headless semantic
model so downstream renderers (SVG/Canvas/UI wrappers) can match Mermaid behavior.

## Decision

- Implement a Mermaid-inspired sanitizer in `merman-core`:
  - `sanitize::sanitize_text` and `sanitize::sanitize_text_or_array`
  - `sanitize::remove_script` for strict/antiscript levels
  - HTML5 recovery uses `html5ever` before tree-based policy traversal and explicit HTML/XHTML
    serialization (see the revised ADR-0021).
  - Tag/attribute validation uses DOMPurify default allowlists generated from the pinned DOMPurify version
    (see ADR-0024).
  - `dompurifyConfig` coverage is incremental; currently supported keys include:
    - `ALLOWED_TAGS` / `ADD_TAGS` / `FORBID_TAGS`
    - `ALLOWED_ATTR` / `ADD_ATTR` / `FORBID_ATTR`
    - `ALLOW_ARIA_ATTR` / `ALLOW_DATA_ATTR` / `ALLOW_UNKNOWN_PROTOCOLS`
    - `ADD_URI_SAFE_ATTR` / `ADD_DATA_URI_TAGS`
    - `KEEP_CONTENT`
- Implement URL formatting in `utils::format_url` (Mermaid `utils.formatUrl` parity):
  - if `securityLevel != loose`, sanitize URLs using a Rust port of `@braintree/sanitize-url@7.1.2`
    (Mermaid dependency), returning `about:blank` for unsafe schemes and normalizing some http/https URLs
- Apply sanitization/formatting at the semantic-model boundary:
  - Flowchart: node labels, edge labels, tooltips, and click link URLs
  - State: layout `nodes[].label`, `edges[].label`, and note text in layout nodes
- Sanitize `%%{init}%%` configuration before merging it:
  - use the generated Mermaid 11.16 `configKeys` shape from ADR-0019;
  - remove unknown keys, null values, and keys containing `__`, `proto`, or `constr` pollution
    patterns at every ordinary object level;
  - preserve dictionary-style user keys only for `nodeColors`, `filenameIcons`, and
    `extensionIcons`, validating their values with the upstream patterns;
  - extract the directive-only `config` wrapper before shape validation, sanitize its contents, and
    then map it into the detected diagram namespace;
  - remove attempts to set `secure`, then recursively filter the effective diagram config with the
    site's secure list.
- Mermaid's value artifact contains six secure keys. Merman's default site policy also protects
  `themeCSS` and `dompurifyConfig`. The diagram's YAML `config` map admits top-level keys from the
  generated config shape, built-in and registered diagram namespaces, and current layout
  configuration. Reserved prototype and host policy keys are removed before publishing source
  metadata or merging into effective config. Grid validates literal placement IDs under its
  own dictionary policy.

## Source presentation admission (2026-09-16)

The source-to-site merge boundary applies one presentation-value admission policy to both YAML
frontmatter and init directives. It runs after legacy font normalization and secure-key filtering,
and before theme calculation. Trusted host config bypasses this source policy; an explicit host
`secure` list may additionally lock fonts or `themeVariables`.

Every string leaf in `themeVariables`, font family, size, and weight fields, and the color and
paint settings used by Radar, Treemap, Journey, and C4 must be complete CSS component-value
sequences. The `cssparser` tokenizer handles
CSS escapes. Admission rejects declaration/rule boundaries, comments, incomplete strings/functions,
resource functions, host-variable substitution, markup and entity encodings that could change the
value after validation. Pure color, numeric, calculation and shadow functions are admitted with
bounded nesting. Invalid object fields are removed so trusted defaults survive; invalid array
entries become null without shifting positions. Source parsing remains shape-compatible with
Mermaid, but its historical ASCII-only theme-value regex is replaced by this shared value boundary.

This replaces the former blanket font/themeVariables lock. The original balanced-braces font
injection regression remains covered: balanced CSS is not necessarily a single safe value.
Output-consumer policies still own stylesheet scoping, browser mounting, and raster resource
closure. This boundary neither parses arbitrary stylesheets nor claims that parity SVG is safe to
mount in an arbitrary browser document.

## Consequences

- The headless model aligns better with Mermaid defaults and security behavior.
- Directive validation recognizes function and explicit-`undefined` keys from the shape artifact,
  rather than accepting only keys that happen to have JSON defaults.
- The current sanitizer is a targeted implementation driven by upstream test cases and common
  patterns; full DOMPurify parity (and `dompurifyConfig`) remains an explicit follow-up item.
