import type { MermanBindingOptions, MermanEngine, MermanOperationRequest } from "../src/index.js";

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
