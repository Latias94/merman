import type { Mermaid } from "mermaid";

import { initializeReferenceMermaid } from "../../../lib/mermaid-config.ts";
import {
  MERMAID_JS_VERSION,
} from "../../../runtime/mermaid-requirements.ts";
import { mermaidExternalModuleRegistrar } from "../../../runtime/external-module-registrar.ts";
import { assertRealmSourceBudget } from "../../../runtime/realm/channel-protocol.ts";
import {
  BenchmarkEngineError,
  runBenchmarkEngineStage,
  type BenchmarkEngineAdapter,
} from "../engine.ts";

let renderSequence = 0;

export const benchmarkEngineAdapter: BenchmarkEngineAdapter = {
  async initialize({ mark, payload, resourceUrl }) {
    if (resourceUrl !== null) {
      throw new BenchmarkEngineError(
        "protocol",
        "Mermaid benchmark received an unexpected resource URL."
      );
    }
    mark("engine_import_start");
    let mermaid: Mermaid;
    try {
      mermaid = await runBenchmarkEngineStage("engine-import", async () =>
        (await import("mermaid")).default
      );
    } finally {
      mark("engine_import_end");
    }

    mark("register_start");
    try {
      await runBenchmarkEngineStage("register", () =>
        mermaidExternalModuleRegistrar.register(
          mermaid,
          payload.externalRequirements
        )
      );
    } finally {
      mark("register_end");
    }

    mark("initialize_start");
    let version: string;
    try {
      await runBenchmarkEngineStage("initialize", () =>
        initializeReferenceMermaid(mermaid, payload.configJson, payload.theme, { diagramFont: payload.diagramFont })
      );
      assertRealmSourceBudget(payload.source);
      version = MERMAID_JS_VERSION;
    } finally {
      mark("initialize_end");
    }
    let disposed = false;
    return {
      version,
      dispose() {
        disposed = true;
      },
      async render() {
        if (disposed) {
          throw new BenchmarkEngineError(
            "disposed",
            "Mermaid benchmark session is disposed."
          );
        }
        return runBenchmarkEngineStage("render", async () =>
          (await mermaid.render(nextRenderId(), payload.source)).svg
        );
      },
    };
  },
};

function nextRenderId(): string {
  renderSequence += 1;
  return `merman-benchmark-mermaid-${renderSequence}`;
}
