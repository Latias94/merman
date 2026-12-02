#import "@preview/merman:0.7.0": (
  analyze-mermaid,
  export-theme-preset,
  mermaid,
  mermaid-profile,
  mermaid-result,
  mermaid-svg,
  merman-capabilities,
  resolve-theme,
  theme-catalog,
)
#import "../../src/render.typ": render-svg-result-with-config, with-document-render-config

#set text(font: "Libertinus Serif", size: 12pt)

#let source = "flowchart LR\nA[Theme] --> B[Appearance]"
#let svg = mermaid-svg.with(id: "theme-v2", pipeline: "readable")
#let catalog = theme-catalog()
#assert.eq(catalog.schema_version, 2)
#assert.eq(catalog.presets.len(), 21)
#assert(catalog.mermaid_themes.contains("forest"))
#assert(catalog.families.any(family => family.id == "flowchart"))
#assert.eq(merman-capabilities().metadata_ids, ("theme-catalog",))

#let studio = export-theme-preset("studio")
#assert.eq(studio.schema_version, 2)
#assert.eq(studio.id, "studio")
#let dark = resolve-theme(studio, appearance: "dark", auto-fix-contrast: true)
#assert(dark.ok)
#assert.eq(dark.resolved.appearance, "dark")
#assert.eq(type(dark.notices), array)
#assert(not "expanded_document" in dark)
#assert(resolve-theme(studio, expand: true).expanded_document != none)
#let invalid = resolve-theme((schema_version: 2, extends: "studio", typography: (base_size_px: "large")))
#assert(not invalid.ok)
#assert.eq(invalid.path, "typography.base_size_px")
#assert(invalid.line > 0 and invalid.column > 0)

#let dark-profile = mermaid-profile(theme: "studio", appearance: "dark")
#let dark-svg = svg(source, profile: dark-profile)
#let light-svg = svg(source, profile: dark-profile, appearance: "light")
#assert(dark-svg != light-svg)
#assert.eq(dark-svg, svg(source, theme: studio, appearance: "dark"))
#assert.eq(light-svg, svg(source, theme: "studio", appearance: "light"))
#assert.eq(svg(source, theme: "forest"), svg(source, site-config: (theme: "forest")))
#assert.eq(svg(source, profile: dark-profile, theme: "forest"), svg(source, theme: "forest"))

#let dark-result = mermaid-result(source, profile: dark-profile)
#assert(dark-result.ok)
#let dark-outcome = dark-result.metadata.theme_outcome
#assert.eq(dark-outcome.mode, "merman_native")
#assert.eq(dark-outcome.preset_id, "studio")
#assert.eq(dark-outcome.appearance, "dark")
#assert.eq(type(dark-outcome.notices), array)
#let source-first = mermaid-result(
  "---\nconfig:\n  theme: forest\n---\n" + source,
  theme: (preset: "studio", precedence: "source"),
)
#assert(source-first.ok)
#assert.eq(source-first.metadata.theme_outcome.mode, "mermaid_parity")
#assert.eq(
  mermaid-result(
    "---\nconfig:\n  theme: forest\n---\n" + source,
    theme: "studio",
    theme-precedence: "source",
  ).metadata.theme_outcome.mode,
  "mermaid_parity",
)
#assert.eq(
  mermaid-result(
    "---\nconfig:\n  theme: forest\n---\n" + source,
    theme: (preset: "studio", precedence: "source"),
    theme-precedence: "host",
  ).metadata.theme_outcome.preset_id,
  "studio",
)

#let opaque = (version: 4, theme: (preset: "studio", appearance: "dark"), svg: (diagram_id: "opaque", pipeline: "readable"))
#assert.eq(mermaid-svg(source, options: opaque), mermaid-svg(source, profile: mermaid-profile(options: opaque)))

#let custom = (schema_version: 2, extends: "studio", seed: (accent: "#0052CC"))
#assert(analyze-mermaid(source, theme: custom, typography: (font: "Arial")).valid)
#assert.eq(svg(source, theme: (version: 2, extends: "studio", seed: (accent: rgb("#0052cc")))), svg(source, theme: custom))
#assert.eq(svg(source, theme: (document: custom, appearance: "dark")), svg(source, theme: custom, appearance: "dark"))
#let background = "#123ABC"
#let opaque-svg = svg(source, theme: custom, background: background)
#let canvas = output => output.split("class=\"merman-theme-canvas\"").at(1).split("</g>").first()
#assert(canvas(opaque-svg).contains("fill=\"" + background + "\""))
#assert(not canvas(svg(source, theme: custom, background: "transparent")).contains("<rect"))
#assert(canvas(svg(source, theme: "forest", background: background)).contains("fill=\"" + background + "\""))

