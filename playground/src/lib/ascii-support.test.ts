import assert from "node:assert/strict";
import test from "node:test";

import { GENERATED_ASCII_CAPABILITIES } from "../generated/ascii-capabilities.ts";
import {
  FALLBACK_ASCII_CAPABILITIES,
  FALLBACK_ASCII_SUPPORTED_TYPES,
  asciiSupportLabelKey,
  canonicalAsciiDiagramType,
  isAsciiSupported,
} from "./ascii-support.ts";

test("fallback uses the complete generated binding capability projection", () => {
  assert.equal(FALLBACK_ASCII_CAPABILITIES, GENERATED_ASCII_CAPABILITIES);
  assert.equal(FALLBACK_ASCII_CAPABILITIES.length, 35);
  assert.equal(
    new Set(FALLBACK_ASCII_CAPABILITIES.map(({ diagram_type }) => diagram_type))
      .size,
    FALLBACK_ASCII_CAPABILITIES.length
  );

  assert.deepEqual(
    FALLBACK_ASCII_SUPPORTED_TYPES,
    FALLBACK_ASCII_CAPABILITIES.filter(
      ({ primary_projection }) => primary_projection !== "none"
    ).map(({ diagram_type }) => diagram_type)
  );
  assert.deepEqual(FALLBACK_ASCII_SUPPORTED_TYPES, [
    "agentflow",
    "architecture",
    "block",
    "c4",
    "class",
    "cynefin",
    "er",
    "eventmodeling",
    "flowchart",
    "gantt",
    "gitgraph",
    "info",
    "ishikawa",
    "journey",
    "json",
    "kanban",
    "mindmap",
    "packet",
    "pie",
    "quadrantchart",
    "radar",
    "railroad",
    "requirement",
    "sankey",
    "sequence",
    "state",
    "swimlane",
    "timeline",
    "treeView",
    "treemap",
    "usecase",
    "venn",
    "wardley",
    "xychart",
    "zenuml",
  ]);

  const flowchart = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "flowchart"
  );
  assert.deepEqual(flowchart?.layout_profiles, ["canonical", "compact", "auto"]);
  assert.deepEqual(flowchart?.width_profiles, ["unicode", "cjk"]);
  assert.deepEqual(flowchart?.encodings, [
    "plain",
    "ansi16",
    "ansi256",
    "truecolor",
    "html",
  ]);
  assert.deepEqual(flowchart?.fallback_encodings, ["plain"]);

  for (const diagramType of ["cynefin", "json", "wardley"]) {
    const capability = FALLBACK_ASCII_CAPABILITIES.find(
      ({ diagram_type }) => diagram_type === diagramType
    );
    assert.ok(capability, `${diagramType} is included in the total matrix`);
    assert.equal(asciiSupportLabelKey(capability), "asciiSupport.levels.partial");
    assert.equal(capability.primary_projection, "diagrammatic");
    assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes(diagramType));
  }
  const info = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "info"
  );
  assert.ok(info, "info is included in the total matrix");
  assert.equal(asciiSupportLabelKey(info), "asciiSupport.structuredText");
  assert.equal(info.primary_projection, "structured_text");
  assert.equal(asciiSupportLabelKey(null), "asciiSupport.unsupported");
  const agentflow = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "agentflow"
  );
  assert.equal(
    asciiSupportLabelKey(agentflow ?? null),
    "asciiSupport.levels.partial"
  );
  assert.equal(agentflow?.primary_projection, "diagrammatic");
  assert.deepEqual(agentflow?.layout_profiles, ["canonical"]);
  assert.deepEqual(agentflow?.graph_presentations, ["strict", "adaptive"]);
  assert.deepEqual(agentflow?.fallback_encodings, ["plain"]);
  assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes("agentflow"));
  for (const diagramType of ["architecture", "usecase", "block", "c4", "gitgraph"]) {
    const capability = FALLBACK_ASCII_CAPABILITIES.find(
      ({ diagram_type }) => diagram_type === diagramType
    );
    assert.equal(
      asciiSupportLabelKey(capability ?? null),
      "asciiSupport.levels.partial"
    );
    assert.equal(capability?.primary_projection, "diagrammatic");
    assert.deepEqual(capability?.layout_profiles, ["canonical"]);
    assert.deepEqual(capability?.graph_presentations, ["strict"]);
    assert.deepEqual(capability?.fallback_encodings, ["plain"]);
    assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes(diagramType));
  }
  const swimlane = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "swimlane"
  );
  assert.deepEqual(swimlane?.layout_profiles, ["canonical", "compact", "auto"]);
  assert.equal(swimlane?.primary_projection, "diagrammatic");
  assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes("swimlane"));

  const state = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "state"
  );
  assert.deepEqual(state?.layout_profiles, ["canonical"]);
});

