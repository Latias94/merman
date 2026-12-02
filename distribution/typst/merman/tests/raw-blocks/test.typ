#import "@preview/merman:0.7.0": mermaid, show-mermaid-blocks

#set page(width: 12cm, margin: 10mm)
#set text(font: "Arial", size: 13pt)

#let small = raw("flowchart TD\nA --> B", block: true)
#let default-image = show-mermaid-blocks()(small)
#let full-width = show-mermaid-blocks(width: 100%)(small)
#assert.eq(default-image.width, auto)
#context {
  let natural = measure(default-image, width: 240pt).width
  assert(natural < measure(full-width, width: 240pt).width)
  assert.eq(measure(mermaid(small, max-width: 300pt), width: 240pt).width, natural)
  assert.eq(measure(mermaid(small, max-width: 12pt), width: 240pt).width, 12pt)
  assert.eq(measure(mermaid(small, max-width: 16), width: 240pt).width, 12pt)
}

#show raw.where(lang: "mermaid-explicit"): show-mermaid-blocks(
  error-mode: "panic",
)

#show raw.where(lang: "mermaid-docctx"): show-mermaid-blocks(
  document-context: true,
  error-mode: "panic",
)

#show raw.where(lang: "mermaid-default-error"): show-mermaid-blocks()

```mermaid-explicit
flowchart TD
  Explicit[Explicit raw block] --> Rendered[Rendered image]
```

```mermaid-docctx
sequenceDiagram
  participant Typst
  participant merman
  Typst->>merman: Render this raw block with document context
  merman-->>Typst: Return SVG bytes
```

```mermaid-default-error
flowchart TD
  Invalid -->
```

Raw block fixture passed.
