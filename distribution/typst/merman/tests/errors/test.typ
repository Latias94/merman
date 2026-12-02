#import "@preview/merman:0.7.0": mermaid, mermaid-result
#import "../../src/errors.typ": diagram-error, error-location, error-message

#let invalid-source = ""

#let result = mermaid-result(invalid-source)
#assert(not result.ok, message: "invalid source should return a structured render error")
#assert.eq(result.code_name, "MERMAN_NO_DIAGRAM")
#assert(result.message != none, message: "invalid source should carry an error message")

#let malformed-source = "\u{feff}---\ntitle: 中文\n---\n%% 注释\nflowchart TD\nA --> ]"
#let parse-result = mermaid-result(malformed-source)
#assert(not parse-result.ok, message: "malformed source should return a parse error")
#assert.eq(parse-result.operation, "render-svg")
#assert.eq(parse-result.code_name, "MERMAN_PARSE_ERROR")
#assert.eq(parse-result.code, 5)
#assert.eq(parse-result.details.diagnostic.code, "merman.parse.diagram_parse")
#assert.eq(parse-result.details.diagnostic.diagram_type, "flowchart-v2")
#assert.eq(parse-result.details.diagnostic.span, (start: 54, end: 55, kind: "exact"))
#assert.eq(parse-result.location, (line: 6, column: 7))
#assert(error-message(parse-result).starts-with("6:7: "))
#let multibyte = mermaid-result("flowchart TD\nA[中] --> ]")
#assert.eq(multibyte.location, (line: 2, column: 10))
#assert.eq(
  error-location((diagnostic: (span: (start: 4, end: 5))), "A\r\n中"),
  (line: 2, column: 1),
)

#let counts = json(bytes("{\"above_js_safe\":9007199254740993,\"i64_max\":9223372036854775807,\"u64_max\":18446744073709551615}"))
#assert.eq(type(counts.above_js_safe), int)
#assert.eq(counts.above_js_safe, 9007199254740993)
#assert.eq(type(counts.i64_max), int)
#assert.eq(counts.i64_max, 9223372036854775807)
#assert.eq(type(counts.u64_max), float)

#mermaid(invalid-source, error-mode: "text")

#mermaid(invalid-source, error-mode: "placeholder", width: 80%)

#let light-message = context {
  assert.eq(text.fill, rgb("#b91c1c"))
  result.message
}
#diagram-error((: ..result, message: light-message), "text", auto)

#[
  #set text(fill: white)
  #let message = context {
    assert.eq(text.fill, rgb("#b91c1c"))
    result.message
  }
  #diagram-error((: ..result, message: message), "placeholder", 80%)
]

#page(fill: rgb("#111827"))[
  #let dark-message = context {
    assert.eq(text.fill, rgb("#fca5a5"))
    result.message
  }
  #diagram-error((: ..result, message: dark-message), "text", auto)
  #mermaid(malformed-source, document-context: true, error-mode: "text")
]

Error fixture passed.