test("Requirement fallback metadata admits canonical spatial and adaptive records", () => {
  const requirement = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "requirement"
  );
  assert.ok(requirement);
  assert.equal(asciiSupportLabelKey(requirement), "asciiSupport.levels.partial");
  assert.equal(requirement.semantic_coverage, "partial");
  assert.equal(requirement.primary_projection, "diagrammatic");
  assert.equal(requirement.structured_text_fallback, true);
  assert.deepEqual(requirement.layout_profiles, ["canonical"]);
  assert.deepEqual(requirement.graph_presentations, ["strict", "adaptive"]);
  assert.deepEqual(requirement.width_profiles, ["unicode", "cjk"]);
  assert.deepEqual(requirement.encodings, [
    "plain",
    "ansi16",
    "ansi256",
    "truecolor",
    "html",
  ]);
  assert.deepEqual(requirement.fallback_encodings, ["plain"]);
  assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes("requirement"));
});

test("Pie fallback metadata admits canonical strict percent bars and complete records", () => {
  const pie = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "pie"
  );
  assert.ok(pie);
  assert.equal(asciiSupportLabelKey(pie), "asciiSupport.levels.partial");
  assert.equal(pie.semantic_coverage, "partial");
  assert.equal(pie.primary_projection, "diagrammatic");
  assert.equal(pie.structured_text_fallback, true);
  assert.deepEqual(pie.layout_profiles, ["canonical"]);
  assert.deepEqual(pie.graph_presentations, ["strict"]);
  assert.deepEqual(pie.width_profiles, ["unicode", "cjk"]);
  assert.deepEqual(pie.encodings, [
    "plain",
    "ansi16",
    "ansi256",
    "truecolor",
    "html",
  ]);
  assert.deepEqual(pie.fallback_encodings, ["plain"]);
  assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes("pie"));
});

test("Gantt fallback metadata admits a canonical strict timeline and complete records", () => {
  const gantt = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "gantt"
  );
  assert.ok(gantt);
  assert.equal(asciiSupportLabelKey(gantt), "asciiSupport.levels.partial");
  assert.equal(gantt.semantic_coverage, "partial");
  assert.equal(gantt.primary_projection, "diagrammatic");
  assert.equal(gantt.structured_text_fallback, true);
  assert.deepEqual(gantt.layout_profiles, ["canonical"]);
  assert.deepEqual(gantt.graph_presentations, ["strict"]);
  assert.deepEqual(gantt.width_profiles, ["unicode", "cjk"]);
  assert.deepEqual(gantt.encodings, [
    "plain",
    "ansi16",
    "ansi256",
    "truecolor",
    "html",
  ]);
  assert.deepEqual(gantt.fallback_encodings, ["plain"]);
  assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes("gantt"));
});

test("ZenUML fallback metadata admits its own canonical strict projection and complete records", () => {
  const zenuml = FALLBACK_ASCII_CAPABILITIES.find(
    ({ diagram_type }) => diagram_type === "zenuml"
  );
  assert.ok(zenuml);
  assert.equal(asciiSupportLabelKey(zenuml), "asciiSupport.levels.partial");
  assert.equal(zenuml.semantic_coverage, "partial");
  assert.equal(zenuml.primary_projection, "diagrammatic");
  assert.equal(zenuml.structured_text_fallback, true);
  assert.deepEqual(zenuml.layout_profiles, ["canonical"]);
  assert.deepEqual(zenuml.graph_presentations, ["strict"]);
  assert.deepEqual(zenuml.width_profiles, ["unicode", "cjk"]);
  assert.deepEqual(zenuml.encodings, [
    "plain",
    "ansi16",
    "ansi256",
    "truecolor",
    "html",
  ]);
  assert.deepEqual(zenuml.fallback_encodings, ["plain"]);
  assert.ok(FALLBACK_ASCII_SUPPORTED_TYPES.includes("zenuml"));
});

test("support labels follow the generated projection kind", () => {
  const byType = new Map(
    FALLBACK_ASCII_CAPABILITIES.map((capability) => [
      capability.diagram_type,
      capability,
    ])
  );

  assert.equal(
    asciiSupportLabelKey(byType.get("flowchart") ?? null),
    "asciiSupport.levels.partial"
  );
  assert.equal(
    asciiSupportLabelKey(byType.get("swimlane") ?? null),
    "asciiSupport.levels.partial"
  );
  assert.equal(
    asciiSupportLabelKey(byType.get("pie") ?? null),
    "asciiSupport.levels.partial"
  );
  assert.equal(
    asciiSupportLabelKey(byType.get("gantt") ?? null),
    "asciiSupport.levels.partial"
  );
  assert.equal(
    asciiSupportLabelKey(byType.get("zenuml") ?? null),
    "asciiSupport.levels.partial"
  );
  assert.equal(
    asciiSupportLabelKey(byType.get("wardley") ?? null),
    "asciiSupport.levels.partial"
  );
  assert.equal(
    asciiSupportLabelKey(byType.get("info") ?? null),
    "asciiSupport.structuredText"
  );
  assert.equal(asciiSupportLabelKey(null), "asciiSupport.unsupported");
});

test("canonicalAsciiDiagramType normalizes railroad dialects and gitGraph", () => {
  for (const dialect of ["railroadEbnf", "railroadAbnf", "railroadPeg"]) {
    assert.equal(canonicalAsciiDiagramType(dialect), "railroad");
    assert.equal(isAsciiSupported(dialect), true);
  }
  assert.equal(canonicalAsciiDiagramType("gitGraph"), "gitgraph");
  assert.equal(isAsciiSupported("gitGraph"), true);
});
