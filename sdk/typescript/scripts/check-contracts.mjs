// Contract check (SAI-147 AC4): catch an intentional schema
// change before it reaches a consumer, and name the action.
//
//   node scripts/check-contracts.mjs --binary /path/to/saiakera
//   node scripts/check-contracts.mjs --binary /path/to/saiakera --self-test
//
// Checks, all against the live binary:
// 1. regenerating src/generated.ts from the live schema map
//    reproduces the committed file byte for byte;
// 2. the discovery schema fingerprint in the generated header
//    equals the live `capabilities` fingerprint;
// 3. the advertised limits vocabulary (keys, and the
//    clock-range bound) matches discovery-types.ts expectations;
// 4. `describe clock-range` still publishes the same input names
//    and error codes the SDK is typed against;
// 5. topic answers stay inside the advertised byte/result budget;
// 6. lens route answers (SAI-154) keep the same byte budget;
// 7. shared validation-limit constants (SAI-267) in the
//    committed generated.ts equal the live canonical
//    sources: the schema seed maximum and the capabilities
//    media limits.
//
// `--self-test` additionally proves the catcher works: it mutates
// a copy of the live schemas (renames a field), regenerates in
// memory, and requires the comparison to detect the difference.
// The committed file is never touched by the self-test.
//
// On failure the script exits 1 and prints the compatibility
// action: regenerate, review the diff as a contract change,
// update fixtures/tests, then re-run this check.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  generateTypes,
  executableSeedMaxFromSchemas,
  MEDIA_LIMIT_KEYS,
} from "./generate-types.mjs";

const PACKAGE_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const GENERATED_PATH = join(PACKAGE_ROOT, "src", "generated.ts");
const ACTION =
  "compatibility action: run `node scripts/generate-types.mjs --binary <saiakera>`, review the generated diff as a contract change (field renames/removals are breaking for consumers), update fixtures/tests that relied on the old shape, then re-run this check";

const EXPECTED_LIMIT_KEYS = [
  "ambiguous_reference_code",
  "articulation_max_bones",
  "articulation_max_frames_per_second",
  "cinematic_document_bytes",
  "cinematic_max_placements",
  "clock_range_max_frames",
  "comfy_cfg_max",
  "comfy_cfg_min",
  "comfy_image_max_dimension_px",
  "comfy_image_min_dimension_px",
  "comfy_media_recipe_schema",
  "comfy_recipe_invalid_request_code",
  "comfy_recipe_paid_unauthorized_code",
  "comfy_recipe_plan_schema",
  "comfy_recipe_stale_plan_code",
  "comfy_recipe_unknown_code",
  "context_default_max_depth",
  "context_default_max_nodes",
  "continuity_max_actors_per_scene",
  "continuity_max_scenes",
  "cyclic_group_code",
  "device_unavailable_code",
  "finish_max_samples",
  "foreign_reference_code",
  "incompatible_topology_code",
  "input_too_large_code",
  "invalid_bake_code",
  "invalid_clip_code",
  "invalid_proposal_code",
  "invalid_rig_code",
  "invalid_scope_code",
  "invalid_timeline_code",
  "invalid_vector_recipe_code",
  "lesson_encode_operation",
  "max_document_bytes",
  "max_input_bytes",
  "max_message_bytes",
  "media_provenance_summary_schema",
  "media_provenance_surface_max_bytes",
  "message_too_large_code",
  "missing_font_code",
  "missing_glyph_code",
  "no_retained_result_code",
  "operation_budget_exceeded_code",
  "operation_budget_frames",
  "operation_cancelled_code",
  "operation_deadline_exceeded_code",
  "operation_parent_calls",
  "operation_parent_pixels",
  "operation_parent_result_bytes",
  "operation_parent_time_ms",
  "operation_parent_variants",
  "program_text_not_allowed_code",
  "proposal_max_bytes",
  "proposal_max_diff_paths",
  "provenance_candidate_max_count",
  "provenance_foreign_reference_code",
  "provenance_stale_reference_code",
  "provenance_unavailable_code",
  "recipe_character2d_compact_max_bytes",
  "recipe_compare_compact_max_bytes",
  "recipe_concept_compact_max_bytes",
  "recipe_detail_max_bytes",
  "recipe_drawing_holds_compact_max_bytes",
  "recipe_evade_compact_max_bytes",
  "recipe_finish_compact_max_bytes",
  "recipe_lesson_compact_max_bytes",
  "recipe_parallax_compact_max_bytes",
  "recipe_review_compact_max_bytes",
  "recipe_text_fallback_max_bytes",
  "recipe_toon_compact_max_bytes",
  "result_too_large_code",
  "stale_context_code",
  "stale_proposal_code",
  "subdivision_limit_code",
  "traversal_bound_exceeded_code",
  "unknown_recipe_code",
  "vector_max_frames",
  "vector_max_groups",
  "vector_max_layers",
  "vector_max_path_commands",
  "vector_max_text_chars",
  "vector_render_feature_enabled",
  "vector_schema",

];

