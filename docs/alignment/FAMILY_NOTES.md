# Family Compatibility Notes

These notes describe family-specific limits and interpretation rules that are useful when choosing
or debugging an output. They complement the [parity policy](PARITY_POLICY.md),
[configuration contract](CONFIG_FRONTMATTER_SUPPORT.md), and
[semantic-label contract](SEMANTIC_LABEL_PARITY.md). They do not enumerate supported syntax,
duplicate fixture inventories, or record successful gate runs.

The [selected source graph](README.md#machine-authorities), family capabilities, compare facts,
and per-family baseline manifests own current admission. Historical input names and controlled
experiments retain their original scope; they do not establish support for a later Mermaid
release. Families without a special note use the shared contracts and their executable evidence.

Langium `STRING` values decode `\b`, `\f`, `\n`, `\r`, `\t`, `\v`, and `\0` as control characters;
other escaped characters lose the backslash without Unicode, hexadecimal, or octal decoding.
Editor selections retain the authored token range. This conversion does not apply to Treemap's
literal `STRING2` terminal.

Shared Langium common terminals retain NEL as payload and treat BOM as ECMAScript whitespace.
Once a trailing `%%` comment starts, later percent pairs and quotes belong to that comment through
physical CR/LF or EOF. Block descriptions preserve the first line separator in a whitespace run,
including Unicode line/paragraph separators, while removing the run's remaining indentation.
The public preprocessing pipeline normalizes authored CR/CRLF to LF; editor payload selections
continue to reference the original source rather than the normalized value.

SVG accessibility nodes consume the complete nonempty DB title and description. Sanitization can
expose trailing title spaces or description newlines after removing markup, and SVG emission
preserves those characters. Each emitted node has a matching root ARIA reference; a sanitized
empty string emits neither. This does not change visible diagram-title handling.

## Architecture

Bracketed unquoted titles retain literal quote characters; a quote inside such a title does not
open a separate multiline string. Authored empty icon text remains present in semantics but uses
the default service background. A nonempty whitespace-only icon string still selects icon text.

Compound layout is a source-backed headless approximation of Cytoscape/FCoSE. Service body/label
unions, group expansion, operation randomness, and host text measurements can all affect geometry;
a seed makes a reference reproducible without proving pixel identity with an arbitrary browser run.
Architecture labels lack shared `data-id` attributes, so semantic-label admission uses the direct
owning edge group and path, rejects ambiguous repeated text, and requires exact label geometry.

Shoal draws the visible diagram title above the final drawing bounds, including exterior edge
ink. A body title takes precedence over the frontmatter title. Fit-width output wraps the title
within the request after reserving both Architecture and Theme v2 canvas padding. SVG preserves
the measured line widths. Accessible titles and descriptions retain their own SVG nodes.
Mermaid-compatible Architecture follows the upstream accessibility DOM.

`normalized` in an Architecture fixture name records import provenance, not a separate grammar
mode or a parser-only exemption. Historical Mermaid 11.12.3 CLI rejections do not classify the
current corpus. The [input sources](../../fixtures/architecture/) and
[baseline manifest](../../fixtures/upstream-svgs/architecture/_baseline-manifest.json) own current
input bytes, inclusion, and provenance; do not recreate an exclusion from the suffix.

Shoal checks group headings against the routed legs through the entire title band. A heading
moves to a continuous free interval when one fits, and its row widths are carried into SVG.
If it remains struck, SVG cuts out the shaft at the heading and retains the endpoint markers.

Owners: [parser](../../crates/merman-core-graph/src/architecture.rs),
[Architecture layout and SVG](../../crates/merman-render-graph/src/architecture/mod.rs),
[Shoal layout adapter](../../crates/merman-render/src/architecture/shoal.rs),
[layout tests](../../crates/merman-render/tests/architecture_layout_test.rs),
[SVG tests](../../crates/merman-render/tests/architecture_svg_test.rs), and
[semantic-label admission](SEMANTIC_LABEL_PARITY.md).

## C4

Quoted macro values use ECMAScript whitespace trimming for semantics while editor facts retain
their authored ranges. Physical newlines are admitted inside quoted tokens; formatting an entire
macro across lines outside such a token remains invalid. Explicit source line breaks are resolved
before wrapping; decoded final rows do not reinterpret literal entity-encoded `<br>` text.

Mermaid's screen-derived width limit needs an explicit host input in a headless operation.
`LayoutOptions::screen_available_width` projects browser `screen.availWidth`; when absent, C4 uses
the operation's container width. Text wrapping can consequently differ between hosts. Relationship
offsets belong to their ordered relation and named field. Browser text differences do not excuse
incorrect shape intersections or swapped offsets.

C4 numeric values follow the selected database's JavaScript `parseInt` semantics, including
binary64 rounding and signed zero. Relationship offset slots contain converted numbers, while
named offsets supplied in color slots remain strings. The SVG renderer applies
`parseInt(String(offset))` to both forms before positioning labels; a numeric `1e21` therefore
becomes an offset of `1`, while an unconverted decimal string retains its full integer prefix.

Shoal places cards above child boundaries in mixed scopes, including with automatic columns.
Relationship offsets request a caption position near the routed shaft and leave the card grid
and route geometry independent of that request. Shoal uses its regular placement when the
requested position collides with ink or is too far from its shaft.

Deployment nodes use solid outlines, and logical boundaries use dashed outlines. External cards
have dashed outlines in Shoal and with Theme v2. These modes render relationship links using the
shared sanitized SVG navigation policy and emit descriptions as SVG titles, including on
uncaptioned relationships. The classic Mermaid-compatible renderer emits shafts and text as
siblings, with relationship links and descriptions retained in the semantic model.

Shoal checks the center and both sides of a boundary heading against painted shafts and
marker bounds. It keeps the center when clear and uses the fewest crossings when every seat
is occupied. SVG keeps the measured row widths and cuts affected shafts behind struck titles.

Owners: [C4 parser](../../crates/merman-core-graph/src/c4/parse.rs),
[C4 layout](../../crates/merman-render-graph/src/c4/layout.rs),
[relation geometry tests](../../crates/merman-render/tests/c4_relation_geometry_test.rs), and
[public typed-render tests](../../crates/merman/tests/c4_typed_render.rs).

## Class

Interaction lines restore the initial lexer state at their line ending, so following accessibility
directives retain both their semantic values and original editor payload spans.

Final HTML title bounds use the displayed XHTML font, including the title weight, separately from
the wrapping-budget probe. Text measurements can change ELK placement and terminal bends. The
[Class residual contract](SEMANTIC_LABEL_PARITY.md#class-elk-measurement-residuals) explains the
required identities, node-side attachment, presentation, and exact signed geometry; it provides
the maintained rationale for the canary's residual entries.

Generic parameters are authored type text, including the value `group`; they do not select
namespace sizing. Quoted `cssClass` target lists retain each comma-separated fragment's whitespace
for lookup, as the selected DB does. Use `"A,B"` to target both declared classes A and B;
`"A, B"` does not match B through its space-prefixed second fragment.

Aggregation's `o` wins a lexer tie before a quoted or Unicode endpoint, while a longer ASCII
word such as `other` remains one name. Generic suffixes and quoted-name selections retain their
own source ranges through navigation and rename. Block members are trimmed before HTML cleanup;
spaces exposed by a removed trailing comment remain significant when detecting static or abstract
markers. Colon members retain their earlier label-cleanup stage. The
[aggregation boundary tests](../../crates/merman-core/tests/class_aggregation_boundary_parity_test.rs)
and [member cleanup tests](../../crates/merman-core/tests/class_member_sanitization_order_parity_test.rs)
own these selected-source contracts.

Member fields use ECMAScript trimming throughout token replay, semantic construction and authored
editor selections. NEL remains literal text while BOM is boundary whitespace. Method parsing
follows the selected unanchored, greedy, non-dotall signature expression: a Unicode line separator
ends a name or parameter group, but the optional separator after `)` can cross one line boundary.
Removing a trailing static/abstract marker does not trim the return type again. A method without
a matching signature fails semantic construction while the source snapshot retains later editor
facts. The [method-signature tests](../../crates/merman-core/tests/class_method_signature_parity_test.rs)
own valid, invalid and recovered inputs.

Accessibility prefixes consume only ECMAScript whitespace around their delimiters, including
physical line boundaries. Common sanitization owns newline folding after HTML cleanup; a family
DB must not fold the raw description first. Cardinality labels use ECMAScript trimming as well.
Adjacent class-name terminals concatenate after skipped whitespace, and editor selections cover
the complete authored name while retaining generic suffixes. Quoted or generic terminals finish
that name; annotation bodies retain their own single-token production. Partially quoted names
with a generic inside the quote retain navigation but withhold group rename when a contiguous
replacement cannot preserve their delimiters. Accessibility keywords apply only in their initial
lexical context. Empty description blocks emit no statement: they can precede another statement,
but their own physical line remains invalid under Class's statement grammar. Owners:
[text normalization tests](../../crates/merman-core/tests/jison_text_normalization_parity_test.rs).

Numeric-leading class names retain their authored semantic identity; the DOM prefix does not
rename the class or merge it with a separately declared `classId-*` name. The selected DB applies
its numeric target prefix only inside CSS-class and link assignment; tooltip and callback lookup
retain their own raw targets. Quoted note bodies preserve leading and trailing whitespace in
semantics and editor facts.

Quoted namespace IDs preserve authored whitespace, so `N` and `N ` remain distinct groups,
including their qualified descendants. Comma-separated click targets apply link, callback and tooltip
metadata to each existing class without creating missing targets. Editor references and rename ranges
track each target separately, preserving authored whitespace and generic suffixes. Ordinary SVG class labels use
the first authored `color` declaration, while HTML labels retain the CSS declaration order.

Owners: [HTML typography tests](../../crates/merman-render/tests/class_html_typography_test.rs) and
[SVG/layout integration](../../crates/merman-render/tests/class_svg_test.rs).
The [node DOM regressions](../../crates/merman-render/tests/class_mermaid12_dom_test.rs) and
[source-color tests](../../crates/merman-render/tests/class_source_color_parity_test.rs) own the
corresponding namespace, link, and output-specific color contracts.

## Cynefin

The generated Mermaid `base` palette with `themeVariables.darkMode: true` retains light domain
fills and the light canvas. Merman checks inferred label ink against those composited surfaces and
uses a readable foreground when one color can cover them. Explicit text and label colors remain
author-controlled. The generated Mermaid theme table remains the reference for resolved source
values. [SVG tests](../../crates/merman-render/tests/cynefin_svg_test.rs)

Theme v2 Cynefin uses the configured plot size as a minimum. Measured cards can enlarge the
plot and the Confusion ellipse. Transition captions are anchored at the midpoint of the drawn
quadratic. The Mermaid compatibility layout retains its fixed plot and caption coordinates.

## ER

Empty or whitespace-only accessibility description blocks emit no assignment and preserve an
earlier description. NEL is a value character rather than ECMAScript whitespace. This shares
Sequence and State's assignment behavior while retaining each family's statement boundaries.

Numeric tokens take precedence over unquoted entity text: `12abc` declares `12` before `abc`,
including when the latter owns an alias or relationship. Quote the name to retain a single
numeric-leading identity. Attribute backticks delimit a word even without surrounding whitespace.
Subgraph IDs use ECMAScript trimming in both the semantic DB and editor facts; selections retain
the canonical ID's original source range. Ordinary quoted entity names retain their padding.
Rename quotes a replacement when adjacent parser-owned entities would otherwise join into one
token, preserving the other entity and relationship endpoints. Numeric-leading replacements also
remain one entity. Existing quoted tokens keep their delimiters; style and class target lists keep
their parser-owned unquoted syntax. Editor token spans retain the authored delimiters separately
from the selected name.

Relationship statements create both endpoint entities before resolving completed subgraph IDs.
The same-name entity remains in the semantic DB, preserving later entity IDs, aliases and source
styles; the render projection filters it when the subgraph owns that ID. Style targets and
`classDef` names use their exclusive lexical context, so keyword spellings remain valid there.

Empty backtick attribute bodies change lexical state without emitting a word. Ordinary attribute
words follow the selected case-insensitive character range, including micro-sign folding; quoted
bodies retain their wider alphabet. Unicode whitespace inside an already started attribute or
`STYLE_TEXT` token stays literal when that token's character class admits it. At a style token
boundary, the earlier ECMAScript whitespace rule applies. Style separators retain the exclusive
lexer context through the physical newline; invalid components do not become CSS payload text.
Editor payload selections retain the full consumed tokens independently of compacted style values.
Failed generic-attribute lookahead reuses its proven nonmatching suffix, and skipped empty bodies
participate in the existing cooperative scanner checkpoints. Owners:
[attribute/style regressions](../../crates/merman-core/tests/er_attribute_style_test.rs) and
[prepared-output regressions](../../crates/merman-render/tests/parser_parity_render_test.rs).

Repeated style-class assignments retain their last-occurrence precedence: `red,blue,red` applies
red last. Inline source styles still override class definitions. Source text styles reach HTML
subgraph titles; ordinary SVG subgraph titles use the configured theme title role and inherited
typography, following the selected cluster painter. Ignored SVG source styles do not block typed
theme colors or fonts. Entity labels retain their own source-style behavior.

Ordinary Dagre and ELK relationship labels use `createText`'s source-owned 200px default width,
independent of `flowchart.wrappingWidth`. Prepared label rows and dimensions are shared by layout
and SVG. HTML follows the selected Markdown wrapping policy and can overflow for unbreakable words;
SVG word rows still wrap. SVG reserves the selected two-pixel background padding separately from
the centered text bounds. Dagre retains zero-size relationship label wrappers for empty roles;
ELK and Swimlane omit those empty-role terminals through their shared painter. Ordinary
whitespace-only SVG roles retain background padding without visible text. Browser fonts can change
the selected row boundaries.

An explicit `layout: swimlane` selects the bundled provider directly from ER's measured entities,
relationships and compound memberships. Its generated relationship-label nodes use non-Markdown text,
the Flowchart wrapping width and root `htmlLabels`; lane titles separately follow
`flowchart.htmlLabels`. Layout owns the prepared label terminals and lane paint geometry, so SVG
does not parse or lay out the graph again. Sanitized HTML font sizes participate in label measurement
and output while preserving the configured wrapping width. Class and State retain their own provider
selection.

Font shaping can select different wrapped rows in browser and headless output; each local row
reserves its resolved font height. Inline icons retain the shared advance estimates, with the styled
text viewport as a lower bound. This does not establish exact combined icon/text bounds or loaded
icon assets.

The selected upstream Swimlane provider fails on ER self-loops. Merman reports this boundary as
an explicit model error instead of emitting a successful diagram with missing relationships.
Use Dagre or ELK when ER relationships include self-loops. Fonts, browser bounds and hand-drawn
primitives retain the shared artifact limits; this backend does not establish pixel identity.

Owners: [ER provider adapter](../../crates/merman-render-graph/src/er/swimlane_layout.rs),
[shared measured graph](../../crates/merman-render-core/src/swimlane/flat.rs), and
[ER Swimlane tests](../../crates/merman-render/tests/er_swimlane_test.rs).
The [endpoint and lexical-scope regressions](../../crates/merman-core/tests/er_keyword_endpoint_parity_test.rs)
and [ordinary relationship wrapping tests](../../crates/merman-render/tests/er_relationship_wrapping_test.rs)
own the corresponding semantic and terminal contracts.
The [class-order regressions](../../crates/merman-render/tests/er_class_order_parity_test.rs) and
[subgraph theme tests](../../crates/merman-render/tests/er_subgraph_theme_test.rs) own source-style
precedence and visible subgraph title ownership.

## Error

Suppressed parse failures can produce the typed Error artifact. A State input stored in
`fixtures/error/` tests that failure path; it does not establish support for the rejected State
syntax. Version labels follow the selected runtime identity.

Owners: [Error fixtures](../../fixtures/error/),
[compare policy](../../crates/xtask/src/cmd/compare/diagrams.rs), and
[Info/Error SVG tests](../../crates/merman-render/tests/info_error_svg_test.rs).

## Event Modeling

`entity`, `note`, and `gwt` remain in canonical semantics, reference validation, and editor facts.
The render projection omits them because the selected Mermaid DB/renderer consumes frames and data
entities instead of those AST collections. Do not invent visible boxes for grammar-only constructs.
Data type names do not select distinct HTML/Markdown renderers. Local data labels emit escaped
text; browser HTML injection, non-breaking-space serialization, and measured wrapping retain a
bounded compatibility difference.

Hidden comments may begin immediately after scalar fields without intervening whitespace. Explicit
source references remain in authored order, including repeated occurrences, in semantics and editor
facts. Layout selects each matching source frame once in frame declaration order, following the
upstream DB's frame-membership rule.

Event Modeling's selected `EM_*` metadata terminals have their own lexer and converter behavior.
A leading horizontal gap on the same line can select metadata before hidden whitespace; a newline
and its following indentation are consumed together, exposing identifiers that shadow those
terminals. Accepted metadata retains the complete raw token, including its directive prefix and
block delimiters, before DB sanitization. Blocks may be followed by another statement on the same
line, and each editor payload selects the authored whole token. Rejected metadata keeps later
independent entity and frame facts available during recovery. Failed block lookahead reuses a
known unclosed suffix instead of rescanning it for each recovered line. Scalar separators follow
ECMAScript whitespace, including BOM while retaining NEL as a non-separator.

Owners: [parser](../../crates/merman-core-structured/src/eventmodeling.rs),
[semantic/editor contract tests](../../crates/merman-core/tests/eventmodeling_contract.rs),
[SVG emitter](../../crates/merman-render-structured/src/eventmodeling/svg.rs), and
[SVG tests](../../crates/merman-render/tests/eventmodeling_svg_test.rs).

## Flowchart

Dagre and ELK are separate layout paths selected through the
[configuration contract](CONFIG_FRONTMATTER_SUPPORT.md). The source-backed ELK probe lane checks
the Mermaid-reachable adapter surface; it is not a promise to implement every Eclipse ELK option.
Stable source edge identity must survive import, routing, label projection, and SVG emission.

`A&B --> C` links the single node `A&B` to `C`. Horizontal whitespace on both sides of
the ampersand in `A & B --> C` groups the two source nodes and produces two edges.

Flowchart IDs can contain punctuation such as `#`, `:`, `*`, and `\`. The lexer gives
`:::` and link operators their Mermaid token boundaries. For example, `#:*:::hot`
assigns the class `hot` to the node `#:*`.

A bare `direction` inside a subgraph declares a vertex. Mermaid 12.3 matches direction
statements through the rest of the line, including text before `direction`. Whitespace after
`direction` can cross physical lines. Values match as prefixes in `TB`, `BT`, `RL`, `LR`, `TD`
rule order, so `direction LRfoo` sets `LR` and `direction LRfoo direction TB` sets `TB`.
The editor offers direction-value edits when a single match determines the statement's extent.
An indented `class direction LR` selects `LR` for the subgraph. Immediately after a subgraph's
`end`, that keyword consumes the indentation, so the same class statement fails to parse.
Renaming a node to `direction` checks each class binding against these rules. Merman retains its
semicolon statement boundary for compact input such as `subgraph TOP;direction TD;A-->B;end`.
Semicolons inside node and edge labels belong to the label. The Tree-sitter grammar used
for highlighting recognizes direction statements at the start of a statement. For input such as
`A --> direction LR`, use the semantic parser to determine the subgraph direction. Owners:
[12.3 regressions](../../crates/merman-core/src/diagrams/flowchart/mermaid_12_3_tests.rs).

Mermaid counts an unmatched initial marker when measuring a link. Both `A o--> B` and
`A o==> B` have a normal stroke and length 2. ASCII output preserves the authored circle
at the source and the arrowhead at the target.

For a split label with different endpoint markers, as in `A o-- label --x B`, Mermaid
12.3.0 reports `INVALID` for type and stroke and omits the length. Merman's model retains
the authored markers, stroke and numeric length used by ASCII. The compatibility JSON and
SVG for this split form still differ from Mermaid's fallback. See the [ASCII Flowchart contract](../rendering/ascii/FLOWCHART_SUPPORT.md).

Subgraph membership for grouped chains reverses the group order while retaining authored order
within each ampersand group. First-owner filtering and dropped-member diagnostics consume that
same membership sequence; node declarations and edge expansion retain their independent source
orders. Nested and repeated subgraphs keep their existing completed-declaration ownership.

`style` creates an unknown vertex at that statement's position, preserving its identity through
later labels, metadata and interactions. It can create a vertex sharing a completed subgraph's ID;
the model retains that vertex while layout and SVG render the group once using its separate CSS
owner. An already-declared raw edge ID takes precedence and does not create a vertex. Indexed
`linkStyle` checks the authored prefix of each style fragment before appending `fill:none`;
a space-prefixed `fill` fragment does not suppress that fallback. Default edge styles do not use
this fallback. The [style-order tests](../../crates/merman-core/tests/flowchart_style_order_test.rs)
and [parsed SVG integration](../../crates/merman-render/tests/parser_parity_render_test.rs) own
the model and downstream behavior.

Merman accepts unescaped commas inside balanced function arguments in `linkStyle` values, such as
`stroke:rgb(239, 68, 68)`. Mermaid 12.4 requires escaped commas in those values. This extension
applies to the shared Flowchart parser.

Inline `:::` classes replay `setClass` after the vertex operation, including when that operation
routes to an already-declared edge. They update each existing vertex, first matching raw edge and
completed subgraph independently. Click targets split on commas for links, callbacks, tooltips
and editor references; missing targets keep tooltips but do not acquire retroactive links or
classes. Repeated targets preserve repeated class assignments. Owners:
[interaction-order tests](../../crates/merman-core/tests/flowchart_interaction_order_parity_test.rs)
and [editor integration](../../crates/merman-editor-core/tests/parser_parity.rs).

Inside a subgraph, each trimmed accessibility value participates in first-owner membership without
declaring a vertex.

Accessibility directives are recognized at the authoritative lexer's plain cursor. The same text
inside quoted, Markdown or other label payloads remains label content and cannot replace the
diagram's accessible name. Asset width and height updates follow the selected DB's truthiness
before numeric conversion: numeric zero preserves an earlier size, while string `"0"` is explicit.
Quoted numeric dimensions accept the selected `Number(...)` string forms, including hexadecimal,
binary and octal values, and use ECMAScript whitespace. Empty arrays convert to zero; single-item
arrays follow their string conversion. Invalid truthy dimensions replace earlier values with
`NaN`; overflow and explicit infinity remain non-finite canonical values. Compatibility JSON
projects these values as `null`, as upstream JSON serialization does. Dagre, ELK and Swimlane
reject non-finite dimensions when an icon/image shape consumes them, before provider layout;
unused dimension metadata on ordinary shapes, collapsed descendants and group-replaced vertices
remains accepted. This is an explicit rendering
boundary instead of reproducing upstream SVG with invalid coordinates. Plain YAML objects with a
non-callable `toString` fail numeric conversion, including inside arrays. The shared scalar parser
also owns Journey scores; each family retains its separate authored-value and invalid-score policy.

Label, shape and visual-property metadata also retain the selected DB's authored-value truthiness:
empty strings, false and numeric zero do not replace earlier values. Default icon/image labels
are cleared only when the current update supplies that visual, not merely because an earlier
update set one. Explicitly restored labels and their text kind survive unrelated metadata updates.

Controlled measurement evidence distinguishes three boundaries: dimensions supplied to a provider,
raw provider output, and the final clipped/straightened/painted route. The
[browser-dimension replay](../../crates/merman-render/src/flowchart/elk/browser_measurements_tests.rs)
replaces invocation dimensions and executes the Rust provider. The
[terminal writer tests](../../crates/merman-render/src/svg/parity/flowchart/browser_measurement_tests.rs)
also consume captured placement/routes and independently collected terminal primitives. Passing
the writer replay alone does not prove a complete browser-measured Rust layout pipeline.

The retained `local_mermaid_12_2_elk_label_clearance_8368` input illustrates why those boundaries
matter: controlled measurements traced a different final bend to strict shape-boundary attachment
after provider routing. Equal raw point counts do not guarantee equal painted paths. That diagnosis
does not justify a clipping epsilon, a route rewrite, or a production fixture branch. Current
[provider captures](../../fixtures/_verification/flowchart-elk-browser-measurements.json),
[terminal measurements](../../fixtures/_verification/flowchart-svg-terminal-measurements.json), and
[browser-text receipts](../../fixtures/_verification/browser-text-layout-residuals.json) own the
signed input, artifact, source, and mode identities. Use their selected runtime/provider capture;
an older instrumented runtime or a different workspace dependency resolution is a separate oracle.

Title bounds depend on the font used by the destination surface. A host title-bbox answer can
provide actual bounds; a font-agnostic estimate cannot guarantee containment after arbitrary font
substitution. Root-paint residuals remain independently signed by the browser oracle under the
[viewport policy](PARITY_POLICY.md#root-viewport-transition).

### Node dimensions

Set `flowchart.minNodeWidth` to give short labels a common minimum width. The shape adds its own
padding. Longer labels can grow, and label content still determines height. In the `neo` look,
this configuration gives ordinary rectangles with short labels a width of 220 px.

```mermaid
---
config:
  look: neo
  flowchart:
    minNodeWidth: 188
---
flowchart TB
  A[API] --> B[Worker]
```

For selected nodes, an HTML label can set the size of a single block-level `<div>`. A 188 × 66 px
label box and the `neo` rectangle's padding make each node 220 × 90 px. Set a height that fits
the label text.

```mermaid
---
config:
  look: neo
  htmlLabels: true
---
flowchart TB
  A["<div style='width:188px;height:66px'>API</div>"]
  B@{ shape: rect, label: "<div style='width:188px;height:66px'>Queue<br/>worker</div>" }
  A --> B
```

Headless layout supports inline pixel `width` and `height` on that block. The existing minimum
still applies to the outer label area, and text uses the selected measurement provider. Relative
sizes, other display modes, nested layout, and stylesheet-driven geometry remain browser-dependent.

Set `width` and `height` with `style` or an assigned `classDef` to size the native rectangle
itself. This works for process and rounded rectangles in the `classic` and `neo` looks, including
PNG export. Unitless SVG numbers and absolute CSS lengths are resolved before layout. Mermaid
keeps the rectangle's label-derived origin and measures the union of the resized shape and its
centered label. Dagre, ELK, and Swimlane use those measured dimensions for placement and routing.
For equal boxes with centered labels, size the HTML label boxes as shown above.

Mermaid's `@{ w: ..., h: ... }` fields describe image and icon assets. Hand-drawn rectangles
are paths and continue to use label-derived dimensions. Relative lengths, inherited styles, and
stylesheet fallbacks require consumer geometry. Merman preserves its authored `!important`
precedence when compiling source styles. Mermaid 12.3.0 appends `!important` even to a value
that already has it, which can invalidate the inline declaration in a browser.

Image nodes read intrinsic dimensions from inline PNG, JPEG, GIF, and WebP data URLs during
layout. With `constraint: off`, each absent dimension uses the corresponding intrinsic dimension.
With `constraint: on`, a nonzero `h` takes priority and the intrinsic aspect ratio determines
the width. Otherwise the width determines the height. A nonempty label establishes a minimum
raw width of `flowchart.wrappingWidth` before the constraint is applied. The resolved box feeds
Dagre, ELK, Swimlane, and SVG output. Images without readable raster dimensions use declared
sizes and the headless 60 px fallback. Raster export applies its own decode limits to the image
data. See the [image shape in Mermaid 12.3.0](https://github.com/mermaid-js/mermaid/blob/2086904e76c692331e34a45d7cc3bc30860d040e/packages/mermaid/src/rendering-util/rendering-elements/shapes/imageSquare.ts).

HTML label images retain their authored `width` and `height` attributes in SVG. For mixed
text-and-image labels, Mermaid sets the image width to the label width. Merman measures the text
and an explicit pixel height together, or applies the intrinsic aspect ratio of an inline raster
image to the resolved label width, including a supported authored block width. An image-only label
with one image uses the existing 80 px headless width.
Images with no readable dimensions retain a headless estimate. The native text fallback projects
the label text, while SVG consumers can display the retained HTML image. See the
[label image sizing in Mermaid 12.3.0](https://github.com/mermaid-js/mermaid/blob/2086904e76c692331e34a45d7cc3bc30860d040e/packages/mermaid/src/rendering-util/rendering-elements/shapes/labelImageUtils.ts).

Absolute `width` and `height` from `style` or an assigned `classDef` resize ordinary rectangular
subgraph frames. The SVG attributes carry the resolved size to native export, and the viewport
uses the painted frame and the visible cluster contents. The frame starts at the layout-derived
origin, and the title keeps its layout-derived anchor. Dagre measures a recursively rendered
subgraph using the union of its painted frame, title, and laid-out contents. The resulting group
size controls the subgraph's footprint and edge clipping in the parent graph. A CSS resize leaves
the inner nodes and edges in their original local coordinate system.
[Label geometry tests](../../crates/merman-render/tests/flowchart_label_geometry_test.rs)

Flowchart measures `line-height`, `letter-spacing`, `word-spacing`, and the `uppercase`,
`lowercase`, and `capitalize` values of `text-transform` for text-only HTML labels. Simple
declarations from node and edge styles and the retained inline markup apply before wrapping and
layout. Native export uses the same line planner for these text properties. Retained inline font
declarations also participate in deterministic layout. A label such as
`<span style='font-size:32px'>Alpha Beta</span>` reserves space for 32 px text before wrapping.
Native font measurement accepts these four properties from assigned `classDef` and direct `style`
declarations on process and rounded rectangles, and from default and indexed `linkStyle`
declarations for edges. Admission follows the winning declarations on each label. The supported
labels use plain HTML text and line breaks, and their values resolve without a document root.
Structural class selectors, cluster styles, and inline HTML use their own admission checks.
Font shaping, contextual case mapping, SVG-only text geometry, and CSS that needs a document
cascade remain compatibility limits. Replaced elements and math have their own measurement paths.

## Gantt

Task-data tokens stop before a semicolon without discarding the remaining physical-line input.
For `A:a,2026-01-01,1d;B:b,after a,1d`, the second task's label is `;B`, and its ID and dependency
retain their authored offsets. Empty comma fields retain their positions when classifying explicit
task IDs for editor navigation. Exclusion validation rejects an all-weekdays mask only when a
nonempty day scan needs a working day; zero-duration milestones and shorter empty scans remain valid.
Date adjustment checks cancellation throughout and caps cumulative adjustment work at 1,000,000
steps per parse. Repeating weekday exclusions can skip whole weeks in fixed-offset time zones.
Replayed input retains the selected comment-rule priority at its cursor; literal percent markers
inside an already-started task label or task-data token remain payload.

Prefix directives also retain unconsumed same-line input and its editor ranges. Date/axis formats,
tick intervals and inclusion/exclusion lists stop before `#` or `;`; `todayMarker` stops before
`;` while retaining `#`. Day selectors and fixed flags respect the generated lexer's ASCII word
boundaries. Titles, sections and accessibility values own their full line. Merman retains its
working `topAxis` support rather than reproducing the selected runtime's missing `TopAxis()` action.
One-separator directives can consume a physical LF immediately after the keyword, retaining the
following line's authored payload. An extra inline blank or a second LF cannot be substituted for
that single separator. Day selectors, click prefixes and accessibility punctuation use their
separate repeated-whitespace rules. Click target IDs consume one whitespace character when leaving
their lexer state; the default state's bare LF ends the statement, while whitespace starting with
an inline blank can continue across LF. Public preprocessing normalizes CRLF and bare CR before these
tokens are read; editor ranges still refer to the original source. Empty closed description blocks
emit no replacement value and preserve an earlier description; missing scalar values and unclosed
blocks retain recovery diagnostics.
Quoted click values and callback arguments retain exclusive ownership through their closing
delimiter or EOF. Both successful and failed delimiter scans advance recovery from the consumed
source boundary, preventing repeated suffix scans; long payloads observe cooperative cancellation.

Structural whitespace, inclusion/exclusion token lists and task-field/tag trimming use the
ECMAScript set. BOM is whitespace, while NEL remains literal task/ID text. Click bindings use each
lexed ID without a second trim; a NEL-bearing ID therefore keeps its matching link and editor
references. Callback arguments use ECMAScript trimming outside their optional quotes. Date-parser
fallback dialects remain governed by the separate date owner.

Scheduling and semantic constraints use the same task-field boundary whitespace. In particular,
NEL before `after` is not a dependency prefix; NEL before `until`, a date or a duration remains
literal end data and leaves the task's end at its start. Dependency navigation and rename do not
claim IDs inside those literal end fields. The
[task-boundary tests](../../crates/merman-core/tests/gantt_task_boundary_parity_test.rs) and
[editor integration](../../crates/merman-editor-core/tests/parser_parity.rs) retain original
UTF-8 ranges for complete and recovered input.

The date parser implements evidenced Day.js-style tokens and JavaScript date fallback forms;
arbitrary locale formats and every `Date.parse()` dialect are not a compatibility promise.
Runtime time and timezone inputs also affect dates. A host-sensitive daylight-saving or
seconds-only test is not a portable snapshot contract.

Fractional days and weeks round before changing the local calendar date; month and year setters
truncate their target field and clamp the day. Invalid JavaScript Date results, including the
month-end calculation used by calendar setters, keep the task's start as its end. Exclusion shading
stops at the sixth local-calendar anniversary. Section names that are canonical JavaScript array
indices enumerate numerically before other names; compact row packing follows that order without
changing authored semantic order. Vertical markers and their captions use the rendered row
extent, including compact row packing. Milestone squares carry their centered rotation and scale
in SVG geometry. The DOM comparator projects the pinned Mermaid milestone CSS and centered pivot
into the equivalent transform. An empty schedule omits its today line. For the pinned upstream
renderer, only the empty Gantt overlay with two invalid X coordinates is excluded from comparison.
Authored today-marker colors retain CSS hash tokens and commas inside function values.
Custom tick intervals retain Mermaid's estimated 10,000-tick admission rule. Generated ticks,
calendar-day filtering and excluded-day inspection consume the operation work budget and report a
resource error when exhausted. Filtered day ranges admit their minimum scan work before retaining ticks.
Multi-step second, minute, hour and month intervals filter the base interval's local field rather
than adding a fixed multiple after the first tick. Their field resets follow D3 at enclosing-unit
boundaries. Exclusion shading retains the scan's initial time of day when matching formatted rules,
then snaps only the painted range to calendar-day boundaries.
`gantt.useMaxWidth` selects responsive or intrinsic SVG dimensions from the prepared layout size.

Owners: [date parsing/formatting](../../crates/merman-core-structured/src/gantt/date.rs),
[date tests](../../crates/merman-core-structured/src/gantt/tests.rs), and
[SVG regressions](../../crates/merman-render/tests/gantt_svg_test.rs). The
[comparison runtime policy](../../crates/xtask/src/cmd/compare/diagrams/gantt.rs) owns snapshot time inputs.

## GitGraph

Commit and arrow colors use an eight-slot ring. Redux branch lines and labels separately use the
configured theme color limit; color themes reserve the main-branch slot when cycling other branches.
A branch and its commit can consequently have different color class indices. Merge tags retain their
literal text and are XML-escaped in SVG; they do not introduce active markup.
`gitGraph.useMaxWidth` selects responsive or intrinsic SVG dimensions. The final viewport applies
`gitGraph.diagramPadding` after measuring painted elements, including rotated commit labels;
browser-dependent text bounds remain a residual rather than a fixed coordinate target.
Both padding and `gitGraph.titleTopMargin` retain their signs; invalid final viewport dimensions
still fail the shared root validation. Branch display rows follow the selected LF, literal
backslash-n and HTML-break splitting and trimming, without changing authored branch identities,
commit IDs or tags. Ordinary leftward BT fork edges retain the source-owned endpoint side and arc sweep.
Quoted GitGraph fields use the selected Langium escape conversion before model construction;
editor selections continue to address the authored escape sequences.
Quotes can separate commands or commit types from their next operand without whitespace.
Repeated scalar options keep only their winning binding occurrence in editor facts; repeated tags
remain cumulative. Merge validation follows the selected DB's head-ownership order, including its
distinct self-merge diagnostics.

Owners: [parser and semantic model construction](../../crates/merman-core-graph/src/git_graph/mod.rs),
[color binding](../../crates/merman-render-graph/src/gitgraph/css_binding.rs), and
[12.3 regressions](../../crates/merman-render/tests/gitgraph_mermaid_12_3_regression_test.rs).

## Ishikawa and Venn

Both have seeded headless hand-drawn rendering. Their exact registered RoughJS cases use the
structure-only boundary declared in [compare facts](../../crates/xtask/src/cmd/compare/diagrams.rs);
Rust `roughr` paths are not coordinate-identical to JavaScript RoughJS. This does not downgrade
classic SVG or grant a family-wide geometry exemption. Venn layout derives from the admitted
Venn optimization/intersection source, rather than ad hoc circle placement.

Venn statements are token-delimited rather than line-delimited: `set A:1set B` declares two sets.
The parser consumes quoted and bracketed payloads whole, applies the selected lexer priority to
keywords, numbers and style values, and tracks beginning-of-line indentation independently of
statement completion. Semantic construction and editor facts share the same cursor; recovery
retains completed statements and resumes at a following statement with original source ranges.

Owners: [Venn parser](../../crates/merman-core-structured/src/venn.rs),
[Venn layout](../../crates/merman-render-charts/src/venn/layout.rs),
[Venn SVG tests](../../crates/merman-render/tests/venn_svg_test.rs), and
[Ishikawa SVG tests](../../crates/merman-render/tests/ishikawa_svg_test.rs).

## Journey

Fractional scores are canonical values and determine face position and expression. Invalid scores
use the existing explicit invalid-score state. Positive and negative infinity remain distinct
numeric scores: their signs determine the expression and their positions retain the selected
renderer arithmetic. Compatibility JSON projects infinity as `null` without setting `scoreIsNaN`.
Canonical JSON encodes signed infinity as `"Infinity"` or `"-Infinity"` to preserve model round
trips; terminal text retains the same signed names.
`journey.textPlacement` selects `fo`, `old`, or SVG `tspan` paths.
Scores accept the selected `Number(...)` string forms, including nondecimal integer prefixes.
Score and actor trimming use ECMAScript whitespace. The first people field owns editor payloads;
later colon segments do not become actor names. Section tokens cannot silently discard following
task data; `section : 4` remains a task named `section ` rather than a section declaration.
Structural dispatch and accessibility values use the same ECMAScript whitespace set: BOM is
whitespace and NEL remains literal text. Title/section tokens consume one whitespace separator,
retaining subsequent payload whitespace; task names omit leading indentation and retain their
authored tails. Parser-derived editor facts refer to the original byte slices, including repeated
keyword text, Unicode values, CRLF and a task after a closed accessibility block. Title and section
tokens admit exactly one separator, including LF, while accessibility prefixes admit repeated
whitespace across lines. Payloads retain their own punctuation and trailing whitespace. Empty
description blocks preserve earlier text; missing scalar values and unclosed blocks reject while
retaining useful recovery facts.
At a plain lexer cursor, one BMP character other than `}` immediately followed by `%%` starts a
comment, including a literal NEL prefix. Longer labels and astral prefixes retain their percent
markers; accessibility lexer states continue owning their complete payloads.
Multiline statement ranges may enclose source comments deleted by preprocessing. Selections still
require exact mapping, so a deleted or generated identity never becomes a guessed rename target.
The existing long-actor-label browser-text receipt was renewed after task indentation was
corrected. Restoring only the old six spaces in its five HTML and five native task text nodes
reconstructs the previous full SVG signature exactly. A fresh selected-runtime browser capture
confirms the corrected task labels and the archived nine-row actor legend; deterministic
measurement still produces seven legend rows and a 0.955-pixel wider canvas. Those pre-existing
measurement differences, the input/upstream digests, modes and comparison precision remain
unchanged; the renewed receipt binds only the corrected local output.
Legend and inherited label typography are separate from the configured task font used by tspan
labels; theme evidence follows the visible selected path.

Actor identities use ECMAScript's UTF-16 lexical order. Legend enumeration separately places
canonical array-index names in numeric order, retaining each actor's original color and position;
task markers retain authored people order. Zero task width and height remain valid through
configuration, section and task geometry, face placement and activity lines.

Owners: [Journey model](../../crates/merman-model/src/families/journey.rs),
[layout](../../crates/merman-render-structured/src/journey/mod.rs), and
[SVG tests](../../crates/merman-render/tests/journey_svg_test.rs).

## Requirement and Block

Requirement's root width switch follows the selected renderer's `state.useMaxWidth` owner.
Palette slots follow the border palette length; background colors wrap independently. The scalar
`THEME_COLOR_LIMIT` does not remove rules for slots stamped on Requirement nodes.
Palette CSS streams through the operation's bounded SVG writer, so repeated long color values
cannot expand into an unchecked intermediate stylesheet before byte admission.

Requirement accessibility prefixes consume ECMAScript whitespace across physical lines around
their punctuation. Scalar values own the following line, including hash, semicolon and percent
text; blocks own their original source through the first closing brace. Empty closed blocks emit
no replacement value, while scalar EOF without a value and unclosed blocks reject with recovery
facts. A closed block can resume into another root statement on the same line. Structural BOM is
whitespace and NEL remains literal. Editor selections retain original byte boundaries after CRLF
normalization and comment deletion. SVG metadata consumes the model's complete accessible text
without a second trim, including NEL-only values. The lexer's title token is not an admitted Requirement grammar
statement; directives preceding the header remain subject to the public detector's separate rules.
Before a root token begins, the selected lexer's broad direction rules precede whitespace skipping
and preserve their TB/BT/RL/LR rule order. An immediately matched accessibility prefix keeps its
exclusive payload; leading whitespace can instead expose a whole-line direction token. Literal
NEL prefixes that match no such token reject before legacy definition/style helpers can publish
identity ranges. Recovery retains independent later declarations and references.
Default whitespace consumes its entire run across physical lines before the next token starts.
Direction lookahead and source resumption reuse known line boundaries, so repeated same-line
accessibility blocks do not repeatedly search the remaining line.
Like Flowchart, Requirement `style` and `classDef` declarations retain richer CSS values than
Mermaid 12.4's narrow `<style>` token set (including decimal lengths, `!important`, CSS escapes,
and CSS functions such as `rgb(...)`, `calc(...)`, and `var(...)`), leaving downstream typography
and CSS sanitization boundaries in charge of admission and filtering. Owners:
[native typography](../../crates/merman/tests/native_requirement_typography.rs) and
[Requirement SVG tests](../../crates/merman-render/tests/requirement_svg_test.rs).

Block's spaced class list `class A, B hot` retains the selected upstream object behavior: A is
classified, while an existing B already attached to the hierarchy remains unclassified. The raw
space-prefixed B lookup creates a replacement database binding. The flat object model retains the
original hierarchy reference and the replacement separately; compatibility `blocksFlat` projects
the latest database bindings, while drawing follows attached objects.

Block column counts and spans follow JavaScript Number rounding and overflow rather than a
machine integer range. Zero spans remain explicit. The lexer owns complete `columns\s+(auto|\d+)`
tokens, so `columns Infinity` declares nodes while `A:1e3` assigns span 1 and then declares `e3`.
Space tokens are independent statements on both shared and separate lines. Placeholder expansion
has one cumulative 200,000-item bound checked before materialization; large column counts and
spans do not allocate extra placeholders. The compatibility layout retains the source's zero and
nonfinite column and position errors. Shoal requires positive spans and keeps cumulative cell
positions within the exact integer range of its layout coordinates. Shoal treats negative padding
as zero.
Nonfinite Block layout bounds remain a typed SVG root-admission error; the shared finite-root
contract is stricter than browser SVG recovery and does not replace invalid dimensions with zero.

Owners: [Requirement config](../../crates/merman-render-graph/src/requirement/config.rs),
[palette binding](../../crates/merman-render-graph/src/requirement/css_binding.rs),
[Block model](../../crates/merman-model/src/families/block.rs), and
[Block SVG tests](../../crates/merman-render/tests/block_svg_test.rs).

## Sankey

Native string-keyed palette lookup deliberately avoids inherited JavaScript object properties.
The selected upstream renderer can emit invalid `[object Object]` paint for an allowed `__proto__`
node ID; Merman retains a valid palette color and does not reproduce that artifact. Visible finite
value labels use ECMAScript number formatting after the source-owned rounding step.

Canvas bounds include the horizontal extent of each visible label using its actual text anchor
and raw SVG text measurement. Outlined foreground and background copies occupy the same bounds;
their stroke does not add artificial padding. Host font measurements remain a bounded residual.
Unquoted CSV fields reject embedded double quotes; doubled quotes in escaped fields decode once,
and recovery retains later records with their original source ranges.

CSV field tokens must be nonempty and use the selected ASCII `TEXTDATA` alphabet, with commas
and physical line endings additionally allowed inside quotes. A field containing spaces can
still normalize to an empty value; `parseFloat` then yields compatibility JSON `null`. Numeric
conversion never widens the CSV grammar. Field normalization occurs once at its lexical owner.
Owners: [value ingestion tests](../../crates/merman-core/tests/sankey_value_ingestion_parity_test.rs).

Owners: [palette](../../crates/merman-render-charts/src/sankey/theme.rs) and
[SVG tests](../../crates/merman-render/tests/sankey_svg_test.rs).

## Timeline

Section suffixes are parsed as remaining source tokens; a valid event still attaches to the
previous task when the section changes. Accessibility punctuation is retained in the model.
The selected upstream family exposes those fields through its common DB without direct SVG
accessibility getters, so model parity does not imply matching upstream SVG metadata.

Both LR and TD render each section occurrence using all tasks with the same section text.
The model and editor facts retain each task's authored occurrence; the render index shares one
text-keyed bucket across repeated names instead of copying tasks or rescanning the whole model.

For Neo gradients, Merman retains a complete local gradient definition in both orientations.
The selected upstream TD renderer emits the shared stylesheet's gradient reference without
creating its definition. This unresolved paint reference is an intentional difference, not a
text-measurement allowance; Merman preserves its valid SVG resource and the requested styling.

At fresh token boundaries, comment recognition follows the selected lexer's single-character
prefix rule, including `x%% hidden` and `:%% hidden` after a section. A leading single `%` also
starts a comment unless immediately followed by `{`. The prefix is one UTF-16
code unit other than `}`; an astral character or a longer prefix remains task text. Percent pairs
inside event, title, section and accessibility payloads remain literal. Skipped comments create
neither tasks nor editor payload facts, and later events still attach to the preceding task.
Header recognition retains the JavaScript word boundary, and whitespace follows ECMAScript;
U+0085 is payload text rather than ignorable indentation. Direction headers require ASCII spaces
or tabs before `LR`/`TD`; other remaining tokens resume normal parsing. A repeated header token
is rejected instead of becoming a period task.

Title, section and event tokens consume one whitespace separator followed by a nonempty payload;
the separator can be LF. When a keyword does not complete its directive token, ordinary period
parsing still applies. Accessibility prefixes instead consume repeated whitespace across physical
lines and retain punctuation in their scalar or block values. Empty closed description blocks
preserve earlier text; missing scalar EOF values and unclosed blocks reject. Tokens borrow the
original parser buffer and resume at their consumed endpoint, preserving event ownership and
editor ranges through normalized line endings and removed comments.

Owners: [Timeline parser](../../crates/merman-core/src/diagrams/timeline.rs) and
[SVG tests](../../crates/merman-render/tests/timeline_svg_test.rs).

## Kanban

The initial-state `kanban` token uses a case-insensitive JavaScript word boundary. Header suffixes
such as `[x]` and `-X` start inline sections. The same token is reserved at the start of a body
statement, while identifiers such as `kanbanX` and `kanban_id` remain ordinary nodes. Recovery
diagnoses the reserved token and retains following valid statements and original editor ranges.

Numeric ticket, icon and assignee metadata use binary64 rounding and JavaScript Number text.
Ticket truthiness is evaluated before conversion, so numeric zero is absent and quoted `"0"`
is retained. Raw metadata keeps its authored JSON values; prepared ticket text and links consume
the converted ticket string.

Native SVG labels retain explicit empty rows at XHTML breaks and wrap at HTML collapsible
whitespace. A nonbreaking space remains part of its word.

Owners: [parser](../../crates/merman-core-structured/src/kanban.rs) and
[parser/render regressions](../../crates/merman-render/tests/kanban_parser_parity_test.rs).

## Mindmap

Rectangle, rounded and hexagon label preparation clears the requested node width and uses
`flowchart.wrappingWidth`, whose default is 120. Other shapes consume the projected Mindmap width.
Fractional padding remains part of layout and SVG geometry. Font-dependent wrapping and FCoSE
placement retain the shared browser-measurement boundary.
Authored `section-*` class names remain literal in SVG and theme ownership; generated sections
cycle through the display policy. The ICON lexer state spans physical lines, retains nonempty raw
payloads, and treats an empty `::icon()` as no decoration. Completed icons still enforce their
statement boundary; an empty prefix emits no token, so a following adjacent decorator is retained.
Parser-derived source ranges are shared by editor facts.

Owners: [layout](../../crates/merman-render/src/mindmap.rs) and
[12.3 regressions](../../crates/merman-render/tests/mindmap_mermaid12_3_test.rs).

## Packet

Quoted labels can span physical lines; semantic text retains the newline and editor selections
retain the authored range. `packet.useMaxWidth: false` exports numeric SVG width and height from
the final viewBox. The default remains responsive.

Packet endpoints and retained DB `bits` use JavaScript Number conversion and arithmetic. Split
tails preserve the selected DB's redundant width, which can differ from `end - start + 1`;
geometry derives inclusive width from the endpoints. Row width accepts finite numeric values at
least one, including fractions. Row splitting keeps the materialized row limit and rejects
arithmetic that cannot make progress before allocating repeated fragments.
Packet parsing and SVG layout cap the combined UTF-8 bytes of the expanded field labels at 16 MiB.
Each row fragment contributes its full label length to this limit.
Fractional rows can retain a negative redundant `bits` or an `end` below `start` while the inclusive
extent stays positive. SVG uses that extent and the unmodified Number remainder for positioning;
ASCII reports the DB fields without a second integer-range or row-containment interpretation.

Owners: [parser](../../crates/merman-core/src/diagrams/packet.rs),
[SVG tests](../../crates/merman-render/tests/packet_svg_test.rs), and
[ASCII split-field tests](../../crates/merman-ascii/tests/new_family_models/packet.rs).

## Pie

Outside owned tokens, Pie's structural whitespace is space/tab and its line separator is LF/CRLF.
Other Unicode whitespace between a quoted label, colon, number and line ending is invalid.
Quoted labels retain their multiline content, and the common description-block prefix admits
ECMAScript whitespace separately. Recovery diagnostics and later label/number selections keep
their original byte ranges, including after rejected Unicode prefixes.

Negative-value diagnostics stringify the converted JavaScript Number, including shortest decimal
and exponent forms and `-Infinity`, while retaining the original numeric token's diagnostic span.
Negative zero and negative values that underflow to zero remain valid.

`showData` legends stringify their original Number values without coordinate rounding, including
small fractions, binary64-rounded integers and JavaScript exponent thresholds. Legend measurement,
typed text preparation and SVG emission share that same string.

`pieOuterStrokeWidth` affects the prepared outer-circle radius as well as its CSS. The selected
renderer uses `parseFontSize`'s numeric component for this radius, without converting CSS units into
pixels. The default width is two and produces a radius of 186 layout units.

A left legend moves the pie by the measured legend text width plus its swatch and spacing. A title
can expand the final viewBox independently; it does not change that pie translation. Browser text
measurement can still alter the legend width and root bounds.

Owners: [layout](../../crates/merman-render-charts/src/pie/layout.rs),
[theme preparation](../../crates/merman-render-charts/src/pie/theme.rs), and
[SVG tests](../../crates/merman-render/tests/pie_svg_test.rs).

## Quadrant Chart

Title and single-line accessibility terminals consume their full physical-line payload. Semicolons
and percent pairs within that payload remain literal text. Ordinary quoted and Markdown-delimited
labels can span physical lines; their backslashes remain literal under the selected Jison grammar.
Multiline tokens belong to one statement, and editor selections retain the original payload range.

Coordinate boundaries use ECMAScript whitespace. The selected coordinate lexer uses the greedy
pattern `(1)|(0(.\d+)?)`, whose unescaped dot matches one non-line-terminator UTF-16 code unit.
Tokens such as `0x1`, `001`, and `0,5` are accepted before D3's Number coercion; greedy matching
rejects `[0,1]` but accepts `[0, 1]`. Coordinate lexer states own embedded commas, brackets,
quotes, semicolons, and multiline padding. Canonical coordinates store the coerced number, with
NaN for nonnumeric tokens. D3 unknown inputs remove the corresponding circle attribute; numeric
overflow inside interpolation retains NaN, and label arithmetic preserves the distinction.

Style validation reads only the first two
colon-separated components, but every component must first pass the selected lexer alphabet.
Empty radius values fail rather than becoming zero; missing and ignored values retain the DB's
own validation behavior. Radius values retain JavaScript `parseInt` binary64 rounding and overflow;
an explicit zero still overrides the class radius. Owners:
[value ingestion tests](../../crates/merman-core/tests/quadrant_value_ingestion_parity_test.rs).

Markdown delimiters select the upstream text token; they do not add rich Markdown rendering to this
family's direct SVG text terminals. Font measurement remains subject to the shared headless boundary.

Classic SVG preserves Mermaid's generated point paint with a missing HSL lightness. `ResvgSafe`
resolves that invalid paint to black on light or unknown surfaces and uses white when the point
sits on an opaque dark quadrant where black fails contrast. Explicit valid point paints pass through.

Owners: [parser](../../crates/merman-core-structured/src/quadrant_chart.rs),
[SVG emitter](../../crates/merman-render-charts/src/quadrantchart/svg.rs), and
[SVG tests](../../crates/merman-render/tests/quadrantchart_svg_test.rs).

## Radar

A numeric curve with a different number of values than axes remains in the semantic model and
legend but produces no curve geometry, as in the selected renderer. Other curves keep their
original series indices, and maximum-value scaling still considers all authored curves.

Source ticks first apply the selected DB's upper limit of 32. A positive fractional effective value
then produces `ceil(ticks)` grid lines, using that effective value as the radius denominator. For
example, `ticks 2.5` draws three lines at `1/2.5`, `2/2.5`, and `3/2.5` of the radius; the final line
extends beyond the nominal radius. Circle and polygon grids share this rule. Resource accounting
uses the actual iteration and point counts.

Numeric tokens convert directly to binary64 in every option and curve slot, without an
intermediate integer range. The final authored ticks assignment wins before the upper limit is
applied. Canonical models retain nonfinite values; compatibility JSON projects them as null.

A finite domain with equal minimum and maximum places every curve point at the origin. With
finite bounds, the renderer rescales the ratio when intermediate multiplication or subtraction
overflows, keeping the curve drawable at the same relative radii. The selected upstream renderer
can emit non-finite coordinates for both cases. Authored non-finite numbers retain the existing
numeric compatibility behavior.

Owners: [layout](../../crates/merman-render-charts/src/radar/layout.rs),
[theme preparation](../../crates/merman-render-charts/src/radar/theme.rs), and
[SVG tests](../../crates/merman-render/tests/radar_svg_test.rs) including the
[numeric contract](../../crates/merman-render/tests/radar_numeric_parity_test.rs).

## Railroad

`railroad`, `railroadEbnf`, `railroadAbnf`, and `railroadPeg` share typed layout and rendering.
Mermaid compatibility follows the selected renderer for `compactMode`, `showMarkers`, repetition
separators, and repeat tracks. Theme v2 places measured counts below the return track for exact,
bounded, and higher-minimum ABNF repetitions. Choice tracks fit the vertical arc radius to the gap
available between the rule baseline and each branch. Browser text-bbox differences belong to the
shared root diagnostic boundary.

Owners: [Railroad layout](../../crates/merman-render-structured/src/railroad/layout.rs),
[parser tests](../../crates/merman-core/src/tests/railroad.rs), and
[SVG/grammar-combination tests](../../crates/merman-render/tests/railroad_svg_test.rs).

## Sequence and Timeline

The 12.3 reference collection retains exact browser-text snapshots where wrapping and derived
grouping differ from earlier captures. Same-environment replay of the archived 12.2 and selected
12.3 runtimes produced matching upstream outputs for the reviewed cases, as did the old/current
Rust outputs. This bounds collector-environment drift; it does not identify fonts, browser, or
locale individually. The [migration](../migrations/mermaid-12-3.md) and
[signed browser-text catalog](../../fixtures/_verification/browser-text-layout-residuals.json)
own the scope. Text, child counts, and line spacing remain observable; unregistered changes fail.

Activations follow the live layout cursor, including notes and actor creation, rather than the
previous message's arrow position. The creation/destruction canary retains its browser-measurement
residual; its exact local signature was renewed after this correction changed only the activation
rectangle's vertical position and height. Input, upstream SVG, admitted modes and normalization
remain unchanged. Its differing actor measurements and overall canvas are still bounded residuals,
not evidence of pixel-identical output.

A destruction signal without mirrored actors terminates at the lifeline instead of reserving an
invisible actor footer. A visible self-destruction footer sits below the return path. Native Theme
v2 diagram titles use centered measured lines above the actor row in Full and Compact SVG.
Native participants also reserve measured spans for non-adjacent messages and shared notes.
Self-message labels reserve both adjacent gaps, including the loop's reach on the return side.
When unused participants are hidden, a single-participant note reserves its painted width
toward the nearest visible participant on each side that it occupies.

Participant `properties.icon` fragment references follow the selected output security mode.
Strict-like SVG omits the icon nodes that Mermaid's final sanitizer removes; loose parity SVG
retains the source fragment reference. Retaining a `use` node does not prove that its symbol ID
resolves, and this contract does not establish external image loading. Special participant
`properties.class` values remain observable on their drawn bodies in either mode.

Bare Sequence participant redeclarations retain an existing display alias. Single-line accessibility
values retain hashes and semicolons through the physical line boundary; those values do not change
ordinary message or control-statement comment rules.

Ordinary titles retain the text after their one lexical separator, including trailing whitespace
before a comment. Accessibility values instead use ECMAScript trimming; empty description blocks
emit no assignment. Common sanitization runs before newline folding. Box DB construction and
editor payloads share color/title boundaries, including literal NEL and case-sensitive functional
color prefixes. Functional-color extraction follows the selected greedy closing parenthesis;
the CSS tokenizer rejects additional top-level values in that capture. Named colors reuse the
existing CSS parser's catalog. Full browser CSS color validation remains a headless boundary.
Owners:
[text normalization tests](../../crates/merman-core/tests/sequence_text_normalization_parity_test.rs).

Sequence's initial actor token has a restricted nonempty head and wider continuation chunks.
Slashes, backslashes and parentheses in those continuations remain part of the participant identity;
arrow and standalone central-connection markers retain their own boundaries. Menu `link`, `links`
and `properties` text passes through the existing case-sensitive, single-prefix `parseMessage`
conversion before decoding its payload. The prefix does not change the actor's wrapping policy.
Parser facts retain authored identities and menu ranges for navigation and rename. Owners:
[actor continuations](../../crates/merman-core/tests/sequence_actor_continuation_parity_test.rs),
[menu text](../../crates/merman-core/tests/sequence_menu_text_parity_test.rs) and
[prepared SVG](../../crates/merman-render/tests/parser_parity_render_test.rs).

Sequence numeric tokens require the selected lexer's ASCII space or LF right boundary; a
semicolon directly after an autonumber value does not satisfy it. EOF retains the parser's
synthetic line boundary. The same numeric-token priority applies to ordinary message endpoints:
`A->>007 : text` is rejected, while `A->>007: text` and explicit numeric participant declarations
retain the authored ID. Relative-note keywords require their ASCII word boundary, so actor names
such as `left office` and `right office` remain complete identifiers.

The numeric token has no decimal digit limit. Positive overflow retains `Infinity` in typed
autonumber start/step values, projects as JSON `null`, and remains visible as `Infinity` in SVG
number labels. The existing lexical boundary still rejects a number directly followed by a
semicolon. Owners: [overflow tests](../../crates/merman-core/tests/sequence_autonumber_overflow_parity_test.rs)
and [prepared SVG](../../crates/merman-render/tests/parser_parity_render_test.rs).

Completed blocks can directly precede another block, statement, branch, or closing token. Ordinary
line statements still require their line boundary. The Sequence parser and editor facts use the
same lexical event tape.

Native Sequence scanning keeps LF as a statement boundary after inline blanks. The selected
Jison `\s+` rule can consume that LF and reject a following statement; this input-formatting
failure remains an intentional compatibility difference.

Control keyword polygons use Mermaid's minimum drawn width of 50, independently of the raw
`sequence.labelBoxWidth` used for frame/title layout. Typed typography can expand that width;
painting, keyword centering and effect bounds follow the actual polygon. Visible autonumber
strings use ECMAScript number formatting before selecting their length-dependent font size.

Sequence math comparison requires its managed math backend. An unavailable backend is a reported
tooling skip, never a comparator allowance. Owners:
[Sequence SVG tests](../../crates/merman-render/tests/sequence_svg_test.rs),
[Timeline SVG tests](../../crates/merman-render/tests/timeline_svg_test.rs), and
[browser-text comparator](../../crates/xtask/src/cmd/compare/browser_text_layout.rs).

## State

Shoal can turn horizontal State diagrams in a narrow `FitWidth` layout. Fork and join
bars follow the resulting flow axis, and note wrappers preserve the authored side of
their hosts. The width trial reserves the State viewport margin and the selected canvas inset.

State IDs, descriptions, style payloads and corresponding editor selections use the selected
ECMAScript trim set. Literal NEL remains part of an identity and its relationship, note and link
targets; BOM remains boundary whitespace. Empty accessibility blocks preserve earlier values,
and common sanitization alone owns newline folding after HTML cleanup. Owners:
[whitespace regressions](../../crates/merman-core/tests/state_whitespace_parity_test.rs).

Root-only interaction, scale, hide and accessibility directives do not reserve ordinary state
names inside an exclusive composite body. Canonical parsing and editor facts share this lexical
scope and retain original authored ranges. `state.useMaxWidth: false` emits intrinsic root
dimensions, and choice, fork and join nodes retain safe static links and tooltip titles.

Unquoted composite IDs use their own single-token boundary and retain punctuation such as `-`
and `:`. A plain quoted alias splits its identifier and first description at colons, ignoring later
segments as the selected parser does; a composite alias retains its complete literal ID.

A completed root quoted alias retains the selected `STATE` context through its first hidden
newline, allowing the following line to open its composite block. Inside an existing composite,
the alias block must open on the same line. Multiline note text is trimmed only around the complete
payload with ECMAScript whitespace; internal indentation, tabs and blank lines remain part of the
semantic label and parser facts. Selected v2 upstream rendering can fail for a note whose target
has no ordinary state declaration; successful v1 notes and v2 notes with a bare target declaration
bound the render evidence. Owners: [note/alias regressions](../../crates/merman-core/tests/state_note_alias_parity_test.rs)
and [prepared-output regressions](../../crates/merman-render/tests/parser_parity_render_test.rs).

An empty final concurrent region is accepted by the selected parser, but its renderer fails on a
leaf `divider` shape. Merman retains its existing region partitioning for that input; no successful
upstream SVG contract is established by this parser-only case.

Subpixel label dimensions can change legal ELK route topology and terminal-straightening choices.
Controlled tests distinguish provider/paint behavior from measurement inputs. They do not turn
browser coordinates into production answers or excuse label identity, presentation, or DOM changes.
Inspect descendant paths, label boxes, and compound graph inputs before changing root bounds.
The retained browser-text entries admit only their exact `parity` / `parity-root` signatures;
they do not waive `structure` or `strict` comparisons. Current entries and hashes live in the
[browser-text catalog](../../fixtures/_verification/browser-text-layout-residuals.json), rather
than the old 12.0 investigation's fixture counts or successful commands.

Owners: [keyword scope tests](../../crates/merman-core/tests/state_keyword_scope_test.rs),
[viewport and interaction tests](../../crates/merman-render/tests/state_viewport_interaction_test.rs),
[controlled State ELK tests](../../crates/merman-render/tests/state_elk_layout_test.rs),
[semantic-label admission](SEMANTIC_LABEL_PARITY.md), and
[State SVG diagnostics](../rendering/DEBUG_SVG.md#parity-root-viewport-debugging).

## Swimlane

Swimlane reuses Flowchart parsing and emission but owns lane preparation, layout, and routing.
Its deterministic identifier tie-break compares UTF-16 code units. Mermaid paths using
`localeCompare` may order mixed case, diacritics, or non-Latin identifiers differently according to
the browser's locale and ICU build. Attribute an observed collation difference narrowly;
lane membership, DOM ownership, and routing defects still require source-backed fixes.

The retained `_upstream_ddlt/` inputs are layout evidence outside ordinary snapshot admission.
Their finite geometry and SVG tests do not replace the semantic/layout/baseline evidence required
to promote an input. Owners: [Swimlane implementation](../../crates/merman-render/src/swimlane/mod.rs),
[layout tests](../../crates/merman-render/tests/swimlane_layout_test.rs), and
[public typed-render tests](../../crates/merman/tests/swimlane_typed_render.rs).

## Treemap

Quoted names use the selected `STRING2` terminal: physical newlines remain part of the name, and
backslashes are literal. The first physical line supplies the item's indentation; lines inside a
quoted name do not create additional nodes. Editor selections retain the original payload range.

Finite weights follow the selected binary64 number conversion, including leading-dot zero forms
such as `.0` and values beyond the signed integer range. Large decimal integers can round to the
same binary64 value; their authored token ranges remain distinct from the converted value.
`treemap.useMaxWidth: false` exports intrinsic SVG dimensions using the final painted bounds.
Browser-dependent text measurement can still change those bounds.

Owners: [parser](../../crates/merman-core/src/diagrams/treemap.rs),
[literal text tests](../../crates/merman-render/tests/treemap_literal_text_test.rs), and
[SVG tests](../../crates/merman-render/tests/treemap_svg_test.rs).

## TreeView

Bare names and descriptions retain literal `%%` once their payload token has begun. Quoted names
can span physical lines; the shared parser retains the label text and its authored source range
for semantic and editor consumers. Comment tokens remain hidden at grammar token boundaries.
Indentation after a completed name or annotation belongs to the following node even across hidden
comments and line breaks. A second indentation token before that name, or a dangling indentation
token at EOF, is invalid under the selected grammar.

Browser text bboxes and fallback fonts, especially for emoji and non-ASCII labels, can move root
bounds. The render environment exposes `RawBBoxWidth` and `RawBBoxHeight` as separate measurement
operations. A uniform lattice correction or emoji-specific geometry would not represent those
inputs. Parser diagnostics are Rust-native rather than exact Langium messages and offsets.

Owners: [Tree View parser](../../crates/merman-core-structured/src/tree_view.rs),
[Tree View layout and SVG](../../crates/merman-render-structured/src/tree_view/mod.rs) and
[SVG/root tests](../../crates/merman-render/tests/tree_view_svg_test.rs).

## Wardley

Links between coincident projected endpoints retain their source, target, dash and flow data in
the layout. SVG omits the zero-length stroke and its markers and keeps any authored link label
horizontal near the shared point. The pinned renderer divides by the distance when clipping
links and placing their labels. [Mermaid link geometry](https://github.com/mermaid-js/mermaid/blob/9f93a44a36e46a36b1379f9de72fb1ee5684ee3f/packages/mermaid/src/diagrams/wardley/wardleyRenderer.ts#L384-L530)

Mermaid theme rendering uses the configured or authored canvas as its viewBox, applies fixed
label offsets, and requires `annotations [x,y]` to show the legend. Numbered annotation points
appear with or without that directive. [Canvas](https://github.com/mermaid-js/mermaid/blob/9f93a44a36e46a36b1379f9de72fb1ee5684ee3f/packages/mermaid/src/diagrams/wardley/wardleyRenderer.ts#L80-L88) · [Label offsets](https://github.com/mermaid-js/mermaid/blob/9f93a44a36e46a36b1379f9de72fb1ee5684ee3f/packages/mermaid/src/diagrams/wardley/wardleyRenderer.ts#L779-L823) · [Annotation box](https://github.com/mermaid-js/mermaid/blob/9f93a44a36e46a36b1379f9de72fb1ee5684ee3f/packages/mermaid/src/diagrams/wardley/wardleyRenderer.ts#L825-L955)

Native themes place the default annotation legend below the map when any annotation has text.
The legend uses the same text-length and bbox measurements and stable numbering as an explicitly
positioned box. Native layout tries nearby positions for automatic component and link labels
against measured labels and symbols. Explicit offsets, anchor and note positions, and coordinate
projection still follow the source. The native SVG viewBox expands around measured text and the
legend when needed. Text next to the expanded viewport edge keeps its measured width through
SVG `textLength` when the painting font differs. Crowded maps may retain overlaps where local
placement is exhausted, and CSS-dependent font sizes can limit measurement accuracy.

Annotation numbers retain the grammar's binary64 conversion instead of saturating to `u64`.
Point and annotation-box labels use JavaScript Number text, and numeric box sorting remains stable
for rounded ties and multiple overflowing values. Canonical models retain nonfinite numbers;
compatibility JSON projects them as null.

Component and pipeline-child label offsets retain the signed Number produced by the grammar.
Their complete source ranges include the optional minus sign and whitespace. Offsets never
become allocation counts, and SVG emits their resulting coordinates with JavaScript Number
text instead of replacing nonfinite coordinates with zero. Absent offsets retain strategy and
anchor defaults; explicit zero remains an authored override.

Owners: [parser](../../crates/merman-core-structured/src/wardley.rs),
[Wardley layout](../../crates/merman-render-charts/src/wardley/layout.rs), and
[SVG tests](../../crates/merman-render/tests/wardley_svg_test.rs).

## XYChart

Host measurements must use SVG/layout units. Mermaid reverses the browser CTM's horizontal and
vertical scales; headless layout has no screen transform to reverse. Applying that conversion
again would distort layout. Titles require available plot height including padding, and center on
the final plot area; a title that cannot fit vertically is omitted rather than forcibly wrapped.

The selected parser accepts orientation keywords without regard to case, but its DB selects horizontal
layout only for the exact lowercase value `horizontal`. Uppercase `HORIZONTAL` consequently remains
vertical. Statement boundaries can occur on the same physical line outside quoted and bracketed values.

Reserved lexer keywords used as band categories require quotes, such as `"bar"`. Quoted values and
ordinary identifiers retain their authored selections. Band scales use the first occurrence of
each category to build the unique coordinate domain, as D3 does; canonical categories, plot data
and repeated tick occurrences remain intact. Repeated categories therefore share a position without
compressing later unique categories. XY Chart always emits a responsive SVG in the selected upstream
renderer, including when `xyChart.useMaxWidth` is false.

Missing band samples end a line run or occupy an unpainted bar slot with a zero extent. The
Mermaid DOM gate treats two upstream XY Chart fixtures' `NaN` bar extents as the same unpainted
slots. This applies to the upstream SVG only, in non-strict modes, for a bare bar rect with its value
axis origin absent and a finite category position and span. Native themes put multiple bar series
in separate slots within each category band. The classic theme retains the upstream overlay.

Numeric ranges and plot lists apply ECMAScript whitespace consistently through parsing and
original-source diagnostics: BOM is permitted padding, while NEL cannot be discarded to make an
invalid number valid. Numeric token grammar remains separate from JavaScript conversion, as in
Pie and Sankey. Generated numeric x labels use JavaScript Number stringification, including its
exponent thresholds, shortest rounded representation, unsigned zero, and nonfinite values. Owners:
[numeric whitespace tests](../../crates/merman-core/tests/xychart_numeric_whitespace_parity_test.rs)
and [cross-family numeric tests](../../crates/merman-core/tests/popular_numeric_grammar_parity_test.rs).

Owners: [parser](../../crates/merman-core-structured/src/xychart.rs),
[XYChart layout](../../crates/merman-render-charts/src/xychart/layout.rs),
[SVG tests](../../crates/merman-render/tests/xychart_svg_test.rs), and
[literal-text tests](../../crates/merman-render/tests/xychart_literal_text_test.rs).

## ZenUML

ZenUML has its own grammar, canonical semantic/editor model, typed layout, and native SVG. It is a
separate external comparison lane against the selected ZenUML Core graph, outside the built-in
Mermaid SVG matrix. Canvas/DOM shaping, icon glyph metrics, and baseline rounding remain browser
measurement boundaries. Layout formulas must trace to the selected oracle's SVG/positioning
sources; a Sequence translation or fixture-specific widths are not acceptable replacements.

Companion updates require the manual external-browser admission workflow, including security and
resource evidence. Parser acceptance alone does not admit a version. Owners:
[ZenUML parser decision](../adr/0075-zenuml-parser-technology.md),
[typed-render tests](../../crates/merman/tests/zenuml_typed_render.rs),
[SVG tests](../../crates/merman-render/tests/zenuml_svg_test.rs), and
[browser probe contract](../../tools/upstreams/ZENUML_BROWSER_ADMISSION_PROBES.json).
