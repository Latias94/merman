; Helix 25.07.1 consumes this file through SyntaxConfig::new.
; Frontmatter body excludes Mermaid's --- delimiters while preserving YAML line
; endings in a single contiguous range for every Mermaid family.

((frontmatter_body) @injection.content
 (#set! injection.language "yaml"))

((comment) @injection.content
 (#set! injection.language "comment"))

; Markdown-looking Mermaid labels are intentionally not injected yet. Most
; family CST nodes still own their quote/backtick delimiters, and Helix does
; not implement Neovim's query offset directive. Injecting those nodes would
; hand invalid Markdown ranges to the child parser.
