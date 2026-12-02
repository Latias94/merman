; Portable injections require delimiter-free payload nodes and standard query
; predicates. Families that require editor-specific offsets remain N/A.

; Frontmatter body excludes Mermaid's --- delimiters while preserving YAML line
; endings.
((frontmatter_body) @injection.content
  (#set! injection.language "yaml"))

([
  (flow_shape_data_yaml)
  (swimlane_shape_data_yaml)
  (agentflow_metadata_yaml)
] @injection.content
  (#set! injection.language "yaml")
  (#set! injection.include-children))

((usecase_json_statement value: (usecase_json_object) @injection.content)
  (#set! injection.language "json")
  (#set! injection.include-children))

; Event Modeling typed data blocks.
((event_data_block
  type: (event_data_type
    kind: (event_data_type_name) @_event_language)
  content: [
    (event_data_fragment)
    (event_nested_data_block)
  ] @injection.content)
  (#eq? @_event_language "json")
  (#set! injection.language "json")
  (#set! injection.combined))

((event_data_block
  type: (event_data_type
    kind: (event_data_type_name) @_event_language)
  content: [
    (event_data_fragment)
    (event_nested_data_block)
  ] @injection.content)
  (#eq? @_event_language "md")
  (#set! injection.language "markdown")
  (#set! injection.combined))

((event_data_block
  type: (event_data_type
    kind: (event_data_type_name) @_event_language)
  content: [
    (event_data_fragment)
    (event_nested_data_block)
  ] @injection.content)
  (#eq? @_event_language "html")
  (#set! injection.language "html")
  (#set! injection.combined))

; XY Chart Markdown text already exposes its delimiters separately.
((xy_chart_markdown_text
  [
    (xy_chart_markdown_content)
    (xy_chart_markdown_backtick_content)
  ] @injection.content)
  (#set! injection.language "markdown")
  (#set! injection.combined))