const EXPECTED_CLOCK_RANGE_INPUTS = ["start", "end", "base_revision"];
const EXPECTED_CLOCK_RANGE_ERRORS = ["invalid_arguments", "stale_revision", "invalid_range"];

function runBinary(binary, args) {
  try {
    return execFileSync(binary, args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  } catch (error) {
    const stderr = error?.stderr ? String(error.stderr) : "";
    throw new Error(`could not run ${binary} ${args.join(" ")}: ${error.message}${stderr ? `\n${stderr}` : ""}`);
  }
}

function fail(failures, message) {
  failures.push(message);
  console.error(`FAIL ${message}`);
}

function headerFingerprint(text) {
  const match = /^\/\/ schema_fingerprint: (\S+)$/m.exec(text);
  return match ? match[1] : undefined;
}

function diffHint(expected, actual) {
  const a = expected.split("\n");
  const b = actual.split("\n");
  for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
    if (a[i] !== b[i]) {
      return `first difference at line ${i + 1}:\n  committed: ${a[i] ?? "<missing>"}\n  live:      ${b[i] ?? "<missing>"}`;
    }
  }
  return "files differ only in trailing whitespace";
}

function checkContracts(binary, failures) {
  const schemas = JSON.parse(runBinary(binary, ["schema"]));
  const caps = JSON.parse(runBinary(binary, ["capabilities", "--json"]));
  const card = JSON.parse(runBinary(binary, ["capabilities", "--describe", "clock-range"]));
  const topicWire = runBinary(binary, ["capabilities", "--topic", "clock range"]);
  const topic = JSON.parse(topicWire);
  const fingerprint = caps?.discovery?.schema_fingerprint;
  const committed = readFileSync(GENERATED_PATH, "utf8");

  // 2. Fingerprint recorded at generation time still matches.
  if (headerFingerprint(committed) !== fingerprint) {
    fail(
      failures,
      `schema fingerprint changed (committed ${headerFingerprint(committed)}, live ${fingerprint}); ${ACTION}`,
    );
  }
  // 1. Regeneration reproduces the committed types.
  const regenerated = generateTypes(schemas, fingerprint, caps?.limits);
  if (regenerated !== committed) {
    fail(failures, `generated types drift from live schemas: ${diffHint(committed, regenerated)}; ${ACTION}`);
  }
  // 3. Limits vocabulary unchanged.
  const liveKeys = Object.keys(caps?.limits ?? {}).sort();
  const expectedKeys = [...EXPECTED_LIMIT_KEYS].sort();
  if (JSON.stringify(liveKeys) !== JSON.stringify(expectedKeys)) {
    fail(
      failures,
      `limits vocabulary changed (missing: ${expectedKeys.filter((k) => !liveKeys.includes(k)).join(", ") || "none"}; extra: ${liveKeys.filter((k) => !expectedKeys.includes(k)).join(", ") || "none"}); ${ACTION}`,
    );
  }
  if (card?.limits?.clock_range_max_frames !== caps?.limits?.clock_range_max_frames) {
    fail(failures, "describe card limits disagree with capabilities limits");
  }
  // 4. Clock-range signature unchanged.
  const inputNames = (card?.inputs ?? []).map((input) => input.name);
  if (JSON.stringify(inputNames) !== JSON.stringify(EXPECTED_CLOCK_RANGE_INPUTS)) {
    fail(failures, `describe clock-range inputs changed (${inputNames.join(", ")}); ${ACTION}`);
  }
  for (const code of EXPECTED_CLOCK_RANGE_ERRORS) {
    if (!(card?.errors ?? []).includes(code)) {
      fail(failures, `describe clock-range no longer publishes error code ${code}; ${ACTION}`);
    }
  }
  // 5. Topic budget holds on the wire.
  const maxBytes = caps?.discovery?.topic_max_bytes;
  const maxResults = caps?.discovery?.topic_max_results;
  if (typeof maxBytes === "number" && topicWire.trim().length > maxBytes) {
    fail(failures, `topic answer is ${topicWire.trim().length} bytes, over the advertised ${maxBytes}`);
  }
  if (typeof maxResults === "number" && (topic?.results?.length ?? 0) > maxResults) {
    fail(failures, `topic answer exceeds the advertised ${maxResults} results`);
  }
  // 6. Lens route answers stay inside the same byte budget
  // (SAI-154): one brief, one lens, one descriptor, one
  // bounded next action — never the full catalog.
  const routeWire = runBinary(binary, ["capabilities", "--route", "orbit around the orrery"]);
  const route = JSON.parse(routeWire);
  if (route?.schema !== "saiakera.discovery.route.v1" || route?.lens !== "camera") {
    fail(failures, `route answer changed shape (schema=${route?.schema}, lens=${route?.lens})`);
  }
  if (typeof maxBytes === "number" && routeWire.trim().length > maxBytes) {
    fail(failures, `route answer is ${routeWire.trim().length} bytes, over the advertised ${maxBytes}`);
  }
  // 7. Generated validation-limit constants equal the live
  // canonical sources (SAI-267 drift catcher): the seed
  // bound from the schema map, the media bounds from the
  // capabilities limits Rust publishes from its enforcing
  // constants. Regeneration byte-compare alone would pass
  // a generation that read a stale schema snapshot; this
  // pins the constants themselves to the live binary.
  const generatedConstant = (name) => {
    const seed = new RegExp(`^export const ${name}: bigint = (\\d+)n;$`, "m").exec(committed);
    if (seed) return BigInt(seed[1]);
    const plain = new RegExp(`^export const ${name} = (-?[0-9]+(?:\\.[0-9]+)?);$`, "m").exec(committed);
    return plain ? Number(plain[1]) : undefined;
  };
  const liveSeedMax = executableSeedMaxFromSchemas(schemas);
  if (generatedConstant("EXECUTABLE_SEED_MAX") !== BigInt(liveSeedMax)) {
    fail(
      failures,
      `generated EXECUTABLE_SEED_MAX does not equal the live schema seed maximum ${liveSeedMax}; ${ACTION}`,
    );
  }
  for (const [exportName, key] of MEDIA_LIMIT_KEYS) {
    if (generatedConstant(exportName) !== caps?.limits?.[key]) {
      fail(
        failures,
        `generated ${exportName} does not equal live limits ${key}=${caps?.limits?.[key]}; ${ACTION}`,
      );
    }
  }
  return { schemas, fingerprint, committed, limits: caps?.limits };
}

