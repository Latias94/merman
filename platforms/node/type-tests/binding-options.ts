import {
  openDrawList,
  type MermanBindingOptions,
  type MermanBuffer,
  type MermanEngine,
  type MermanOperationRequest,
} from "../src/index.js";

declare const engine: MermanEngine;
const source = "flowchart TD\nA --> B";
for (const pipeline of ["parity", "static", "readable", "resvg-safe"] as const) {
  const options: MermanBindingOptions = {
    version: 4,
    svg: { pipeline, diagram_id: "example" },
    site_config: { layout: "dagre" },
    layout: { adaptation: "fit-width", container_width: 640 },
    parse: { suppress_errors: true },
    environment: { math_renderer: "ratex", text_measurement: "deterministic" },
  };
  engine.renderSvg(source, { options });
  engine.renderSvgSync(source, { options });
  engine.svgPlanJson(source, { options });
  engine.svgPlanJsonSync(source, { options });
}
engine.renderSvg(source, { optionsJson: "{}" });
const request: MermanOperationRequest = { operationId: "svg", source, optionsJson: "{}" };
engine.executeOperation(request);
const drawListRequest: MermanOperationRequest = {
  operationId: "draw-list-json",
  source,
  options: { draw_list: { expand_markers: true } },
};
engine.executeOperation(drawListRequest);
engine.executeOperationSync(drawListRequest);
engine.drawListJson(source, { options: drawListRequest.options });
engine.drawListJsonSync(source, { optionsJson: '{"draw_list":{"expand_markers":true}}' });
const bytes: MermanBuffer = engine.drawListBinarySync(source, { options: drawListRequest.options });
const pending: Promise<MermanBuffer> = engine.drawListBinary(source, { timeoutMs: 20 });
const prepared = engine.prepare(source);
const preparedDrawListJson: string = prepared.drawListJsonSync({ options: { draw_list: { expand_markers: true } } });
const preparedDrawListBytes: MermanBuffer = prepared.drawListBinarySync({ timeoutMs: 20, options: { draw_list: { expand_markers: false } } });
void [preparedDrawListJson, preparedDrawListBytes];
// @ts-expect-error Prepared DrawList requests do not accept diagramId.
prepared.drawListJsonSync({ diagramId: "x" });
// @ts-expect-error Prepared DrawList requests do not accept parse-time compatibility.
prepared.drawListBinarySync({ options: { compatibility: "mermaid-12" } });
// @ts-expect-error Prepared DrawList requests are synchronous and do not accept AbortSignal.
prepared.drawListBinarySync({ signal: new AbortController().signal });
prepared.dispose();
const view = openDrawList(bytes);
for (const group of view.readDrawing().groups) {
  for (const item of group.items) {
    if (item.kind === "path") {
      view.forEachPathCommand(item.commands.item, (opcode, flags, offset, arity) => {
        if (arity) view.data.getFloat64(offset, true);
      });
      // @ts-expect-error A path has no text runs.
      item.runs;
    }
  }
}
// @ts-expect-error Marker expansion takes a boolean.
engine.executeOperation({ operationId: "draw-list-json", source, options: { draw_list: { expand_markers: "true" } } });
engine[Symbol.dispose]();
engine[Symbol.asyncDispose]();
// @ts-expect-error Node artifacts do not render ASCII.
engine.renderSvg(source, { options: { ascii: { maxWidth: 40 } } });
// @ts-expect-error Export matte is owned by bitmap output.
engine.renderSvgSync(source, { options: { export_matte: "#ffffff" } });
// @ts-expect-error Arbitrary pipeline names are not supported.
engine.svgPlanJson(source, { options: { svg: { pipeline: "unknown" } } });
