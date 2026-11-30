#import "@preview/merman:0.7.0": mermaid, mermaid-result, mermaid-svg
#import "../../src/options.typ": config-with-context-width, context-text-style, mermaid-profile, render-config
#import "../../src/render.typ": render-svg-result-with-config, with-document-render-config
#import "../../src/units.typ": context-width-css-px, typst-length-to-css-px

#set page(width: 12cm, margin: 10mm)
#set text(font: "Arial", size: 13pt)

#assert.eq(typst-length-to-css-px(72pt), 96)
#assert.eq(context-width-css-px(float.inf * 1pt), none)
#assert.eq(context-text-style("Arial", 12pt).font_size_px, 16)
#assert.eq(context-text-style("Arial", 16).font_size_px, 16)
#assert.eq(context-text-style("Arial", 16.5).font_size_px, 16.5)
#assert.eq(context-text-style((), none), none)
#assert.eq(context-text-style((), 12pt), (font_size_px: 16))
#assert.eq(
  context-text-style((name: "Inria Serif", covers: "latin-in-cjk"), 12pt).font_stack,
  ("Inria Serif",),
)
#let inferred-width-config = config-with-context-width(render-config(), typst-length-to-css-px(72pt))
#assert.eq(inferred-width-config.binding_options.layout.container_width, 96)
#assert.eq(inferred-width-config.binding_options.version, 4)
#assert(not "presentation" in inferred-width-config.binding_options)
#assert(not "host_theme" in inferred-width-config.binding_options)
#let inferred-width-explicit-height = config-with-context-width(
  render-config(profile: mermaid-profile(container-height: 111), container-height: 222),
  typst-length-to-css-px(72pt),
)
#assert.eq(inferred-width-explicit-height.binding_options.layout, (
  container_width: 96,
  container_height: 222,
))
#let height-only = (container_height: 222)
#assert.eq(
  config-with-context-width(render-config(layout: height-only), 96).binding_options.layout,
  (container_width: 96, container_height: 222),
)
#let profile-with-layout-width = mermaid-profile(layout: (container_width: 333))
#for config in (
  render-config(profile: profile-with-layout-width, layout: height-only),
  render-config(profile: mermaid-profile(container-width: 333), layout: height-only),
  render-config(layout: height-only, container-width: 444),
) {
  assert.eq(
    config-with-context-width(config, 96).binding_options.layout,
    (container_width: 96, container_height: 222),
    message: "a replacement layout without width should inherit the document width",
  )
}
#let explicit-layout = (container_width: 444, container_height: 222)
#assert.eq(
  config-with-context-width(render-config(layout: explicit-layout), 96).binding_options.layout,
  explicit-layout,
)
#let opaque = (version: 4, layout: height-only)
#for config in (
  render-config(options: opaque, typography: (font: "")),
  render-config(profile: mermaid-profile(options: opaque), typography: (font: "")),
) {
  assert.eq(config-with-context-width(config, 96).binding_options, opaque)
}
#let inferred-style = context-text-style(("Arial", "sans-serif"), 12pt)
#let preset-config = render-config(theme: "studio", appearance: "dark", context-text-style: inferred-style)
#assert.eq(preset-config.binding_options.theme, (
  document: (
    schema_version: 2,
    extends: "studio",
    typography: (sans: ("Arial", "sans-serif"), base_size_px: 16),
  ),
  appearance: "dark",
))
#let explicit-theme = (schema_version: 2, extends: "studio", typography: (title_weight: 700))
#let themed-config = render-config(
  profile: mermaid-profile(theme: explicit-theme, typography: (size: "18px")),
  typography: (font: "Direct Sans"),
  context-text-style: inferred-style,
)
#assert.eq(themed-config.binding_options.theme.typography, (
  title_weight: 700,
  sans: ("Direct Sans", "sans-serif"),
  base_size_px: 18,
))
#let inherited-theme = (
  schema_version: 2,
  extends: "monograph",
  typography: (body_family: "mono", serif: ("Georgia", "serif"), title_weight: 700),
)
#assert.eq(
  render-config(theme: inherited-theme, typography: (font: "Courier New")).binding_options.theme.typography,
  (body_family: "mono", serif: ("Georgia", "serif"), title_weight: 700, mono: ("Courier New", "monospace")),
)
#let large-text-config = render-config(theme: explicit-theme, context-text-style: context-text-style("Arial", 30pt))
#assert.eq(large-text-config.binding_options.theme.typography.base_size_px, 24)
#assert.eq(large-text-config.binding_options.theme.typography.sans, ("Arial", "sans-serif"))
#let classic-config = render-config(theme: "forest", context-text-style: inferred-style)
#assert(not "theme" in classic-config.binding_options)
#assert.eq(classic-config.binding_options.site_config, (
  theme: "forest",
  fontFamily: "Arial, sans-serif",
  themeVariables: (fontFamily: "Arial, sans-serif", fontSize: "16px"),
))
#let classic-stack = ("Source Serif 4", "Comma, \"Quotes\"", "SeRiF")
#let classic-family = "\"Source Serif 4\", 'Comma, \"Quotes\"', SeRiF"
#let escaped-classic = render-config(typography: (font: classic-stack)).binding_options.site_config
#assert.eq(escaped-classic.fontFamily, classic-family)
#assert.eq(escaped-classic.themeVariables.fontFamily, classic-family)
#assert.eq(
  render-config(typography: (font: "Both 'and \"\\Line\nBreak")).binding_options.site_config.fontFamily,
  "\"Both 'and \\\"\\\\Line\\a Break\"",
)
#assert.eq(render-config(theme: "studio", typography: (font: ())).binding_options.theme, "studio")
#let profile-layout-width-config = config-with-context-width(
  render-config(profile: profile-with-layout-width),
  typst-length-to-css-px(72pt),
)
#assert.eq(
  profile-layout-width-config.binding_options.layout.container_width,
  333,
  message: "profile layout width should take precedence over document context width",
)
#let profile-shorthand-width-config = config-with-context-width(
  render-config(profile: mermaid-profile(container-width: 333)),
  typst-length-to-css-px(72pt),
)
#assert.eq(
  profile-shorthand-width-config.binding_options.layout.container_width,
  333,
  message: "profile container-width should take precedence over document context width",
)
#let replacement-site-config = render-config(
  profile: mermaid-profile(site-config: (theme: "dark", fontFamily: "Profile Sans")),
  site-config: (theme: "neutral"),
)
#assert.eq(
  replacement-site-config.binding_options.site_config,
  (theme: "neutral"),
  message: "a direct site-config should replace the profile object",
)
#let full-layout-config = render-config(
  profile: mermaid-profile(container-width: 333, container-height: 222),
  layout: (container_width: 444, container_height: 555),
)
#assert.eq(full-layout-config.binding_options.layout.container_width, 444)
#assert.eq(full-layout-config.binding_options.layout.container_height, 555)
#assert.eq(
  context-text-style(
    ((name: "Inria Serif", covers: "latin-in-cjk"), "Noto Serif CJK SC"),
    12pt,
  ).font_stack,
  ("Inria Serif", "Noto Serif CJK SC"),
)

