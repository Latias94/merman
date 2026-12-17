// Source translation: Mermaid 13.0.0
// packages/diagram-json (json, json-beta, yaml, yaml-beta).

const jsonRules = {
  json_diagram: ($) => seq(
    field('header', $.json_header),
    optional(seq(
      $._langium_body_boundary,
      optional(field('body', $.json_body)),
    )),
  ),

  json_header: ($) => field(
    'keyword',
    alias(token(prec(20, choice('json-beta', 'yaml-beta', 'json', 'yaml'))), $.diagram_keyword),
  ),

  json_body: ($) => choice(
    repeat1($._json_terminated_body_item),
    seq(
      repeat($._json_terminated_body_item),
      $.json_payload_line,
    ),
  ),

  _json_terminated_body_item: ($) => choice(
    $._langium_newline,
    seq($.json_payload_line, $._langium_newline),
  ),

  // JSON and YAML diagram bodies carry raw document syntax (including quotes,
  // percent signs, HTML-like text, and indentation-sensitive YAML mappings).
  json_payload_line: (_) => token(prec(1, /[^ \t\f\u00a0\r\n][^\r\n]*/)),
};

module.exports = { jsonRules };
