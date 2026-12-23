// Clean-consumer example (SAI-228): compose a typed ComfyUI
// image graph from the installed package only and print the
// exact workflow document plus its declared requirements.
// Authoring executes nothing — submission is a separate,
// explicit step (`comfySubmitImage` in client.ts) against an
// adopted local ComfyUI endpoint through the job store.
//
// Run after building the SDK (`tsc -p tsconfig.json`):
//   node examples/comfy-workflow.mjs

import { ComfyGraphBuilder, textToImageGraph } from "../dist/index.js";

let manual = ComfyGraphBuilder.fromBindings().addNode("4", "CheckpointLoaderSimple", {
  ckpt_name: "pinned.safetensors",
});
manual = manual.addNode("6", "CLIPTextEncode", {
  text: "a red cube on a table",
  clip: manual.node("4").output("clip"),
});
const manualGraph = manual.build();

const helperGraph = textToImageGraph({
  prompt: "a red cube on a table",
  negative: "blurry, deformed",
  model: "pinned.safetensors",
  seed: 42n,
  steps: 12,
  cfg: 7,
  width: 512,
  height: 512,
});

const document = {
  catalogRevision: helperGraph.catalogRevision,
  manualNodes: Object.keys(manualGraph.prompt).length,
  requirements: helperGraph.requirements,
  workflow: JSON.parse(helperGraph.workflowJson()),
};
console.log(JSON.stringify(document, null, 2));
