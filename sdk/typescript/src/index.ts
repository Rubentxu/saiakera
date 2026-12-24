// Public entry point of the Saiakera TypeScript SDK (SAI-147).
//
// A short typed program queries the installed engine locally:
//
// ```ts
// import { createSaiakeraClient, montageFrame } from "@saiakera/sdk";
//
// const sai = createSaiakeraClient({ binaryPath: "/path/to/saiakera" });
// const card = await sai.describe("clock-range");
// const range = await sai.clockRange(
//   { start: montageFrame(41), end: montageFrame(56) },
//   { filmPath: "film.json" },
// );
// ```
//
// Types in `./generated.js` derive from the published JSON
// Schemas (`saiakera schema`); refresh them with
// `node scripts/generate-types.mjs`. Discovery shapes live in
// `./discovery-types.js` and are verified against the live binary
// by `node scripts/check-contracts.mjs`. Rust remains the only
// authority for clock, validation and measurement rules.

export * from "./authoring.js";
export * from "./geometry.js";
export * from "./batch.js";
export * from "./compare.js";
export * from "./review.js";
export * from "./camera.js";
export * from "./storyboard.js";
export * from "./animatic.js";
export * from "./orrery.js";
export * from "./evade-fall.js";
export * from "./finish.js";
export * from "./inspect.js";
export * from "./codemode.js";
export * from "./brands.js";
export * from "./client.js";
export * from "./discovery-types.js";
export * from "./media.js";
export * from "./media-workflow.js";
export * from "./media-blueprint.js";
export * from "./media-install.js";
export * from "./media-recipe.js";
export * from "./media-provenance.js";
export * from "./comfy-bindings.js";
export * from "./errors.js";
export * from "./seed.js";
export * from "./transport.js";
export * from "./generated.js";