#with-document-render-config(
  config => {
    let result = render-svg-result-with-config(source, config)
    assert(result.ok, message: repr(result))
    assert(lower(result.svg).contains("libertinus serif"))
    assert(result.svg.contains("font-size:16px"))
  },
  theme: custom,
  appearance: "dark",
  pipeline: "readable",
)

#let authored = (
  schema_version: 2,
  extends: "studio",
  typography: (sans: ("Authored Face", "sans-serif"), base_size_px: 12),
)
#with-document-render-config(
  config => {
    assert.eq(config.binding_options.theme, (document: authored, precedence: "host"))
    let result = render-svg-result-with-config(source, config)
    assert(result.ok, message: repr(result))
    assert(result.svg.contains("Authored Face"))
    assert(not lower(result.svg).contains("libertinus serif"))
  },
  theme: (document: authored, precedence: "host"),
)
#with-document-render-config(
  config => {
    let result = render-svg-result-with-config(source, config)
    assert(result.ok, message: repr(result))
    assert(result.svg.contains("Explicit Face"))
    assert(result.svg.contains("font-size:18px"))
  },
  theme: (document: authored),
  typography: (font: "Explicit Face", size: 13.5pt),
)

#let cjk-source = "flowchart LR\nA[中文] --> B[図表]"
#for preset in catalog.presets {
  let base = export-theme-preset(preset.id).typography
  let role = base.body_family
  with-document-render-config(
    config => {
      let result = render-svg-result-with-config(cjk-source, config)
      assert(result.ok, message: preset.id + ": " + repr(result))
      assert.eq(result.metadata.theme_outcome.preset_id, preset.id)
      assert.eq(result.metadata.theme_outcome.appearance, preset.default_appearance)
      assert(result.svg.contains(">中文</text>") and result.svg.contains(">図表</text>"))
      for font in base.at(role) {
        assert(lower(result.svg).contains(lower(font)), message: preset.id + " lost fallback " + font)
      }
      if role == "mono" {
        assert(not lower(result.svg).contains("libertinus serif"))
      } else {
        assert(lower(result.svg).contains("libertinus serif"))
      }
    },
    theme: (preset: preset.id, precedence: "host"),
  )
}

#page(fill: rgb("#111827"))[
  #with-document-render-config(
    config => {
      let result = render-svg-result-with-config(source, config)
      assert(result.ok, message: repr(result))
      assert.eq(result.metadata.theme_outcome.preset_id, "studio")
      assert.eq(result.metadata.theme_outcome.appearance, "dark")
    },
    theme: "studio",
  )
  #context {
    with-document-render-config(
      config => {
        let result = render-svg-result-with-config(source, config)
        assert(result.ok, message: repr(result))
        assert.eq(result.metadata.theme_outcome.appearance, "light")
        assert.eq(config.binding_options.background, "#111827")
      },
      theme: (preset: "studio", appearance: "light"),
      background: page.fill,
    )
  }
  #with-document-render-config(
    config => {
      assert.eq(config.binding_options.site_config.theme, "redux-dark-color")
      let result = render-svg-result-with-config(source, config)
      assert(result.ok, message: repr(result))
      assert.eq(result.metadata.theme_outcome.mode, "mermaid_parity")
    },
  )
  #with-document-render-config(
    config => assert.eq(config.binding_options.site_config.theme, "dark"),
    theme: "default",
  )
  #with-document-render-config(
    config => assert.eq(config.binding_options.background, "#ffffff"),
    theme: "forest",
  )
  #mermaid(source, theme: "studio", document-context: true)
]

#let unknown = mermaid-result(source, theme: "unknown-typst-preset")
#assert(not unknown.ok)
#assert.eq(unknown.operation, "render-svg")
#assert.eq(unknown.svg, none)
#assert.eq(unknown.metadata, none)
#mermaid(source, theme: "unknown-typst-preset", document-context: true, error-mode: "placeholder")

Theme fixture passed.
