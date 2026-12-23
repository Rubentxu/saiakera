// Clean-consumer example (SAI-229): import a visual ComfyUI
// blueprint (upstream definitions.subgraphs shape) with the
// pure SDK mirror and print the expansion summary. The
// source is preserved verbatim beside the compiled prompt;
// authoring executes nothing — submission is a separate,
// explicit step (`comfySubmitImage`) or the Rust CLI import,
// which publishes the same record with Rust digests.
//
// Run after building the SDK (`tsc -p tsconfig.json`):
//   node examples/comfy-blueprint.mjs

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  COMFY_CATALOG_REVISION,
  comfySchemaSetFromObjectInfo,
  importVisualWorkflow,
} from "../dist/index.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const FIXTURES = join(HERE, "..", "fixtures");
const schemas = comfySchemaSetFromObjectInfo(
  COMFY_CATALOG_REVISION,
  JSON.parse(readFileSync(join(FIXTURES, "comfy-object-info.json"), "utf8")),
);
const source = JSON.parse(
  readFileSync(join(FIXTURES, "comfy-blueprint.json"), "utf8"),
);
const blueprint = importVisualWorkflow(source, schemas);

const document = {
  schema: blueprint.schema,
  sourceKind: blueprint.source_kind,
  expandedSubgraphs: blueprint.expanded_subgraphs,
  innerText: blueprint.prompt["20/2"].inputs.text,
  saveInputs: blueprint.prompt["21"].inputs,
  requirements: blueprint.requirements,
};
console.log(JSON.stringify(document, null, 2));
