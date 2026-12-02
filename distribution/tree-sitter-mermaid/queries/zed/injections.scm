; Zed injection profile. Host Markdown grammars own Mermaid fence injection;
; this query only exposes embedded payloads inside a Mermaid source file.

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

([
  (xy_chart_markdown_content)
  (xy_chart_markdown_backtick_content)
] @injection.content
  (#set! injection.language "markdown-inline"))
