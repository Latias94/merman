#import "@preview/merman:0.7.0": mermaid-figure, mermaid-profile

#let source = "flowchart TD
  A[Figure wrapper] --> B[Caption]
"

#let figure-profile = mermaid-profile(
  id: "figure-profile",
  typography: (font: "Figure Sans", size: "18px"),
  figure: (
    placement: bottom,
    numbering: "1",
    supplement: [Workflow],
    scope: "parent",
    outlined: false,
    gap: 1em,
    caption-position: top,
    caption-separator: [ -- ],
  ),
)

#mermaid-figure(
  source,
  caption: [Figure wrapper caption],
  profile: figure-profile,
  width: 80%,
  alt: "A merman figure wrapper diagram",
)

#set text(font: "Arial", size: 13pt)

#mermaid-figure(
  source,
  caption: [Document-context figure caption],
  document-context: true,
  profile: figure-profile,
  id: "document-context-figure",
  placement: top,
  caption-position: bottom,
  width: 80%,
)

#mermaid-figure(
  source,
  caption: figure.caption(position: bottom, separator: [ · ], [Explicit caption]),
  profile: figure-profile,
  kind: "diagram",
  placement: none,
  scope: "column",
  numbering: none,
  supplement: none,
)

#mermaid-figure(source, kind: auto, profile: mermaid-profile(figure: (kind: "diagram", supplement: [Workflow])))

#context {
  let figures = query(figure)
  assert.eq(figures.len(), 4)

  let profiled = figures.at(0)
  assert(profiled.body.width == 80%, message: "figure image width should be forwarded")
  assert(profiled.placement == bottom, message: "profile figure placement should be forwarded")
  assert(profiled.scope == "parent", message: "profile figure scope should be forwarded")
  assert(profiled.outlined == false, message: "profile figure outlined should be forwarded")
  assert(profiled.gap == 1em, message: "profile figure gap should be forwarded")
  assert(profiled.caption.position == top, message: "profile caption position should be forwarded")

  let document-context-figure = figures.at(1)
  assert(document-context-figure.placement == top, message: "direct figure placement should override profile")
  assert(document-context-figure.caption.position == bottom, message: "direct caption position should override profile")

  let explicit = figures.at(2)
  assert.eq(explicit.kind, "diagram")
  assert.eq(explicit.placement, none)
  assert.eq(explicit.numbering, none)
  assert.eq(explicit.supplement, none)
  assert.eq(explicit.caption.position, bottom)
  assert.eq(explicit.caption.separator, [ · ])
  assert.eq(explicit.caption.body, [Explicit caption])
  assert.eq(figures.at(3).kind, image)
}

Figure fixture passed.