#let source = "flowchart LR
  A[Document font] --> B[Context render]
"

#block(width: 72pt)[
  #with-document-render-config(
    config => {
      assert.eq(config.binding_options.layout, (container_width: 96, container_height: 222))
      let result = render-svg-result-with-config(source, config)
      assert(result.ok, message: repr(result))
    },
    profile: profile-with-layout-width,
    layout: height-only,
  )
]

#let quoted-svg = mermaid-svg(source, theme: "forest", pipeline: "readable", typography: (font: classic-stack))
#assert(quoted-svg.contains("font-family:\"Source Serif 4\",'Comma, \"Quotes\"',SeRiF"))

#for (preset, role, fallback) in (("monograph", "serif", "serif"), ("blueprint", "mono", "monospace")) {
  let config = render-config(theme: preset, pipeline: "readable", context-text-style: context-text-style("Document Font", 12pt))
  let patch = config.binding_options.theme.typography
  assert.eq(patch.at(role), ("Document Font", fallback))
  assert(not "body_family" in patch)
  let result = render-svg-result-with-config(source, config)
  assert(result.ok, message: repr(result))
  assert(result.svg.contains("\"Document Font\", " + fallback))
}

#let null-typography = mermaid-result(
  source,
  theme: (schema_version: 2, extends: "studio", typography: none),
  typography: (font: "Arial"),
)
#assert(not null-typography.ok and null-typography.message.contains("typography"))

#let explicit-svg = mermaid-svg(source, id: "context-explicit", pipeline: "readable")
#assert(explicit-svg.contains("context-explicit"), message: "explicit render should use direct options")
#assert(not explicit-svg.contains("Arial"), message: "default render must not inherit Typst document font")
#assert(not explicit-svg.contains("17.333"), message: "default render must not inherit Typst text size")

#let direct-svg = mermaid-svg(
  source,
  id: "context-direct",
  pipeline: "readable",
  typography: (font: "Explicit Sans", size: "18px"),
  container-width: 444,
)
#assert(direct-svg.contains("Explicit Sans"), message: "direct typography should be usable without context")
#assert(not direct-svg.contains("Arial"), message: "SVG export should remain explicit-only")

#let typst-length-svg = mermaid-svg(
  source,
  id: "context-typst-length",
  pipeline: "readable",
  theme: "studio",
  typography: (font: "Typst Length Sans", size: 12pt),
)
#assert(typst-length-svg.contains("16px"), message: "12pt typography must become 16 CSS px")
#assert(not typst-length-svg.contains("12pt"), message: "Typst point units must not leak into SVG layout")

#mermaid(
  source,
  document-context: true,
  theme: "studio",
  appearance: "dark",
  id: "context-enabled",
  width: 100%,
)

#mermaid(
  source,
  document-context: true,
  id: "context-direct-width",
  container-width: 444,
  width: 100%,
)

#mermaid(
  source,
  document-context: true,
  id: "context-direct-layout",
  layout: (container_width: 333),
  width: 100%,
)

#mermaid(
  source,
  document-context: true,
  id: "context-profile-layout",
  profile: mermaid-profile(layout: (container_width: 333)),
  width: 100%,
)

Context fixture passed.