function selfTest(schemas, fingerprint, committed, failures, limits) {
  const mutated = JSON.parse(JSON.stringify(schemas));
  const row = mutated?.film_clock_range?.$defs?.ClockRangeRow;
  if (!row?.properties?.world) {
    fail(failures, "self-test setup: ClockRangeRow.world not found in live schemas");
    return;
  }
  row.properties.world_frame = row.properties.world;
  delete row.properties.world;
  if (Array.isArray(row.required)) {
    row.required = row.required.map((name) => (name === "world" ? "world_frame" : name));
  }
  const mutatedText = generateTypes(mutated, fingerprint, limits);
  if (mutatedText === committed) {
    fail(failures, "self-test: the checker FAILED to detect an intentional schema change (world renamed to world_frame)");
    return;
  }
  console.log(
    `SELF-TEST PASS intentional schema change detected (ClockRangeRow.world -> world_frame); ${ACTION}`,
  );
}

function main(argv) {
  const args = argv.slice(2);
  const binaryIndex = args.indexOf("--binary");
  const binary =
    binaryIndex === -1 ? process.env.SAIKERA_BIN : args[binaryIndex + 1];
  if (binary === undefined) {
    console.error(
      "check-contracts needs --binary <saiakera> (or SAIKERA_BIN); compatibility action: build saiakera first (cargo build --release --locked) and pass its binary path",
    );
    process.exit(2);
  }
  const failures = [];
  let state;
  try {
    state = checkContracts(binary, failures);
  } catch (error) {
    console.error(`FAIL could not run contract checks: ${error.message}; ${ACTION}`);
    process.exit(1);
  }
  if (args.includes("--self-test")) {
    selfTest(state.schemas, state.fingerprint, state.committed, failures, state.limits);
  }
  if (failures.length > 0) {
    console.error(`contract check FAILED with ${failures.length} finding(s)`);
    process.exit(1);
  }
  console.log(
    `contract check PASS fingerprint=${state.fingerprint} schemas=${Object.keys(state.schemas).length}`,
  );
}

main(process.argv);
