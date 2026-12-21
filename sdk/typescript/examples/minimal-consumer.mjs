#!/usr/bin/env node
// Minimal clean consumer (SAI-147 AC1): a short program that
// queries the installed engine with no Rust checkout, GPU,
// sandbox or API key — only the saiakera binary and a film file.
//
// Usage:
//   SAIKERA_BIN=/path/to/saiakera node examples/minimal-consumer.mjs
//   node examples/minimal-consumer.mjs /path/to/saiakera ./some-film.json
//
// It loads capabilities, describes the clock-range signature and
// reads the reference range [41, 56) of the bundled
// reference-film.json in one domain call, then checks the
// hand-derived expectation from SAI-143 (worlds 41, thirteen
// times 42, then 43; declared pause [42, 54) at world 42).

import { createSaiakeraClient, montageFrame } from "../dist/index.js";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const binaryPath = process.argv[2] ?? process.env.SAIKERA_BIN;
const filmPath = process.argv[3] ?? join(here, "reference-film.json");

if (!binaryPath) {
  console.error("usage: SAIKERA_BIN=/path/to/saiakera node examples/minimal-consumer.mjs");
  process.exit(2);
}

const sai = createSaiakeraClient({ binaryPath, filmPath });

const version = await sai.version();
const capabilities = await sai.capabilities();
const card = await sai.describe("clock-range");
const range = await sai.clockRange({ start: montageFrame(41), end: montageFrame(56) });

const worlds = range.rows.map((row) => Number(row.world));
const expectedWorlds = [41, ...Array(13).fill(42), 43];
const pauses = range.pauses.map((pause) => ({
  shot: String(pause.shot),
  start: Number(pause.start),
  end: Number(pause.end),
  world: Number(pause.world),
}));

const summary = {
  version: `${version.name} ${version.version}`,
  build_revision: version.build_revision,
  schema_fingerprint: capabilities.discovery.schema_fingerprint,
  clock_range_max_frames: capabilities.limits.clock_range_max_frames,
  describe_clock_range_inputs: card.inputs.map((input) => input.name),
  describe_clock_range_available: card.available,
  film: String(range.film),
  base_revision: range.baseRevision,
  worlds,
  pauses,
};

console.log(JSON.stringify(summary, null, 2));

const problems = [];
if (JSON.stringify(worlds) !== JSON.stringify(expectedWorlds)) {
  problems.push(`worlds ${JSON.stringify(worlds)} != expected ${JSON.stringify(expectedWorlds)}`);
}
if (JSON.stringify(pauses) !== JSON.stringify([{ shot: "B", start: 42, end: 54, world: 42 }])) {
  problems.push(`pauses ${JSON.stringify(pauses)} != expected declared pause [42,54) at world 42`);
}
if (range.selectedTakeId !== null) {
  problems.push("CLI transport must resolve the original assembly (selectedTakeId null)");
}

if (problems.length > 0) {
  console.error(`CONSUMER FAIL: ${problems.join("; ")}`);
  process.exit(1);
}
console.log("CONSUMER PASS reference clock range [41,56) read in one domain call");
