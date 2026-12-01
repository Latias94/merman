const preambleExternals = ($) => [
  $._frontmatter_open,
  $._frontmatter_close,
  $._frontmatter_line_ending,
  $._frontmatter_range_bom,
];

const preambleRules = {
  bom: (_) => '\ufeff',

  _frontmatter_preamble: ($) => seq($.frontmatter, $._frontmatter_trailing_space),

  frontmatter: ($) => seq(
    alias($._frontmatter_open, $.frontmatter_delimiter),
    $._frontmatter_line_ending,
    optional($.frontmatter_body),
    alias($._frontmatter_close, $.frontmatter_delimiter),
  ),

  frontmatter_body: ($) => repeat1($.frontmatter_line),

  _frontmatter_trailing_space: (_) => token.immediate(
    /[\r\n\t\v\f \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]*[\r\n]/
  ),

  frontmatter_line: ($) => seq(optional($.frontmatter_content), $._frontmatter_line_ending),

  frontmatter_content: (_) => token(prec(-1, /[^\r\n]+/)),

  directive: ($) => seq(
    token(prec(10, '%%{')),
    optional($._directive_body),
    token.immediate('}%%'),
  ),

  comment: (_) => token(seq('%%', /[^\r\n]*/)),
};

module.exports = { preambleExternals, preambleRules };
