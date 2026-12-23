// Clean-consumer example (SAI-231): resolve one typed
// portrait recipe request from a short semantic prompt.
// `portraitRecipeRequest` mirrors Rust's published defaults
// (seed 42, steps 20, cfg 7, 512x512) locally; compilation
// to the declarative digest-bound plan and gated execution
// stay Rust through the client (`comfyRecipePlan` /
// `comfyRecipeRun`, `media recipe plan|run`).
//
// Run after building the SDK (`tsc -p tsconfig.json`):
//   node examples/comfy-recipe.mjs

import { portraitRecipeRequest } from "../dist/index.js";

const request = portraitRecipeRequest({
  prompt: "portrait of a lighthouse keeper at dawn",
  model: "pinned.safetensors",
  seed: 7,
});

const document = {
  recipeId: "character-portrait",
  capability: "comfy-image-v1",
  request,
};
console.log(JSON.stringify(document, null, 2));
