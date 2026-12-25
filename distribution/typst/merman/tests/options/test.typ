#import "../../src/options.typ": mermaid-profile, render-config

#set page(width: 10in, margin: 0pt)
#set text(font: "Arial", size: 15pt)

#let default-options = render-config().binding_options
#assert(
  not "scoped_css" in default-options.svg,
  message: "default options JSON must omit removed scoped CSS controls",
)
#assert(
  not "css_override_policy" in default-options.svg,
  message: "default options JSON must omit removed CSS override controls",
)
#let default-options-json = json.encode(default-options)
#assert(
  not default-options-json.contains("scoped_css"),
  message: "encoded default options must omit removed scoped CSS controls",
)
#assert(
  not default-options-json.contains("css_override_policy"),
  message: "encoded default options must omit removed CSS override controls",
)

#assert(not "theme" in default-options)
#assert(not "profile" in default-options.svg)
#assert.eq(default-options.svg.pipeline, "resvg-safe")
#for profile in ("parity", "compact", "auto") {
  let options = render-config(svg-profile: profile, layout: (backend: "shoal")).binding_options
  assert.eq(options.svg.profile, profile)
  assert.eq(options.layout.backend, "shoal")
  assert.eq(options.version, 4)
}
#let compact = mermaid-profile(svg-profile: "compact", layout: (backend: "shoal", adaptation: "none"))
#assert.eq(render-config(profile: compact).binding_options.svg.profile, "compact")
#let override = render-config(profile: compact, svg-profile: "auto", layout: (backend: "dagre")).binding_options
#assert.eq(override.svg.profile, "auto")
#assert.eq(override.layout, (backend: "dagre", adaptation: "none"))
#assert.eq(render-config(profile: (svg_profile: "parity")).binding_options.svg.profile, "parity")
#assert.eq(render-config(theme: "studio").binding_options.theme, "studio")

#let dark-profile = mermaid-profile(theme: "studio", appearance: "dark")
#assert.eq(render-config(profile: dark-profile).binding_options.theme, (preset: "studio", appearance: "dark"))
#assert.eq(
  render-config(profile: dark-profile, appearance: "light").binding_options.theme,
  (preset: "studio", appearance: "light"),
)
#assert.eq(render-config(profile: dark-profile, theme: "paper-cut").binding_options.theme, "paper-cut")
#assert(not "theme" in render-config(profile: dark-profile, theme: "none").binding_options)

#let document = (schema_version: 2, extends: "studio", seed: (accent: "#0052CC"))
#assert.eq(render-config(theme: document).binding_options.theme, document)
#assert.eq(
  render-config(profile: dark-profile, theme: document, appearance: "dark").binding_options.theme,
  (document: document, appearance: "dark"),
)

#let classic = render-config(
  profile: dark-profile,
  theme: "base",
  site-config: (theme: "neutral", themeVariables: (primaryColor: "#111827")),
  background: "transparent",
).binding_options
#assert(not "theme" in classic)
#assert.eq(classic.site_config, (theme: "base", themeVariables: (primaryColor: "#111827",)))
#assert.eq(classic.background, "transparent")

#let opaque = (version: 4, theme: (preset: "studio", appearance: "dark"))
#for config in (
  render-config(options: opaque),
  render-config(profile: mermaid-profile(options: opaque)),
) {
  assert.eq(config.binding_options, opaque)
  assert(not config.infer_context_width)
}

#let typed = render-config(
  theme: "base",
  background: luma(20),
  typography: (size: 12pt),
  site-config: (themeVariables: (primaryColor: rgb("#111827"), primaryTextColor: white)),
  profile: mermaid-profile(layout: (screen_available_width: 14cm), container-height: 90pt),
  layout: (container_width: 36pt, adaptation: "none"),
  container-width: 72pt,
).binding_options
#assert.eq(typed.background, luma(20).to-hex())
#assert.eq(typed.site_config.themeVariables, (
  primaryColor: "#111827",
  primaryTextColor: "#ffffff",
  fontSize: "16px",
))
#assert.eq(typed.layout, (
  screen_available_width: (14cm).pt() * (96 / 72),
  container_width: 96,
  container_height: 120,
  adaptation: "none",
))
#assert.eq(render-config(background: "none").binding_options.background, "transparent")
#assert.eq(
  render-config(options: (background: white, layout: (container_width: 72pt))).binding_options,
  (background: "#ffffff", layout: (container_width: 96)),
)

#assert(not "compatibility" in default-options)
#assert(not "prefer_shoal" in default-options.layout)
#let v12-profile = mermaid-profile(compatibility: "mermaid-12", prefer-shoal: false)
#let v12-options = render-config(profile: v12-profile).binding_options
#assert.eq(v12-options.compatibility, "mermaid-12")
#assert.eq(v12-options.layout.prefer_shoal, false)
#let v13-override = render-config(profile: v12-profile, compatibility: "mermaid-13", prefer-shoal: true).binding_options
#assert.eq(v13-override.compatibility, "mermaid-13")
#assert.eq(v13-override.layout.prefer_shoal, true)
#assert.eq(render-config(profile: (prefer_shoal: true)).binding_options.layout.prefer_shoal, true)

Options contract fixture passed.
