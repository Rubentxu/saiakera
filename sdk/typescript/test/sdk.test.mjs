// SDK regression suite (SAI-147). Pure unit and injected-transport
// tests always run; real-binary tests run when a saiakera binary
// is resolvable (SAIKERA_BIN, else `cargo metadata` target dir),
// which the gates lane guarantees by building first. Expectations
// for the reference clock range are the hand-derived SAI-143
// values, never read back from the implementation.

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { createServer } from "node:net";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const PACKAGE_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const DIST_INDEX = join(PACKAGE_ROOT, "dist", "index.js");

function ensureBuilt() {
  if (existsSync(DIST_INDEX)) return;
  const tsc = process.env.SAIKERA_TSC ?? "tsc";
  const built = spawnSync(tsc, ["-p", "tsconfig.json"], {
    cwd: PACKAGE_ROOT,
    encoding: "utf8",
  });
  if (built.status !== 0) {
    throw new Error(
      `SDK dist is missing and building with ${tsc} failed: ${built.stderr ?? built.stdout ?? "unknown error"}; run tsc -p tsconfig.json (or set SAIKERA_TSC) first`,
    );
  }
}

ensureBuilt();

const sdk = await import("../dist/index.js");
const {
  SaiakeraCancelledError,
  SaiakeraInputError,
  SaiakeraPlanError,
  SaiakeraTransportError,
  effectiveRevision,
  filmId,
  shotId,
  createSaiakeraClient,
  encodeSeedJsonNumber,
  filmClockBinding,
  local,
  localFrame,
  degrees,
  montageFrame,
  protectBigIntegers,
  radians,
  reportSeed,
  seedFromField,
  seedFromNumber,
  seedFromWire,
  seedToWire,
  toDegrees,
  toRadians,
  worldFrame,
  orbit,
  fixed,
  camera,
  EVADE_FALL_DESCRIPTOR,
  SaiakeraError,
  evadeFallAnchorSupport,
  evadeFallRecipe,
  planEvadeFallDirect,
  worldOfEvadeFallLocal,
} = sdk;

function resolveBinary() {
  if (process.env.SAIKERA_BIN) return process.env.SAIKERA_BIN;
  try {
    const meta = JSON.parse(
      execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
        cwd: PACKAGE_ROOT,
        encoding: "utf8",
      }),
    );
    const candidate = join(meta.target_directory, "release", "saiakera");
    return existsSync(candidate) ? candidate : null;
  } catch {
    return null;
  }
}

const BINARY = resolveBinary();

function tempDir(prefix) {
  return mkdtempSync(join(tmpdir(), prefix));
}

const PASS_SCENE = {
  version: 1,
  name: "sdk-probe",
  road: { x_limits: [-9, 9], z_limits: [-1.5, 1.5] },
  camera: {
    eye: [0, 3, 9],
    target: [0, 0.5, 0],
    target_actor: "beacon",
    fov_deg: 38,
    mode: "fixed",
  },
  subject: "beacon",
  instances: [{ id: "beacon", form: "sphere", radius: 0.5, position: [0, 0.5, 0] }],
};

function sceneFile(dir, scene) {
  const path = join(dir, "scene.json");
  writeFileSync(path, JSON.stringify(scene));
  return path;
}

test("seed codec preserves 64-bit values exactly and rejects unsafe numbers (AC5)", () => {
  assert.equal(seedToWire(9007199254740992n), "9007199254740992");
  assert.equal(seedToWire(9007199254740993n), "9007199254740993");
  assert.equal(seedFromWire("9007199254740993"), 9007199254740993n);
  assert.equal(encodeSeedJsonNumber(9007199254740993n), "9007199254740993");
  assert.equal(seedFromField("9007199254740992"), 9007199254740992n);
  // The double 9007199254740992 is past the safe-integer bound:
  // accepting it would silently change which seed was meant.
  assert.throws(() => seedFromNumber(9007199254740992), /safe-integer|bigint/);
  assert.throws(() => seedFromNumber(1.5), /safe-integer|bigint/);
  assert.equal(seedFromNumber(42), 42n);
  assert.throws(() => seedToWire(-1n), /\[0, 2\^64\)/);
  assert.throws(() => seedToWire(1n << 64n), /\[0, 2\^64\)/);
  const protectedText = protectBigIntegers('{"semilla":9007199254740993}');
  assert.equal(JSON.parse(protectedText).semilla, "9007199254740993");
});

test("frame and angle constructors check representability only (AC2/AC5)", () => {
  assert.equal(Number(montageFrame(41)), 41);
  assert.equal(Number(localFrame(5)), 5);
  assert.equal(Number(worldFrame(42)), 42);
  assert.throws(() => montageFrame(-1), /non-negative safe integer/);
  assert.throws(() => montageFrame(1.5), /non-negative safe integer/);
  assert.throws(() => degrees(Number.NaN), /finite/);
  const rad = toRadians(degrees(180));
  assert.ok(Math.abs(Number(rad) - Math.PI) < 1e-12);
  assert.ok(Math.abs(Number(toDegrees(radians(1))) - 57.29577951308232) < 1e-9);
});

test("injected transport: one run maps a clock range with branded rows (AC3)", async () => {
  const runs = [];
  const revision = "a".repeat(64);
  const transport = {
    async run(request) {
      runs.push(request.args);
      return {
        exitCode: 0,
        stdout: JSON.stringify({
          schema: "saiakera.film.clock-range.v1",
          film: "walk-two-shot",
          revision,
          selected_take_id: null,
          start: 41,
          end: 43,
          rows: [
            { montage: 41, shot: "B", local: 5, world: 41 },
            { montage: 42, shot: "B", local: 6, world: 42 },
          ],
          pauses: [{ shot: "B", start: 42, end: 43, world: 42 }],
        }),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport, filmPath: "film.json" });
  const range = await client.clockRange({ start: montageFrame(41), end: montageFrame(43) });
  assert.equal(runs.length, 1, "one domain call is one transport run, never per-frame");
  assert.deepEqual(runs[0], ["clock-range", "film.json", "41", "43"]);
  assert.equal(range.baseRevision, revision);
  assert.equal(range.effectiveRevision, revision);
  assert.equal(range.selectedTakeId, null);
  assert.equal(Number(range.rows[0].montage), 41);
  assert.equal(Number(range.rows[0].local), 5);
  assert.equal(Number(range.rows[1].world), 42);
  assert.equal(String(range.pauses[0].shot), "B");
});

test("injected transport: comfy catalog search/describe map one CLI run each (SAI-227)", async () => {
  const revision = "d".repeat(64);
  const runs = [];
  const searchReport = {
    schema: "saiakera.comfy-catalog-search.v1",
    endpoint: "http://127.0.0.1:8188",
    catalog_revision: revision,
    query: "acme",
    kind: "node",
    limit: 2,
    offset: 0,
    total_matches: 1,
    node_count: 8,
    model_count: 3,
    entries: [
      {
        id: "AcmeCustomWidget",
        kind: "node",
        display_name: "AcmeCustomWidget",
        category: "acme",
        python_module: "custom_nodes.acme.widgets",
        output_types: ["ACME_OUTPUT"],
        flags: {
          declared: false,
          observed: true,
          installed: true,
          obtainable: true,
          compatible: true,
          verified: false,
          authorized: true,
          known: false,
          custom: true,
        },
      },
    ],
    diagnostics: [
      {
        code: "comfy_model_missing",
        kind: "model",
        name: "absent.gguf",
        message: "required model is not cataloged",
      },
    ],
  };
  const describeReport = {
    schema: "saiakera.comfy-catalog-describe.v1",
    endpoint: "http://127.0.0.1:8188",
    catalog_revision: revision,
    id: "AcmeCustomWidget",
    kind: "node",
    display_name: "AcmeCustomWidget",
    category: "acme",
    python_module: "custom_nodes.acme.widgets",
    output_node: false,
    flags: searchReport.entries[0].flags,
    inputs: [
      { name: "widget", section: "required", type: "ACME_WIDGET" },
      { name: "gadget", section: "optional", type: "ACME_GADGET_TYPE" },
    ],
    outputs: [{ name: "result", type: "ACME_OUTPUT" }],
  };
  const transport = {
    async run(request) {
      runs.push(request.args);
      const isSearch = request.args[2] === "search";
      return {
        exitCode: 0,
        stdout: JSON.stringify(isSearch ? searchReport : describeReport),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport });
  const page = await client.comfyCatalogSearch({
    query: "acme",
    kind: "node",
    limit: 2,
    requiredModels: ["absent.gguf"],
    authorized: ["AcmeCustomWidget"],
    endpoint: "http://127.0.0.1:8188",
  });
  assert.deepEqual(runs[0], [
    "media",
    "catalog",
    "search",
    "--query=acme",
    "--kind=node",
    "--limit=2",
    "--required-models=absent.gguf",
    "--authorized=AcmeCustomWidget",
    "--endpoint=http://127.0.0.1:8188",
  ]);
  assert.equal(page.catalog_revision, revision);
  assert.equal(page.total_matches, 1);
  assert.equal(page.entries[0].flags.custom, true);
  assert.equal(page.entries[0].flags.verified, false);
  assert.equal(page.diagnostics[0].code, "comfy_model_missing");
  const card = await client.comfyCatalogDescribe("AcmeCustomWidget", {
    expectedRevision: revision,
  });
  assert.deepEqual(runs[1], [
    "media",
    "catalog",
    "describe",
    "AcmeCustomWidget",
    `--expected-revision=${revision}`,
  ]);
  assert.equal(card.inputs[0].type, "ACME_WIDGET", "unknown custom types preserved verbatim");
  assert.equal(card.outputs[0].type, "ACME_OUTPUT");
  assert.equal(runs.length, 2, "one domain call is one transport run");

  const stale = {
    async run() {
      return {
        exitCode: 1,
        stdout: "",
        stderr: JSON.stringify({
          error: { code: "comfy_catalog_stale", message: "stale revision", path: null },
        }),
      };
    },
  };
  const staleClient = createSaiakeraClient({ transport: stale });
  await assert.rejects(
    staleClient.comfyCatalogSearch({ expectedRevision: "0".repeat(64) }),
    (error) => {
      assert.ok(error instanceof SaiakeraInputError);
      assert.equal(error.code, "comfy_catalog_stale");
      return true;
    },
  );
});

test("injected transport: take-aware envelope keeps effective revision distinct (AC5)", async () => {
  const effective = "b".repeat(64);
  const take = "c".repeat(64);
  const transport = {
    async run() {
      return {
        exitCode: 0,
        stdout: JSON.stringify({
          schema: "saiakera.film.clock-range.v1",
          film: "walk-two-shot",
          revision: effective,
          selected_take_id: take,
          start: 0,
          end: 1,
          rows: [{ montage: 0, shot: "A", local: 0, world: 0 }],
          pauses: [],
        }),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport, filmPath: "film.json" });
  const range = await client.clockRange({ start: montageFrame(0), end: montageFrame(1) });
  assert.equal(range.baseRevision, null, "a take-resolved envelope does not invent a base revision");
  assert.equal(range.effectiveRevision, effective);
  assert.equal(range.selectedTakeId, take);
});

test("injected transport: exit 1 stays a typed input error, exit 2 stays a result (AC6)", async () => {
  const failing = {
    async run() {
      return {
        exitCode: 1,
        stdout: "",
        stderr: JSON.stringify({
          error: { code: "invalid_dimension", message: "bad size", path: "instances[0].size[1]" },
        }),
      };
    },
  };
  const clientA = createSaiakeraClient({ transport: failing });
  await assert.rejects(clientA.measureModules("scene.json"), (error) => {
    assert.ok(error instanceof SaiakeraInputError);
    assert.equal(error.code, "invalid_dimension");
    assert.equal(error.path, "instances[0].size[1]");
    return true;
  });

  const negative = {
    async run() {
      return {
        exitCode: 2,
        stdout: JSON.stringify({
          schema: "saiakera.modulos.v1",
          name: "sdk-probe",
          version: 1,
          measurement: {
            subject: "beacon",
            diagnostic: "occluded",
            isolated_px: 100,
            visible_px: 0,
            occluded_px: 100,
            clipped: false,
            occluded_by: "wall",
            depth_cm: 450,
            passed: false,
          },
          appearance: {
            vista: "neutra",
            semilla: 7,
            instante: 0,
            niebla: 0,
            ambar: [0, 0, 0],
            agua_simple: false,
            legibilidad_marcada: false,
          },
        }),
        stderr: "",
      };
    },
  };
  const clientB = createSaiakeraClient({ transport: negative });
  const report = await clientB.measureModules("scene.json");
  assert.equal(report.measurement.passed, false, "exit 2 is a typed result, never retried as transport failure");
  assert.equal(reportSeed(report), 7n);
});

test("cancellation rejects with the published cancelled code (AC3)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const client = createSaiakeraClient({ binaryPath: BINARY });
  const controller = new AbortController();
  controller.abort();
  await assert.rejects(
    client.capabilities({ signal: controller.signal }),
    (error) => {
      assert.ok(error instanceof SaiakeraCancelledError);
      assert.equal(error.code, "operation_cancelled");
      return true;
    },
  );
});

test("real binary: discovery, reference clock range and authoritative rejections (AC1/AC2)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const filmPath = join(PACKAGE_ROOT, "examples", "reference-film.json");
  const client = createSaiakeraClient({ binaryPath: BINARY, filmPath });

  const version = await client.version();
  assert.equal(version.schema, "saiakera.version.v1");
  assert.match(version.build_revision, /^([0-9a-f]{7,40}|unknown)$/);

  const caps = await client.capabilities();
  assert.equal(caps.schema, "saiakera.capabilities.v1");
  assert.equal(caps.limits.clock_range_max_frames, 256);
  assert.equal(caps.discovery.topic_max_bytes, 2048);
  assert.match(caps.discovery.schema_fingerprint, /^[0-9a-f]{64}$/);
  assert.ok(caps.commands.some((command) => command.name === "clock-range"));

  const topic = await client.topic("clock range");
  assert.equal(topic.schema, "saiakera.discovery.topic.v1");
  assert.ok(topic.results.length >= 1 && topic.results.length <= 5);
  assert.equal(topic.results[0].name, "clock-range");

  const card = await client.describe("clock-range");
  assert.deepEqual(
    card.inputs.map((input) => input.name),
    ["start", "end", "base_revision"],
  );
  assert.ok(card.errors.includes("stale_revision"));
  assert.equal(card.limits.clock_range_max_frames, 256);

  // SAI-201: CLI discovery names no session film, so the
  // bounded clock binding is absent instead of invented; an
  // MCP-shaped report (film_revision beside the build
  // revision) binds in one pure extraction.
  assert.equal(filmClockBinding(topic), undefined);
  assert.equal(filmClockBinding(card), undefined);
  const bound = filmClockBinding({
    results: [
      {
        name: "clock-range",
        available: true,
        scope: "Film document",
        revision: "buildrev",
        next_actions: ["describe", "call"],
        film_revision: "a".repeat(64),
        selected_take_id: null,
      },
    ],
  });
  assert.equal(bound.effectiveRevision, "a".repeat(64));
  assert.equal(bound.selectedTakeId, null);
  const boundTake = filmClockBinding({
    film_revision: "b".repeat(64),
    selected_take_id: "take-9",
  });
  assert.equal(boundTake.effectiveRevision, "b".repeat(64));
  assert.equal(boundTake.selectedTakeId, "take-9");

  // Legacy alias resolves to the same canonical card.
  const aliasCard = await client.describe("modulos");
  assert.equal(aliasCard.name, "rehearsal");

  // Unknown operation: Rust's structured rejection, hint included.
  await assert.rejects(client.describe("zzqxwobble"), (error) => {
    assert.ok(error instanceof SaiakeraInputError);
    assert.match(`${error.code} ${error.message}`, /unknown_operation|invalid_argument/);
    assert.match(error.message, /rehearsal/);
    return true;
  });

  // Reference range [41,56): hand-derived from the declared mapping
  // (SAI-143): 41, thirteen times 42 (freeze locals plus resumed
  // first frame), then 43; declared pause [42,54) at world 42.
  const range = await client.clockRange({ start: montageFrame(41), end: montageFrame(56) });
  assert.deepEqual(
    range.rows.map((row) => Number(row.world)),
    [41, ...Array(13).fill(42), 43],
  );
  assert.deepEqual(
    range.rows.map((row) => Number(row.local)),
    Array.from({ length: 15 }, (_, i) => 5 + i),
  );
  assert.equal(range.pauses.length, 1);
  assert.equal(Number(range.pauses[0].start), 42);
  assert.equal(Number(range.pauses[0].end), 54);
  assert.equal(Number(range.pauses[0].world), 42);
  assert.equal(range.baseRevision, range.effectiveRevision);
  assert.equal(range.selectedTakeId, null);

  // Invalid raw ranges are rejected authoritatively by Rust with
  // stable codes; the SDK adds no clock rules of its own.
  for (const [start, end, code] of [
    [56, 41, "invalid_argument"],
    [41, 41, "invalid_argument"],
    [0, 257, "frame_budget_exceeded"],
    [59, 61, "frame_out_of_range"],
  ]) {
    await assert.rejects(
      client.clockRange({ start: montageFrame(start), end: montageFrame(end) }),
      (error) => {
        assert.ok(error instanceof SaiakeraInputError, `expected input error, got ${error}`);
        assert.equal(error.code, code);
        return true;
      },
    );
  }

  const schemas = await client.schemas();
  assert.ok(schemas["film_clock_range"], "schema map publishes film_clock_range");
  assert.ok(schemas["film"], "schema map publishes film");
});

test("real binary: modules exit 2 is a typed result, exit 1 an input error, seed exact (AC5/AC6)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const dir = tempDir("saiakera-sdk-modules-");
  try {
    const client = createSaiakeraClient({ binaryPath: BINARY });

    const passing = await client.measureModules(sceneFile(dir, PASS_SCENE));
    assert.equal(passing.measurement.passed, true);

    const occludedScene = {
      ...PASS_SCENE,
      instances: [
        ...PASS_SCENE.instances,
        { id: "wall", form: "box", size: [6, 4, 0.5], position: [0, 1.5, 4.5] },
      ],
    };
    const occluded = await client.measureModules(sceneFile(dir, occludedScene));
    assert.equal(occluded.measurement.passed, false, "exit 2 returns the measured report");
    assert.equal(occluded.measurement.visible_px, 0);
    assert.equal(occluded.measurement.occluded_by, "wall");

    const invalidScene = {
      ...PASS_SCENE,
      instances: [
        ...PASS_SCENE.instances,
        { id: "flat", form: "box", size: [4, 0, 2], position: [0, 0, 0] },
      ],
    };
    await assert.rejects(client.measureModules(sceneFile(dir, invalidScene)), (error) => {
      assert.ok(error instanceof SaiakeraInputError);
      assert.equal(error.code, "invalid_dimension");
      return true;
    });

    const seeded = await client.measureModules(sceneFile(dir, PASS_SCENE), {
      seed: 9007199254740993n,
    });
    assert.equal(reportSeed(seeded), 9007199254740993n, "u64 seed survives the boundary digit for digit");
    assert.equal(seeded.appearance.semilla, "9007199254740993");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("clean consumer in a temporary directory installs and runs offline (AC1)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const npm = spawnSync("npm", ["--version"], { encoding: "utf8" });
  if (npm.status !== 0) {
    t.skip("npm not available for the clean-consumer install");
    return;
  }
  const dir = tempDir("saiakera-sdk-consumer-");
  try {
    execFileSync(
      "npm",
      ["install", "--ignore-scripts", "--no-audit", "--no-fund", PACKAGE_ROOT],
      { cwd: dir, encoding: "utf8", stdio: "pipe" },
    );
    const consumer = join(dir, "consumer.mjs");
    writeFileSync(
      consumer,
      [
        'import { createSaiakeraClient, montageFrame } from "@saiakera/sdk";',
        `const sai = createSaiakeraClient({ binaryPath: ${JSON.stringify(BINARY)}, filmPath: ${JSON.stringify(join(PACKAGE_ROOT, "examples", "reference-film.json"))} });`,
        'const card = await sai.describe("clock-range");',
        "const range = await sai.clockRange({ start: montageFrame(41), end: montageFrame(56) });",
        'console.log(JSON.stringify({ inputs: card.inputs.map((i) => i.name), worlds: range.rows.map((r) => Number(r.world)) }));',
      ].join("\n"),
    );
    const out = execFileSync("node", [consumer], { cwd: dir, encoding: "utf8" });
    const summary = JSON.parse(out.trim());
    assert.deepEqual(summary.inputs, ["start", "end", "base_revision"]);
    assert.deepEqual(summary.worlds, [41, ...Array(13).fill(42), 43]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("injected transport: unstructured failure is a transport error (AC3)", async () => {
  const garbage = {
    async run() {
      return { exitCode: 3, stdout: "", stderr: "boom without json" };
    },
  };
  const client = createSaiakeraClient({ transport: garbage });
  await assert.rejects(client.capabilities(), (error) => {
    assert.ok(error instanceof SaiakeraTransportError);
    return true;
  });
});

function clockRangeDescriptor() {
  return {
    schema: "saiakera.discovery.describe.v1",
    name: "clock-range",
    aliases: ["saiakera_read_clock_range"],
    summary: "Read a bounded montage range",
    scope: "Film document",
    surface: "mcp",
    available: true,
    callable: true,
    revision: "test-build-revision",
    cache_key: "test-cache-key",
    inputs: [
      { name: "start", type: "integer", required: true, unit: "frame" },
      { name: "end", type: "integer", required: true, unit: "frame" },
      { name: "base_revision", type: "string", required: true },
    ],
    outputs: [],
    effects: "read-only; draws nothing",
    errors: ["invalid_arguments", "stale_revision"],
    limits: {},
    example: "saiakera_read_clock_range {}",
  };
}

test("direct() plans with zero host calls and preserves the source on edit (AC7)", async () => {
  const runs = [];
  const transport = {
    async run(request) {
      runs.push(request.args);
      return { exitCode: 0, stdout: JSON.stringify(clockRangeDescriptor()), stderr: "" };
    },
  };
  const client = createSaiakeraClient({ transport, filmPath: "film.json" });
  const descriptor = await client.descriptor("clock-range");
  assert.equal(runs.length, 1, "loading the descriptor is the only host call");

  const plan = await client.direct(
    {
      operation: "clock-range",
      start: montageFrame(41),
      end: montageFrame(56),
      effectiveRevision: effectiveRevision("a".repeat(64)),
    },
    descriptor,
  );
  assert.equal(runs.length, 1, "planning starts zero host calls");
  assert.equal(plan.operation, "clock-range");
  assert.equal(plan.recipeVersion, "test-build-revision");
  assert.equal(plan.descriptorCacheKey, "test-cache-key");
  assert.equal(plan.args.start, 41);
  assert.equal(plan.args.base_revision, "a".repeat(64));
  assert.equal(plan.provenance.start.source, "intent");
  assert.ok(Object.isFrozen(plan), "plan is immutable");
  assert.ok(Object.isFrozen(plan.args), "plan args are immutable");
  assert.throws(() => {
    plan.args.end = 60;
  }, TypeError);

  const derived = plan.withArgs({ end: 60 });
  assert.equal(runs.length, 1, "deriving a plan stays local");
  assert.equal(derived.args.end, 60);
  assert.equal(plan.args.end, 56, "the source plan is preserved");
  assert.notEqual(derived, plan);
});

test("direct() fails before evaluation on misspellings and missing inputs (AC7/AC8)", async () => {
  const client = createSaiakeraClient({
    transport: {
      async run() {
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const descriptor = clockRangeDescriptor();
  const plan = await client.direct(
    {
      operation: "clock-range",
      start: montageFrame(41),
      end: montageFrame(56),
      effectiveRevision: effectiveRevision("a".repeat(64)),
    },
    descriptor,
  );
  assert.throws(() => plan.withArgs({ bogusField: 1 }), (error) => {
    assert.ok(error instanceof SaiakeraPlanError);
    assert.match(error.message, /unknown field "bogusField"/);
    assert.match(error.message, /start/);
    return true;
  });
  // Missing the descriptor-required effective revision.
  await assert.rejects(
    client.direct({ operation: "clock-range", start: montageFrame(41), end: montageFrame(56) }, descriptor),
    (error) => {
      assert.ok(error instanceof SaiakeraPlanError);
      assert.match(error.message, /requires "base_revision"/);
      return true;
    },
  );
  // Descriptor for another operation cannot drive this intent.
  await assert.rejects(
    client.direct(
      {
        operation: "clock-range",
        start: montageFrame(41),
        end: montageFrame(56),
        effectiveRevision: effectiveRevision("a".repeat(64)),
      },
      { ...descriptor, name: "rehearsal" },
    ),
    /descriptor is for "rehearsal"/,
  );
});

test("film().scene() compiles to the same root, preserves source, fails coherently (AC8)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request.args);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const base = client.film({ filmId: filmId("walk-two-shot"), fps: 30 });
  const one = base.scene({
    shotId: shotId("A"),
    start: montageFrame(0),
    end: montageFrame(36),
    durationFrames: 36,
    worldOrigin: worldFrame(0),
    cameraEndCm: 0,
  });
  const two = one.scene({
    shotId: shotId("B"),
    start: montageFrame(36),
    end: montageFrame(60),
    worldOrigin: worldFrame(36),
    cameraEndCm: 400,
  });
  assert.equal(base.scenes.length, 0, "source builder preserved");
  assert.equal(one.scenes.length, 1, "intermediate builder preserved");
  assert.equal(two.scenes.length, 2);
  assert.equal(runs.length, 0, "composition is pure local planning");

  const plan = two.plan();
  assert.equal(plan.root.kind, "film");
  assert.equal(plan.operation, "film");
  assert.ok(Object.isFrozen(plan.root));
  const document = two.toFilmDocument();
  assert.equal(document.film, "walk-two-shot");
  assert.equal(document.fps, 30);
  assert.equal(document.shots.length, 2);
  assert.deepEqual(document.shots[1], {
    id: "B",
    start: 36,
    end: 60,
    world_origin: 36,
    camera_end_cm: 400,
  });

  // Conflicting duration and frame count fail before evaluation.
  assert.throws(
    () =>
      base.scene({
        shotId: shotId("X"),
        start: montageFrame(0),
        end: montageFrame(10),
        durationFrames: 99,
        worldOrigin: worldFrame(0),
        cameraEndCm: 0,
      }),
    (error) => {
      assert.ok(error instanceof SaiakeraPlanError);
      assert.match(error.message, /conflicting duration and frame count/);
      return true;
    },
  );
  // Misspelled scene field and duplicate shot fail locally too.
  assert.throws(
    () =>
      base.scene({
        shotId: shotId("X"),
        start: montageFrame(0),
        end: montageFrame(10),
        worldOrogin: worldFrame(0),
        cameraEndCm: 0,
      }),
    /unknown scene field "worldOrogin"/,
  );
  assert.throws(() => two.scene({
    shotId: shotId("B"),
    start: montageFrame(60),
    end: montageFrame(61),
    worldOrigin: worldFrame(60),
    cameraEndCm: 0,
  }), /duplicate shot "B"/);
  assert.equal(runs.length, 0, "authoring failures never reach the host");
});

// SAI-170: named look on the film builder. `.look("wet-night")`
// is an immutable named edit alongside the existing dusk case:
// it returns a new builder, preserves the source and the
// prepared scenes, and plans pure-locally (zero host calls).
// Unknown looks fail before evaluation, listing the permitted
// choices; Rust resolves the shared descriptor at submission.
test("film().look() carries an immutable named look, preserves source (SAI-170)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request.args);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const base = client.film({ filmId: filmId("station-look") }).scene({
    shotId: shotId("A"),
    start: montageFrame(0),
    end: montageFrame(36),
    worldOrigin: worldFrame(0),
    cameraEndCm: 0,
  });
  const wet = base.look("wet-night");
  assert.equal(base.lookName, null, "source builder preserved without a look");
  assert.equal(wet.lookName, "wet-night");
  assert.equal(wet.scenes.length, 1, "prepared scenes carried unchanged");
  assert.deepEqual(sdk.LOOK_NAMES, ["dusk", "wet-night"]);

  const plan = wet.plan();
  assert.equal(plan.root.look, "wet-night");
  assert.equal(plan.args["look"], "wet-night");
  assert.deepEqual(plan.provenance["look"], { source: "intent" });
  assert.ok(Object.isFrozen(plan.root));
  assert.equal(runs.length, 0, "look planning is pure local composition");

  // The default builder plans no look at all.
  assert.equal(base.plan().root.look, undefined);
  assert.equal("look" in base.plan().args, false);

  // Unknown look names fail before evaluation, with the
  // permitted choices offered at the source.
  assert.throws(
    () => base.look("neon"),
    (error) => {
      assert.ok(error instanceof SaiakeraPlanError);
      assert.match(error.message, /unknown look "neon"; permitted choices: dusk, wet-night/);
      return true;
    },
  );
  assert.equal(runs.length, 0, "look failures never reach the host");
});

test("submitPlan runs clock-range through Rust and compiles film plans (AC7/AC8)", async () => {
  const runs = [];
  const transport = {
    async run(request) {
      runs.push(request.args);
      return {
        exitCode: 0,
        stdout: JSON.stringify({
          schema: "saiakera.film.clock-range.v1",
          film: "walk-two-shot",
          revision: "a".repeat(64),
          selected_take_id: null,
          start: 41,
          end: 56,
          rows: [{ montage: 41, shot: "B", local: 5, world: 41 }],
          pauses: [],
        }),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport, filmPath: "film.json" });
  const plan = await client.direct(
    {
      operation: "clock-range",
      start: montageFrame(41),
      end: montageFrame(56),
      effectiveRevision: effectiveRevision("a".repeat(64)),
    },
    clockRangeDescriptor(),
  );
  const submitted = await client.submitPlan(plan);
  assert.equal(runs.length, 1, "submission is exactly one host call");
  assert.deepEqual(runs[0], ["clock-range", "film.json", "41", "56"]);
  assert.equal(Number(submitted.rows[0].world), 41);

  const filmPlan = client
    .film({ filmId: filmId("walk-two-shot") })
    .scene({
      shotId: shotId("A"),
      start: montageFrame(0),
      end: montageFrame(36),
      worldOrigin: worldFrame(0),
      cameraEndCm: 0,
    })
    .plan();
  const document = await client.submitPlan(filmPlan);
  assert.equal(document.film, "walk-two-shot");
  assert.equal(runs.length, 1, "film submission compiles locally; Rust validates on read");
});

test("real binary: descriptor -> direct -> submit reads the reference range (AC7)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const filmPath = join(PACKAGE_ROOT, "examples", "reference-film.json");
  const client = createSaiakeraClient({ binaryPath: BINARY, filmPath });
  const inspected = await client.clockRange({ start: montageFrame(41), end: montageFrame(56) });
  const descriptor = await client.descriptor("clock-range");
  const plan = await client.direct(
    {
      operation: "clock-range",
      start: montageFrame(41),
      end: montageFrame(56),
      effectiveRevision: inspected.effectiveRevision,
    },
    descriptor,
  );
  assert.equal(plan.recipeVersion, descriptor.revision);
  const submitted = await client.submitPlan(plan);
  assert.deepEqual(
    submitted.rows.map((row) => Number(row.world)),
    [41, ...Array(13).fill(42), 43],
  );
});

test("inspect: explanation distinguishes measured, skipped and unsupported (SAI-162)", () => {
  const broken = {
    part_id: "crate",
    mesh_id: "abc",
    source: "box",
    expectation: "closed_solid",
    units: "m",
    local_bounds: { min: [-1, -1, -1], max: [1, 1, 1], size: [2, 2, 2] },
    local_bounds_coverage: { kind: "measured", reason: null },
    world_bounds: { min: [-1, -1, -1], max: [1, 1, 1], size: [2, 2, 2] },
    world_bounds_coverage: { kind: "measured", reason: null },
    vertex_count: 24,
    triangle_count: 11,
    open_edges: 3,
    non_manifold_edges: 0,
    inconsistent_winding_edges: 0,
    degenerate_triangles: 0,
    connected_components: 1,
    component_triangles: [11],
    topology_coverage: { kind: "measured", reason: null },
    volume_m3: null,
    volume_unit: "m3",
    volume_coverage: { kind: "skipped", reason: "volume_preconditions_failed:open_edges=3" },
    admissible: false,
    findings: [
      {
        code: "open_edge",
        message: "3 open edge(s) in a declared closed solid",
        repair_hint: "add the missing triangles along the example edge or declare an open surface",
        example_edge: { a: [-1, -1, -1], b: [1, -1, -1], triangles: [10] },
        triangle: null,
      },
    ],
    example_open_edge: { a: [-1, -1, -1], b: [1, -1, -1], triangles: [10] },
    detail_ref: "inspect:crate:abc",
  };
  const lines = sdk.explainPartInspection(broken);
  const text = lines.join("\n");
  assert.match(text, /NOT admissible/);
  assert.match(text, /volume: unavailable \(skipped: volume_preconditions_failed:open_edges=3\)/);
  assert.doesNotMatch(text, /volume: 0 /);
  assert.match(text, /open_edge: .*repair: add the missing triangles/);
  assert.match(text, /detail=inspect:crate:abc/);
});

// ---------------------------------------------------------------------
// SAI-150: the orrery preset. `sai.direct({ scene: "orrery",
// seed: 7n })` and the explicit recipe form derive from one
// descriptor and must expand to the same immutable plan (AC8),
// with resolved defaults and source paths (AC5), permitted
// choices on unknown terms and unit/finiteness/range rejection
// at planning time (AC4), and local edits that stay local (AC3).

test("orrery: direct() equals the explicit recipe form from one descriptor (AC8)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request.args);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });

  const direct = await client.direct({ scene: "orrery", seed: 7n });
  const explicit = client
    .recipe("orrery", { seed: 7n })
    .hold({ from: local(24), until: local(60) })
    .camera("orbit-rise")
    .plan();
  assert.deepEqual(direct, explicit);

  const defaultsOnly = client.recipe("orrery", { seed: 7n }).plan();
  assert.deepEqual(direct, defaultsOnly, "descriptor defaults are the explicit form's base");

  assert.equal(runs.length, 0, "planning the orrery preset starts zero host calls");
  assert.equal(direct.kind, "orrery");
  assert.equal(direct.version, 1);
  assert.equal(direct.recipe, "orrery");
  assert.equal(direct.root, "orrery");
  assert.equal(direct.subject, "sol");
  assert.equal(direct.seed, "7");
  assert.equal(direct.anchor, "sun");
  assert.equal(direct.camera, "orbit-rise");
  assert.deepEqual(direct.freeze, { from: 24, until: 60 });
  assert.deepEqual(direct.goals, ["show-transit", "clear-subject"]);
  assert.equal(direct.parameters.length, 24);
  assert.ok(Object.isFrozen(direct), "plan is immutable");
  assert.ok(Object.isFrozen(direct.parameters), "parameters are immutable");
  assert.throws(() => {
    direct.seed = "8";
  }, TypeError);
});

test("orrery: descriptor mirror equals the Rust-generated fixture (AC8)", () => {
  const fixturePath = join(
    PACKAGE_ROOT,
    "..",
    "..",
    "tests",
    "fixtures",
    "sai150",
    "orrery-descriptor.json",
  );
  assert.ok(existsSync(fixturePath), `fixture must exist at ${fixturePath}`);
  const fixture = JSON.parse(readFileSync(fixturePath, "utf8"));
  assert.deepEqual(JSON.parse(JSON.stringify(sdk.ORRERY_DESCRIPTOR)), fixture);
});

test("orrery: immutable builders, one subject, reported provenance (AC5)", () => {
  const client = createSaiakeraClient({
    transport: {
      async run() {
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const base = client.recipe("orrery", { seed: 7n });
  const first = base
    .hold({ from: local(24), until: local(60) })
    .camera("orbit-rise")
    .placeOn("sun")
    .material("steel")
    .param("jade_distance", { value: 1.6, unit: "meter" })
    .plan();
  // Reordering the local helper calls cannot change the
  // exported subject — or any other field of the plan.
  const second = client
    .recipe("orrery", { seed: 7n })
    .param("jade_distance", { value: 1.6, unit: "meter" })
    .material("steel")
    .placeOn("sun")
    .camera("orbit-rise")
    .hold({ from: local(24), until: local(60) })
    .plan();
  assert.deepEqual(first, second);
  assert.equal(first.subject, "sol");
  assert.equal(first.style, "steel");
  assert.equal(first.anchor, "sun");

  // Deriving preserved the source builder and plan.
  const untouched = base.plan();
  assert.equal(untouched.style, "default");
  assert.equal(
    untouched.parameters.find((entry) => entry.name === "jade_distance").value,
    sdk.ORRERY_DESCRIPTOR.parameters.find((param) => param.name === "jade_distance").default,
  );

  const jade = first.parameters.find((entry) => entry.name === "jade_distance");
  assert.equal(jade.value, 1.6);
  assert.equal(jade.unit, "meter");
  assert.equal(jade.provenance.source, "intent");
  assert.equal(jade.provenance.sourcePath, "intent.parameters.jade_distance");
  const marfil = first.parameters.find((entry) => entry.name === "marfil_distance");
  assert.equal(marfil.provenance.source, "descriptor-default");
  assert.equal(marfil.provenance.sourcePath, "orrery.descriptor.parameters.marfil_distance");
  const style = first.parameters.find((entry) => entry.name === "style");
  assert.equal(style.value, "steel");
  assert.equal(style.provenance.source, "intent");
  assert.equal(style.provenance.sourcePath, "intent.material");
});

test("orrery: unknown terms offer permitted choices; bad values fail first (AC4)", async () => {
  const client = createSaiakeraClient({
    transport: {
      async run() {
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const planError = (pattern) => (error) => {
    assert.ok(error instanceof SaiakeraPlanError, String(error));
    assert.match(error.message, pattern);
    return true;
  };
  assert.throws(() => client.recipe("rooftop", { seed: 7n }), planError(/unknown recipe "rooftop"; permitted choices: orrery, evade-and-fall/));
  assert.throws(() => client.recipe("orrery", { seed: 7n }).camera("bullet-time"), planError(/unknown camera "bullet-time"; permitted choices: orbit-rise/));
  assert.throws(() => client.recipe("orrery", { seed: 7n }).placeOn("mast"), planError(/unknown anchor "mast"; permitted choices: sun, base/));
  assert.throws(() => client.recipe("orrery", { seed: 7n }).material("chrome"), planError(/unknown material\/style "chrome"; permitted choices: default, steel, painted-metal/));
  assert.throws(
    () => client.recipe("orrery", { seed: 7n }).param("jade_orbit", { value: 1, unit: "meter" }),
    planError(/unknown orrery parameter "jade_orbit"; permitted choices: .*jade_distance/),
  );
  assert.throws(
    () => client.recipe("orrery", { seed: 7n }).param("jade_distance", { value: 1.26, unit: "radian" }),
    planError(/parameter "jade_distance" expects unit "meter", not "radian"/),
  );
  assert.throws(
    () => client.recipe("orrery", { seed: 7n }).param("jade_distance", { value: Number.NaN, unit: "meter" }),
    planError(/parameter "jade_distance" must be a finite meter value/),
  );
  assert.throws(
    () => client.recipe("orrery", { seed: 7n }).param("jade_distance", { value: 42, unit: "meter" }),
    planError(/parameter "jade_distance" must be between 0\.01 and 8 meter/),
  );
  assert.throws(
    () => client.recipe("orrery", { seed: 7n }).hold({ from: local(60), until: local(24) }),
    planError(/freeze \[60, 24\) must be a non-empty segment/),
  );
  assert.throws(
    () => client.recipe("orrery", { seed: 7n }).hold({ from: local(24), until: local(85) }),
    planError(/freeze \[24, 85\) must be a non-empty segment/),
  );
});

test("orrery: a local parameter edit leaves unrelated entries unchanged (AC3)", async () => {
  const client = createSaiakeraClient({
    transport: {
      async run() {
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const before = await client.direct({ scene: "orrery", seed: 7n });
  const edited = await client.direct({
    scene: "orrery",
    seed: 7n,
    parameters: { jade_distance: { value: 1.6, unit: "meter" } },
  });
  assert.equal(edited.seed, before.seed);
  assert.deepEqual(edited.freeze, before.freeze);
  for (const [index, entry] of before.parameters.entries()) {
    if (entry.name === "jade_distance") {
      assert.equal(edited.parameters[index].value, 1.6);
      assert.notDeepEqual(edited.parameters[index], entry);
    } else {
      assert.deepEqual(edited.parameters[index], entry, `${entry.name} unchanged`);
    }
  }
});

// SAI-159: matching submit/status/cancel actions over the CLI
// transport. The injected wire below uses the published
// cantidad/unidad amount spelling; Rust stays authoritative
// for every code (conflict, permission).
const JOB_WIRE = {
  schema: "saiakera.jobs-report.v1",
  job_id: "job-0123456789abcdef0123456789abcdef",
  base_id: "job-0123456789abcdef0123456789abcdef",
  state: "complete",
  generation: 1,
  project_id: "project-test",
  owner: "alice",
  idempotency_key: "sdk-k1",
  base_revision: "revision-puerto-v1",
  backend: "fake-render-v1",
  input: { frame: 72, count: 960, fps: 24, end_cm: 550 },
  input_digest: "d".repeat(64),
  quota: { cantidad: 120, unidad: "frames" },
  expires_on: "2026-12-31",
  artifact: {
    job_id: "job-0123456789abcdef0123456789abcdef",
    base_id: "job-0123456789abcdef0123456789abcdef",
    project_id: "project-test",
    path: "artifacts/job-0123456789abcdef0123456789abcdef.bin",
    blake3_hex: "e".repeat(64),
    size_bytes: 8192,
    generation: 1,
    expires_on: "2026-12-31",
  },
  history: [{ kind: "submitted", date: "2026-12-21", principal: "alice" }],
};

test("injected transport: job submit/status/cancel map one run each (SAI-159)", async () => {
  const runs = [];
  const transport = {
    async run(request) {
      runs.push(request.args);
      if (request.args[1] === "submit") {
        return {
          exitCode: 0,
          stdout: JSON.stringify({ job: JOB_WIRE, created: true, rendered: true, receipt: { job_id: JOB_WIRE.job_id, base_id: JOB_WIRE.base_id, project_id: "project-test", blake3_hex: "e".repeat(64), size_bytes: 8192, generation: 1 }, handle: JOB_WIRE.artifact }),
          stderr: "",
        };
      }
      if (request.args[1] === "status") {
        return { exitCode: 0, stdout: JSON.stringify(JOB_WIRE), stderr: "" };
      }
      return {
        exitCode: 0,
        stdout: JSON.stringify({ job: JOB_WIRE, applied: false }),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport, jobsDir: "jobs-dir" });
  const submission = {
    idempotencyKey: "sdk-k1",
    baseRevision: "revision-puerto-v1",
    backend: "fake-render-v1",
    input: { frame: 72, count: 960, fps: 24, endCm: 550 },
    quota: { amount: 120, unit: "frames" },
    expiresOn: "2026-12-31",
  };
  const submitted = await client.submitJob(submission, { run: true, client: "alice", date: "2026-12-21" });
  assert.equal(runs.length, 1, "one domain call is one transport run");
  assert.deepEqual(runs[0].slice(0, 3), ["job", "submit", "jobs-dir"]);
  assert.ok(runs[0].includes("--run"));
  assert.ok(runs[0].includes("--quota=120:frames"));
  assert.equal(submitted.job.state, "complete");
  assert.equal(submitted.job.quota.amount, 120);
  assert.equal(submitted.job.quota.unit, "frames");
  assert.equal(submitted.handle.blake3Hex, "e".repeat(64));
  assert.equal(submitted.receipt.generation, 1);
  const status = await client.jobStatus(submitted.job.jobId, { client: "alice" });
  assert.equal(status.jobId, submitted.job.jobId);
  assert.equal(status.input.endCm, 550);
  const cancelled = await client.cancelJob(submitted.job.jobId, "too_late", { client: "alice", date: "2026-12-21" });
  assert.equal(cancelled.applied, false, "a completed job releases nothing");
  assert.equal(cancelled.job.state, "complete");
  assert.equal(runs.length, 3);
});

test("injected transport: a stuck owner or changed key keeps Rust's code (SAI-159)", async () => {
  const transport = {
    async run() {
      return {
        exitCode: 1,
        stdout: "",
        stderr: JSON.stringify({
          error: { code: "idempotency_conflict", message: "reused with a different intention", path: "intencion.idempotency_key" },
        }),
      };
    },
  };
  const client = createSaiakeraClient({ transport, jobsDir: "jobs-dir" });
  await assert.rejects(
    client.submitJob(
      {
        idempotencyKey: "sdk-k1",
        baseRevision: "revision-puerto-v1",
        backend: "fake-render-v1",
        input: { frame: 72, count: 960, fps: 24, endCm: 500 },
        quota: { amount: 120, unit: "frames" },
        expiresOn: "2026-12-31",
      },
      { client: "alice" },
    ),
    (error) => error instanceof SaiakeraInputError && error.code === "idempotency_conflict",
  );
});

test("real binary: local job submit, status and safe cancel (SAI-159)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const dir = tempDir("saiakera-sdk-jobs-");
  try {
    const jobsDir = join(dir, "jobs");
    const client = createSaiakeraClient({ binaryPath: BINARY, jobsDir });
    const submission = {
      idempotencyKey: "sdk-real-1",
      baseRevision: "revision-puerto-v1",
      backend: "fake-render-v1",
      input: { frame: 72, count: 960, fps: 24, endCm: 550 },
      quota: { amount: 120, unit: "frames" },
      expiresOn: "2026-12-31",
    };
    const options = { client: "alice", date: "2026-12-21", cap: { amount: 1000, unit: "frames" } };
    const submitted = await client.submitJob(submission, { ...options, run: true });
    assert.equal(submitted.job.state, "complete");
    assert.equal(submitted.created, undefined, "a --run submit publishes evidence, not a bare reservation");
    assert.equal(submitted.handle.jobId, submitted.job.jobId);
    assert.equal(submitted.receipt.blake3Hex, submitted.handle.blake3Hex);
    // Replay over the same intention: same job, no duplicate.
    const replay = await client.submitJob(submission, { ...options, run: true });
    assert.equal(replay.job.jobId, submitted.job.jobId);
    assert.equal(replay.rendered, false, "the replay does not render again");
    // Changed input under the same key conflicts with Rust's code.
    await assert.rejects(
      client.submitJob(
        { ...submission, input: { ...submission.input, endCm: 500 } },
        { ...options, run: true },
      ),
      (error) => error instanceof SaiakeraInputError && error.code === "idempotency_conflict",
    );
    const status = await client.jobStatus(submitted.job.jobId, options);
    assert.equal(status.state, "complete");
    assert.equal(status.artifact.blake3Hex, submitted.handle.blake3Hex);
    await assert.rejects(
      client.jobStatus(submitted.job.jobId, { ...options, client: "mallory" }),
      (error) => error instanceof SaiakeraInputError && error.code === "permiso_denegado",
    );
    const cancelled = await client.cancelJob(submitted.job.jobId, "too_late", options);
    assert.equal(cancelled.applied, false);
    assert.equal(cancelled.job.state, "complete");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// SAI-151: bounded variant batches. Planning is pure (zero
// host calls); the planned wire document is what Rust's
// `evaluate_batch` consumes, and `parseBatchReport` types
// the summary Rust returns. Expected axis ids are the
// f32-bit identities Rust hardcodes independently.

test("batch: planBatch sends the base recipe once with explicit ids (AC1)", async () => {
  let runs = 0;
  const client = createSaiakeraClient({
    transport: {
      async run() {
        runs += 1;
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const planned = client.planBatch({
    recipeId: "crate-box",
    variants: [
      { id: "w-060", delta: { parameters: { width: sdk.paramLength(0.6) } } },
      { id: "w-061", delta: { parameters: { width: sdk.paramLength(0.61) } } },
    ],
  });
  assert.equal(runs, 0, "planning a batch starts zero host calls");
  assert.equal(planned.recipe_id, "crate-box");
  assert.deepEqual(planned.base, { parameters: {}, seed: 0 });
  assert.deepEqual(planned.variants[0], {
    id: "w-060",
    delta: { parameters: { width: { length: 0.6 } } },
  });
  assert.ok(Object.isFrozen(planned));
  assert.ok(Object.isFrozen(planned.variants));
});

test("batch: duplicate and invalid ids and over-cap lists fail at planning (AC2)", () => {
  assert.throws(
    () =>
      sdk.planBatch({
        recipeId: "crate-box",
        variants: [{ id: "same" }, { id: "same" }],
      }),
    /duplicate_variant_id/,
  );
  assert.throws(
    () =>
      sdk.planBatch({
        recipeId: "crate-box",
        variants: [{ id: "not an id!" }],
      }),
    /invalid_variant_id/,
  );
  assert.throws(
    () => sdk.planBatch({ recipeId: "crate-box", variants: [] }),
    /empty_batch/,
  );
  assert.throws(
    () =>
      sdk.planBatch({
        recipeId: "crate-box",
        variants: Array.from({ length: 257 }, (_, i) => ({ id: `v${i}` })),
      }),
    /batch_limit_exceeded/,
  );
});

test("batch: a 2 by 3 axes product yields six stable identities (AC5)", () => {
  const axes = [
    { parameter: "width", values: [sdk.paramLength(0.6), sdk.paramLength(0.8)] },
    {
      parameter: "height",
      values: [sdk.paramLength(0.4), sdk.paramLength(0.5), sdk.paramLength(0.6)],
    },
  ];
  const expanded = sdk.expandAxes(axes);
  assert.deepEqual(
    expanded.map((v) => v.id),
    [
      "width-m3f19999a_height-m3ecccccd",
      "width-m3f19999a_height-m3f000000",
      "width-m3f19999a_height-m3f19999a",
      "width-m3f4ccccd_height-m3ecccccd",
      "width-m3f4ccccd_height-m3f000000",
      "width-m3f4ccccd_height-m3f19999a",
    ],
  );
  assert.deepEqual(expanded[0].delta.parameters, {
    width: { length: 0.6 },
    height: { length: 0.4 },
  });
  const planned = sdk.batchFromAxes({ recipeId: "crate-box", axes });
  assert.equal(planned.recipe_id, "crate-box");
  assert.equal(planned.variants.length, 6);
  // 20 x 20 = 400 > 256: rejected from lengths, no partial list.
  assert.throws(
    () =>
      sdk.expandAxes([
        {
          parameter: "width",
          values: Array.from({ length: 20 }, (_, i) => sdk.paramLength(0.1 + i * 0.01)),
        },
        {
          parameter: "height",
          values: Array.from({ length: 20 }, (_, i) => sdk.paramLength(0.1 + i * 0.01)),
        },
      ]),
    /variant_product_overflow/,
  );
  assert.equal(sdk.axisValueTag(sdk.paramScalar(0.5)), "s3f000000");
  assert.equal(sdk.axisValueTag(sdk.paramCount(3)), "c3");
  assert.equal(sdk.axisValueTag(sdk.paramBool(true)), "b1");
  assert.equal(sdk.axisValueTag(sdk.paramChoice("steel")), "choice-steel");
});

test("batch: parseBatchReport types items and failures without rounding (AC3/AC4)", () => {
  const report = sdk.parseBatchReport({
    schema: "saiakera.procedural-batch.v1",
    recipe_id: "crate-box",
    recipe_revision: "abc",
    generator_version: 1,
    batch_revision: "def",
    complete: false,
    items: {
      "w-060": {
        id: "w-060",
        status: "ok",
        observation: {
          id: "w-060",
          fingerprint: "f".repeat(64),
          generator_version: 1,
          seed: 0,
          parameters: { width: { length: 0.6000000238418579 } },
          parts: [
            {
              id: "crate",
              actor: "crate-box",
              part: "crate",
              kind: "shape",
              descriptor: { box: { size: [0.6000000238418579, 0.5, 0.4] } },
              placement_linear: [
                [1, 0, 0],
                [0, 1, 0],
                [0, 0, 1],
              ],
              placement_translation: [0, 0.5, 0],
              vertices: 24,
              triangles: 12,
            },
          ],
          anchors: [],
          dependencies: [],
          vertices: 24,
          triangles: 12,
          resident_bytes: 1487,
          expansion_bytes: 2048,
          cache_hit: false,
          detail_handle: `sai-batch-detail/v1:w-060:${"f".repeat(64)}`,
        },
      },
      mid: {
        id: "mid",
        status: "error",
        error: {
          code: "invalid_parameter",
          message: "parameter `width` out of range",
          path: "variants.mid.parameters.width",
        },
      },
    },
    totals: {
      requested: 2,
      succeeded: 1,
      failed: 1,
      cache_hits: 0,
      visits: 1,
      resident_bytes: 1487,
      expansion_bytes: 2048,
      triangles: 12,
      vertices: 24,
    },
  });
  assert.equal(report.complete, false);
  assert.equal(report.recipeId, "crate-box");
  const ok = report.items["w-060"];
  assert.equal(ok.status, "ok");
  // Full precision survives the parse untouched.
  assert.equal(ok.observation.parameters.width.length, 0.6000000238418579);
  assert.equal(ok.observation.detailHandle.startsWith("sai-batch-detail/v1:w-060:"), true);
  assert.equal(ok.observation.parts[0].descriptor.box.size[0], 0.6000000238418579);
  const bad = report.items["mid"];
  assert.equal(bad.status, "error");
  assert.equal(bad.error.code, "invalid_parameter");
  assert.equal(bad.error.path, "variants.mid.parameters.width");
  assert.equal(report.totals.failed, 1);
  assert.throws(() => sdk.parseBatchReport({ schema: "nope" }), /not "saiakera\.procedural-batch\.v1"/);
});

// SAI-152: intent-aware camera comparison. Planning is pure
// (zero host calls); evaluation is exactly one transport run
// carrying the plan wire on stdin; `film.findBestTakes(n)`
// delegates once to `sai.compare` with the plan profile.
function cannedFact(id, yawDeg, overrides = {}) {
  return {
    status: "evaluated",
    id,
    yaw_deg: yawDeg,
    frames: [
      { montage: 0, world: 0, isolated_px: 6648, visible_px: 6648, occluded_px: 0, clipped: false },
      { montage: 19, world: 19, isolated_px: 6648, visible_px: 5580, occluded_px: 1068, clipped: false },
    ],
    bands: [],
    worst_frame: 19,
    worst_fraction: 0,
    occluded_frames: 0,
    measured_frames: 84,
    clipped_frames: [],
    occluders: {},
    satisfied_goals: [],
    eligible: true,
    ...overrides,
  };
}

function cannedCompareReport(overrides = {}) {
  return {
    schema: "saiakera.camera-compare.v1",
    status: "review",
    revision: "rev-152".padEnd(64, "0").slice(0, 64),
    subject: "sol",
    seed: 7,
    goals: ["show-transit", "clear-subject"],
    limit: 2,
    claim: "best_among_evaluated_candidates_only",
    picks: [
      {
        id: "yaw+0",
        yaw_deg: 0,
        goals: ["show-transit"],
        reasons: ["satisfies:show-transit", "rank:absolute_yaw_then_signed_yaw_then_id", "original_take"],
        worst_fraction: 1068 / 6648,
        worst_frame: 19,
        ref: "sai-compare-detail/v1:yaw+0:rev",
      },
      {
        id: "yaw+135",
        yaw_deg: 135,
        goals: ["clear-subject"],
        reasons: ["satisfies:clear-subject", "rank:absolute_yaw_then_signed_yaw_then_id"],
        worst_fraction: 0,
        worst_frame: 0,
        ref: "sai-compare-detail/v1:yaw+135:rev",
      },
    ],
    deferred_goals: [],
    candidates: {
      "yaw+0": cannedFact("yaw+0", 0, {
        bands: [{ start: 13, len: 11, peak_fraction: 1068 / 6648, peak_frame: 19 }],
        worst_fraction: 1068 / 6648,
        occluded_frames: 11,
        occluders: { jade: 1068 },
        satisfied_goals: ["show-transit"],
      }),
      "yaw+135": cannedFact("yaw+135", 135, {
        worst_fraction: 0,
        satisfied_goals: ["clear-subject"],
      }),
    },
    rejected: [],
    gaps: [],
    totals: {
      candidates_requested: 17,
      candidates_evaluated: 17,
      candidates_failed: 0,
      frames_per_candidate: 84,
      view_checks: 1428,
      world_instants_resolved: 48,
      preparations: 1,
    },
    ...overrides,
  };
}

test("compare: planCompare is pure and carries the plan once (AC1/AC7)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const wire = sdk.planCompare(film);
  assert.equal(runs.length, 0, "planning a compare starts zero host calls");
  assert.deepEqual(wire.goals, ["show-transit", "clear-subject"]);
  assert.equal(wire.limit, 2);
  assert.equal(wire.images, 0);
  assert.equal(wire.orrery_plan.seed, "7");
  assert.equal(wire.orrery_plan.subject, "sol");
  assert.equal(wire.orrery_plan.parameters.length, 24);
  assert.ok(
    wire.orrery_plan.parameters.every((param) => !("provenance" in param)),
    "wire parameters carry no provenance",
  );
  const ids = sdk.expandYawAxis(wire.yaw_axis);
  assert.equal(ids.length, 17, "12 coarse + 5 refinement views");
  assert.equal(ids[0], "yaw-150");
  assert.equal(ids[5], "yaw+0");
  assert.equal(ids[14], "yaw+135");
  assert.equal(ids[16], "yaw+145");
});

test("compare: limit, image, goal and axis policies fail at planning, before work (AC5)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  assert.throws(() => sdk.planCompare(film, { limit: 0 }), /invalid_limit/);
  assert.throws(() => sdk.planCompare(film, { limit: 3 }), /invalid_limit/);
  assert.throws(() => sdk.planCompare(film, { images: 1 }), /images_not_supported/);
  assert.throws(() => sdk.planCompare(film, { goals: ["fly-away"] }), /invalid_goals/);
  assert.throws(
    () => sdk.planCompare(film, { goals: ["clear-subject", "clear-subject"] }),
    /invalid_goals/,
  );
  assert.throws(
    () => sdk.planCompare(film, { yawAxis: { first_deg: 0, last_deg: 90, step_deg: 0 } }),
    /invalid_yaw_axis/,
  );
  await assert.rejects(client.compare(film, { limit: 0 }), /invalid_limit/);
  assert.equal(runs.length, 0, "out-of-policy limits never reach the host");
});

test("compare: one transport run carries the wire and types the picks (AC1/AC3)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: JSON.stringify(cannedCompareReport()), stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const report = await client.compare(film);
  assert.equal(runs.length, 1, "one domain call is one transport run");
  assert.deepEqual(runs[0].args, ["compare", "-"]);
  const wire = JSON.parse(runs[0].stdin);
  assert.equal(wire.orrery_plan.recipe, "orrery");
  assert.equal(wire.yaw_axis.first_deg, -150);
  assert.equal(wire.yaw_axis.refine.step_deg, 5);
  assert.equal(report.status, "review");
  assert.equal(report.seed, 7n, "the exact seed survives the parse");
  assert.equal(report.picks[0].id, "yaw+0");
  assert.deepEqual(report.picks[0].goals, ["show-transit"]);
  assert.equal(report.picks[0].worstFrame, 19);
  assert.equal(report.picks[0].worstFraction, 1068 / 6648, "full precision, unrounded");
  assert.equal(report.picks[1].id, "yaw+135");
  assert.equal(report.totals.viewChecks, 1428);
  assert.equal(report.totals.worldInstantsResolved, 48);
  assert.equal(report.candidates["yaw+0"].status, "evaluated");
  assert.equal(report.candidates["yaw+0"].fact.bands[0].peakFrame, 19);
});

test("compare: findBestTakes delegates once and matches the explicit call (AC5/AC7)", async () => {
  const runs = [];
  const transport = {
    async run(request) {
      runs.push(request);
      const wire = JSON.parse(request.stdin);
      const report = cannedCompareReport({
        limit: wire.limit,
        picks: wire.limit === 1 ? cannedCompareReport().picks.slice(0, 1) : cannedCompareReport().picks,
        deferred_goals: wire.limit === 1 ? ["clear-subject"] : [],
      });
      return { exitCode: 0, stdout: JSON.stringify(report), stderr: "" };
    },
  };
  const client = createSaiakeraClient({ transport });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  assert.equal(typeof film.findBestTakes, "function", "the facade rides on the plan");
  assert.ok(!Object.keys(film).includes("findBestTakes"), "plan data stays enumerable-clean");

  const viaFacade = await film.findBestTakes(2);
  assert.equal(runs.length, 1, "the facade delegates exactly once");
  const explicit = await client.compare(film, { limit: 2 });
  assert.equal(runs.length, 2);
  assert.deepEqual(viaFacade, explicit);

  const one = await film.findBestTakes(1);
  assert.equal(one.picks.length, 1);
  assert.deepEqual(one.deferredGoals, ["clear-subject"], "limit one discloses the deferred goal");
  const explicitOne = await client.compare(film, { limit: 1 });
  assert.deepEqual(one, explicitOne);

  const before = runs.length;
  await assert.rejects(film.findBestTakes(0), /invalid_limit/);
  assert.equal(runs.length, before, "limit zero is refused before work");
});

test("compare: typed engine errors stay distinct; incomplete parses as a value (AC6)", async () => {
  const runs = [];
  const failing = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return {
          exitCode: 1,
          stdout: "",
          stderr: JSON.stringify({
            error: { code: "stale_revision", message: "moved on", path: "expected_revision" },
          }),
        };
      },
    },
  });
  const film = await failing.direct({ scene: "orrery", seed: 7n });
  await assert.rejects(failing.compare(film), (error) => {
    assert.ok(error instanceof SaiakeraInputError);
    assert.equal(error.code, "stale_revision");
    return true;
  });
  assert.equal(runs.length, 1);

  const incomplete = sdk.parseCompareReport(
    cannedCompareReport({
      status: "incomplete",
      picks: [],
      deferred_goals: ["show-transit", "clear-subject"],
      gaps: [
        {
          code: "subject_not_measured",
          candidate_id: "yaw+0",
          frames: [0, 1],
          message: "no subject pixel",
          next_step: "re-run framed",
        },
      ],
    }),
  );
  assert.equal(incomplete.status, "incomplete");
  assert.equal(incomplete.picks.length, 0, "incomplete certifies zero picks");
  assert.equal(incomplete.gaps[0].code, "subject_not_measured");

  const noMatch = sdk.parseCompareReport(
    cannedCompareReport({ status: "no_match", picks: [] }),
  );
  assert.equal(noMatch.status, "no_match", "complete with zero picks is a value");
  assert.throws(() => sdk.parseCompareReport({ schema: "nope" }), /not "saiakera\.camera-compare\.v1"/);
});

test("real binary: compare over stdin returns the reference picks (AC1/AC2)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const client = createSaiakeraClient({ binaryPath: BINARY });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const report = await client.compare(film, {
    yawAxis: { first_deg: 0, last_deg: 135, step_deg: 135 },
    limit: 2,
  });
  assert.equal(report.status, "review");
  assert.equal(report.totals.viewChecks, 168);
  assert.equal(report.totals.worldInstantsResolved, 48);
  assert.equal(report.picks[0].id, "yaw+0");
  assert.equal(report.picks[0].worstFrame, 19);
  assert.equal(report.picks[1].id, "yaw+135");
  const zero = report.candidates["yaw+0"].fact;
  assert.equal(zero.occludedFrames, 11);
  assert.equal(zero.frames[19].isolatedPx, 6648);
  assert.equal(zero.frames[19].occludedPx, 1068);
});

// SAI-153: decisive-review selection. Planning is pure
// (zero host calls); evaluation is exactly one transport
// run carrying the plan wire on stdin; `sai.inspect(ref)`
// resolves a still handle against the retained report.
const REVIEW_REVISION = "rev153".padEnd(64, "0").slice(0, 64);
function cannedReviewReport(overrides = {}) {
  const montages = [0, 13, 19, 23, 24, 42, 60, 83];
  const reasons = [
    "shot-start",
    "occlusion-onset",
    "occlusion-peak",
    "pre-hold",
    "hold-start",
    "hold-mid",
    "hold-end",
    "shot-end",
  ];
  const worldOf = (montage) => (montage < 24 ? montage : montage < 60 ? 24 : montage - 36);
  return {
    schema: "saiakera.review.v1",
    revision: REVIEW_REVISION,
    subject: "sol",
    seed: 7,
    mode: "default_selection",
    look: "neutral",
    coverage: {
      kind: "review_selection",
      covers_all_frames: false,
      complete_interval_check: false,
      checked_frames: 84,
      total_frames: 84,
    },
    events: montages.map((montage, index) => ({
      event_id: `uno:${reasons[index]}`,
      shot: "uno",
      subject: "sol",
      shot_range: [0, 84],
      montage,
      local: montage,
      world: worldOf(montage),
      reason: reasons[index],
      evidence_ref: `sai-review-evidence/v1:uno:${reasons[index]}:${REVIEW_REVISION}`,
      pose_digest: `pose-${worldOf(montage)}`,
    })),
    stills: montages.map((montage) => ({
      ref: `sai-review-still/v1:${montage}:${REVIEW_REVISION}`,
      montage,
      shot: "uno",
      local: montage,
      world: worldOf(montage),
      encoded: false,
      payload_digest: null,
      encoded_bytes: 0,
    })),
    frame_facts: montages.map((montage) => ({
      montage,
      world: worldOf(montage),
      isolated_px: 6648,
      visible_px: montage === 19 ? 5580 : 6648,
      occluded_px: montage === 19 ? 1068 : 0,
      clipped: false,
    })),
    omitted: [],
    continuation: null,
    next_step: null,
    counters: {
      preparations: 1,
      worlds_resolved: 48,
      clock_rows: 0,
      projections: 84,
      encodings: 0,
      encoded_bytes: 0,
      bytes_attached: 0,
    },
    reuse: { worlds_reused: false, facts_reused: false, facts_measured: 84 },
    ...overrides,
  };
}

test("review: planPreview is pure, deduplicates, and refuses before work (AC7)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const wire = sdk.planPreview(film, { frames: [42, 42, 0] });
  assert.deepEqual([...wire.frames], [42, 0], "equivalent requests deduplicated in order");
  assert.equal(wire.limit, 8);
  assert.equal(wire.images, 0);
  assert.equal(wire.look, "neutral");
  assert.equal(runs.length, 0, "planning starts zero host calls");

  await assert.rejects(client.preview(film, { frames: [84] }), /frame_out_of_range/);
  await assert.rejects(client.preview(film, { look: "noir" }), /invalid_look/);
  await assert.rejects(
    client.preview(film, { frames: [1], cursor: 2 }),
    /invalid_cursor/,
  );
  await assert.rejects(client.preview(film, { limit: 0 }), /invalid_limit/);
  assert.equal(runs.length, 0, "invalid requests refuse before any transport run");
});

test("review: sai.preview delegates once and sai.inspect resolves the retained report (AC7/AC8)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: JSON.stringify(cannedReviewReport()), stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const report = await client.preview(film);
  assert.equal(runs.length, 1, "exactly one domain call");
  assert.deepEqual(runs[0].args, ["review", "-"]);
  const wire = JSON.parse(runs[0].stdin);
  assert.equal(wire.orrery_plan.recipe, "orrery");
  assert.equal(wire.limit, 8);
  assert.equal(wire.images, 0);
  assert.deepEqual(
    report.events.map((event) => event.montage),
    [0, 13, 19, 23, 24, 42, 60, 83],
  );
  assert.equal(report.events[2].reason, "occlusion-peak");
  assert.equal(report.coverage.completeIntervalCheck, false);
  assert.equal(report.counters.bytesAttached, 0);
  assert.equal(report.counters.worldsResolved, 48);
  assert.equal(report.counters.projections, 84);
  assert.equal(report.counters.encodings, 0);

  const detail = await client.inspect(report.stills[2].ref);
  assert.equal(detail.fact.montage, 19);
  assert.equal(detail.fact.occludedPx, 1068);
  assert.equal(detail.event.reason, "occlusion-peak");
  assert.equal(detail.event.world, 19);

  await assert.rejects(
    client.inspect(`sai-review-still/v1:19:${"0".repeat(64)}`),
    (error) => error instanceof SaiakeraInputError && error.code === "stale_review_reference",
  );
  await assert.rejects(
    client.inspect("not-a-still-handle"),
    (error) => error instanceof SaiakeraInputError && error.code === "foreign_review_reference",
  );

  const fresh = createSaiakeraClient({
    transport: {
      async run() {
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  await assert.rejects(
    fresh.inspect(report.stills[0].ref),
    (error) => error instanceof SaiakeraInputError && error.code === "foreign_review_reference",
  );
});

test("review: an encoded still publishes its digest and attaches nothing (AC6)", async () => {
  const encoded = cannedReviewReport({
    mode: "explicit_frames",
    counters: {
      preparations: 1,
      worlds_resolved: 48,
      clock_rows: 0,
      projections: 1,
      encodings: 1,
      encoded_bytes: 4321,
      bytes_attached: 0,
    },
  });
  encoded.stills = [
    {
      ...encoded.stills[2],
      encoded: true,
      payload_digest: "a".repeat(64),
      encoded_bytes: 4321,
    },
  ];
  encoded.events = [encoded.events[2]];
  encoded.frame_facts = [encoded.frame_facts[2]];
  const report = sdk.parseReviewReport(encoded);
  assert.equal(report.stills[0].encoded, true);
  assert.equal(report.stills[0].payloadDigest, "a".repeat(64));
  assert.equal(report.counters.encodings, 1);
  assert.equal(report.counters.bytesAttached, 0);
  assert.throws(() => sdk.parseReviewReport({ schema: "nope" }), /not "saiakera\.review\.v1"/);
});

test("real binary: review returns the eight decisive stills and inspects one (AC1/AC7)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const client = createSaiakeraClient({ binaryPath: BINARY });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const report = await client.preview(film);
  assert.deepEqual(
    report.events.map((event) => event.montage),
    [0, 13, 19, 23, 24, 42, 60, 83],
  );
  assert.equal(report.events[1].reason, "occlusion-onset");
  assert.equal(report.events[2].reason, "occlusion-peak");
  assert.equal(report.counters.worldsResolved, 48);
  assert.equal(report.counters.projections, 84);
  assert.equal(report.counters.encodings, 0);
  assert.equal(report.counters.bytesAttached, 0);
  assert.equal(report.coverage.completeIntervalCheck, false);
  const detail = await client.inspect(report.stills[2].ref);
  assert.equal(detail.fact.occludedPx, 1068);
  assert.equal(detail.event.montage, 19);

  const one = await client.preview(film, { frames: [42] });
  assert.equal(one.stills.length, 1);
  assert.equal(one.stills[0].montage, 42);
  assert.equal(one.stills[0].encoded, false);
});
// SAI-149: authored shot cameras. camera(orbit({...})) and
// camera(fixed({...})) are pure shaping into the rehearsal
// shot-camera body; Rust owns every orbit bound, so an
// over-turn span compiles here and Rust rejects it by name.
test("authored orbit and fixed cameras compile to shot bodies (SAI-149)", () => {
  const planError = (pattern) => (error) => {
    assert.ok(error instanceof SaiakeraPlanError, String(error));
    assert.match(error.message, pattern);
    return true;
  };
  const body = camera(
    orbit({
      from: local(36),
      until: local(84),
      target: [0, 0, 0],
      yawDeg: 360,
      radius: 4,
      height: 1.3,
      easing: "smooth",
    }),
  );
  assert.deepEqual(body, {
    camera: { eye: [0, 1.3, 4], target: [0, 0, 0], mode: "orbital" },
    orbit: {
      from: 36,
      until: 84,
      target: [0, 0, 0],
      yaw_deg: 360,
      radius: 4,
      height: 1.3,
      easing: "smooth",
    },
  });
  // Direction is explicit: the negative full turn keeps its sign.
  const negative = camera(
    orbit({ from: local(36), until: local(84), target: [1, 2, 3], yawDeg: -360, radius: 4, height: 1.25 }),
  );
  assert.equal(negative.orbit.yaw_deg, -360);
  assert.equal(negative.orbit.easing, "smooth", "default easing is always written");
  assert.deepEqual(negative.camera.eye, [1, 3.25, 7]);
  // Bounds stay Rust's: an over-turn span shapes here untouched.
  const overTurn = camera(
    orbit({ from: local(0), until: local(10), target: [0, 0, 0], yawDeg: 721, radius: 4, height: 1 }),
  );
  assert.equal(overTurn.orbit.yaw_deg, 721);
  // Fixed: documented default standoff, no orbit key.
  const fixedBody = camera(fixed({ target: [1, 2, 3] }));
  assert.deepEqual(fixedBody, {
    camera: { eye: [1, 3, 7], target: [1, 2, 3], mode: "fija" },
  });
  assert.equal("orbit" in fixedBody, false);
  const placed = camera(fixed({ target: [1, 2, 3], eye: [9, 8, 7] }));
  assert.deepEqual(placed.camera.eye, [9, 8, 7]);
  // Shaping failures name the permitted fields/choices.
  assert.throws(
    () => orbit({ from: local(0), until: local(10), target: [0, 0, 0], yawDeg: 90, radius: 4, height: 1, spinn: 1 }),
    planError(/unknown orbit field "spinn"; allowed fields:/),
  );
  assert.throws(
    () => orbit({ from: local(84), until: local(84), target: [0, 0, 0], yawDeg: 90, radius: 4, height: 1 }),
    planError(/orbit window \[84, 84\) is empty or reversed/),
  );
  assert.throws(
    () => orbit({ from: local(0), until: local(10), target: [0, 0, 0], yawDeg: 90, radius: 4, height: 1, easing: "linear" }),
    planError(/unknown orbit easing "linear"; permitted choices: smooth, suave/),
  );
  assert.throws(
    () => orbit({ from: local(0), until: local(10), target: [0, 0, 0], yawDeg: 90, radius: Number.NaN, height: 1 }),
    planError(/orbit field "radius" must be a finite number/),
  );
  assert.throws(
    () => fixed({ target: [0, 0] }),
    planError(/fixed field "target" must be a point of three finite numbers/),
  );
});

// SAI-165: bounded path sweep planning. Pure planning tests
// (no binary): the chained construction, arc-length support
// stations, immutability of the unsupplemented rail and of
// the source scene, and located planning rejections. Expected
// stations are hand-derived from the bend path (2 m + 2 m).
test("SAI-165 sweep chain plans supports by arc length immutably (AC4)", () => {
  const { circle, createScene, geometry, meters, point } = sdk;
  const path = [
    point(meters(0), meters(1), meters(0)),
    point(meters(2), meters(1), meters(0)),
    point(meters(2), meters(1), meters(2)),
  ];
  const rail = geometry.sweep({ profile: circle(meters(0.04)), path });
  assert.equal(rail.id, "rail");
  assert.equal(rail.supportSpacing, null);
  assert.deepEqual(rail.supportIds, []);
  assert.equal(rail.endRemainder, null);
  assert.equal(rail.totalLength, 4);

  const supported = rail.supports({ every: meters(1.5) });
  // The unsupplemented rail remains unchanged (AC4).
  assert.equal(rail.supportSpacing, null);
  assert.deepEqual(rail.supportsList, []);
  assert.equal(rail.endRemainder, null);

  assert.equal(supported.supportSpacing, 1.5);
  assert.deepEqual(supported.supportIds, [
    "rail/support_0",
    "rail/support_1",
    "rail/support_2",
  ]);
  assert.deepEqual(
    supported.supportsList.map((s) => s.arc),
    [0, 1.5, 3],
  );
  assert.deepEqual(
    supported.supportsList.map((s) => [...s.position]),
    [
      [0, 1, 0],
      [1.5, 1, 0],
      [2, 1, 1],
    ],
  );
  assert.equal(supported.endRemainder, 1);
  assert.ok(Object.isFrozen(supported.path));
  assert.ok(Object.isFrozen(supported.supportsList));

  // On the named perimeter the new root contains one rail and
  // its support IDs; the source scene remains unchanged (AC4).
  const scene = createScene("perimeter");
  const root = scene.add(supported).root;
  assert.equal(scene.root.rails.length, 0);
  assert.equal(root.name, "perimeter");
  assert.equal(root.rails.length, 1);
  assert.equal(root.rails[0].id, "rail");
  assert.deepEqual(root.rails[0].supportIds, supported.supportIds);
  assert.equal(root.rails[0].supports.length, 3);
  assert.throws(() => scene.add(supported).add(supported), /already carries/);
});

test("SAI-165 sweep planning locates defects and copies its inputs (AC2/AC3 planning half)", () => {
  const { circle, geometry, meters, point } = sdk;
  const profile = circle(meters(0.04));

  // Zero-length segment located at its start point.
  assert.throws(
    () =>
      geometry.sweep({
        profile,
        path: [
          point(meters(0), meters(0), meters(0)),
          point(meters(1), meters(0), meters(0)),
          point(meters(1), meters(0), meters(0)),
        ],
      }),
    /path segment 1 \(path\[1\] -> path\[2\]\) has zero length/,
  );
  // Pitch and radius domain rules fail before evaluation.
  const straight = geometry.sweep({
    profile,
    path: [point(meters(0), meters(0), meters(0)), point(meters(4), meters(0), meters(0))],
  });
  assert.throws(() => straight.supports({ every: meters(0) }), /spacing must be finite and positive/);
  assert.throws(() => circle(meters(0)), /radius must be finite and positive/);
  assert.throws(() => meters(Number.POSITIVE_INFINITY), /finite/);
  assert.throws(() => straight.supports({ every: meters(0.001) }), /more than 1024 supports/);

  // Caller mutation after planning cannot reach the rail.
  const mutablePath = [
    point(meters(0), meters(0), meters(0)),
    point(meters(1), meters(0), meters(0)),
  ];
  const planned = geometry.sweep({ profile, path: mutablePath });
  mutablePath[0] = point(meters(9), meters(9), meters(9));
  assert.deepEqual([...planned.path[0]], [0, 0, 0]);

  // Resampling an equivalent path preserves the stations.
  const uneven = geometry
    .sweep({
      profile,
      path: [
        point(meters(0), meters(0), meters(0)),
        point(meters(0.7), meters(0), meters(0)),
        point(meters(2), meters(0), meters(0)),
        point(meters(2), meters(0), meters(1.3)),
        point(meters(2), meters(0), meters(2)),
      ],
    })
    .supports({ every: meters(1.5) });
  const sparse = geometry
    .sweep({
      profile,
      path: [
        point(meters(0), meters(0), meters(0)),
        point(meters(2), meters(0), meters(0)),
        point(meters(2), meters(0), meters(2)),
      ],
    })
    .supports({ every: meters(1.5) });
  assert.deepEqual(uneven.supportIds, sparse.supportIds);
  for (const [a, b] of uneven.supportsList.map((s, i) => [s, sparse.supportsList[i]])) {
    assert.ok(Math.abs(a.arc - b.arc) < 1e-9, `arc ${a.arc} vs ${b.arc}`);
    for (let k = 0; k < 3; k += 1) {
      assert.ok(Math.abs(a.position[k] - b.position[k]) < 1e-9, `component ${k} drifted`);
    }
  }
});

test("SAI-165 rail compiles to the Rust sweep recipe document (AC4 wire)", () => {
  const { circle, geometry, meters, point } = sdk;
  const path = [
    point(meters(0), meters(1), meters(0)),
    point(meters(2), meters(1), meters(0)),
    point(meters(2), meters(1), meters(2)),
  ];
  const profile = circle(meters(0.04));
  const plain = geometry.sweep({ profile, path }).toRecipeDocument();
  const plainOp = plain.parts[0].sweep;
  assert.equal(plainOp.part, "rail");
  assert.equal(plainOp.template.cap_ends, true);
  assert.equal(plainOp.template.profile.length, 16);
  assert.deepEqual(plainOp.template.path[1], [
    { literal: 2 },
    { literal: 1 },
    { literal: 0 },
  ]);
  assert.ok(!("support_spacing" in plainOp), "unsupplemented rail carries no pitch");

  const supported = geometry
    .sweep({ profile, path })
    .supports({ every: meters(1.5) })
    .toRecipeDocument();
  assert.deepEqual(supported.parts[0].sweep.support_spacing, { literal: 1.5 });
  assert.ok(Object.isFrozen(supported));
});

// SAI-166: through-hole mounting plate planning. Pure planning
// (no binary): the first-check plate, located tangency and
// radius rejections, input copying, and the exact recipe
// document Rust's plate operation consumes.
test("SAI-166 plate chain plans a through-hole immutably (AC1/AC3 planning half)", () => {
  const { geometry, holeCenter, meters } = sdk;
  const mutableCenter = holeCenter(meters(0.12), meters(0));
  const plate = geometry.plate({
    size: [meters(0.6), meters(0.26)],
    thickness: meters(0.05),
    hole: { center: mutableCenter, radius: meters(0.035) },
  });
  assert.equal(plate.id, "plate");
  assert.deepEqual([...plate.size], [0.6, 0.26]);
  assert.equal(plate.thickness, 0.05);
  assert.deepEqual([...plate.holeCenter], [0.12, 0]);
  assert.equal(plate.holeRadius, 0.035);
  assert.equal(plate.holeSegments, 32);
  assert.equal(plate.holeAnchorId, "plate/hole_center");
  // Ligament to the near z edge: 0.13 - 0.035 = 0.095 m.
  assert.ok(Math.abs(plate.minClearance() - 0.095) < 1e-12);
  assert.ok(Object.isFrozen(plate.size));
  assert.ok(Object.isFrozen(plate.holeCenter));
});

test("SAI-166 plate planning locates tangency and copies its inputs (AC2 planning half)", () => {
  const { geometry, holeCenter, meters } = sdk;
  // Tangency: radius reaches the z edge exactly (clearance 0).
  assert.throws(
    () =>
      geometry.plate({
        size: [meters(0.6), meters(0.26)],
        thickness: meters(0.05),
        hole: { center: holeCenter(meters(0), meters(0)), radius: meters(0.13) },
      }),
    /touches or crosses the plate edge: clearance/,
  );
  // Crossing the x edge, invalid radius and segment counts.
  assert.throws(
    () =>
      geometry.plate({
        size: [meters(0.6), meters(0.26)],
        thickness: meters(0.05),
        hole: { center: holeCenter(meters(0.25), meters(0)), radius: meters(0.06) },
      }),
    /touches or crosses/,
  );
  assert.throws(
    () =>
      geometry.plate({
        size: [meters(0.6), meters(0.26)],
        thickness: meters(0.05),
        hole: { center: holeCenter(meters(0.12), meters(0)), radius: meters(0) },
      }),
    /hole radius must be finite and positive/,
  );
  assert.throws(
    () =>
      geometry.plate({
        size: [meters(0.6), meters(0.26)],
        thickness: meters(0.05),
        hole: { center: holeCenter(meters(0.12), meters(0)), radius: meters(0.035), segments: 257 },
      }),
    /between 3 and 256 segments/,
  );
  // Caller mutation after planning cannot reach the plate.
  const size = [meters(0.6), meters(0.26)];
  const planned = geometry.plate({
    size,
    thickness: meters(0.05),
    hole: { center: holeCenter(meters(0.12), meters(0)), radius: meters(0.035) },
  });
  size[0] = meters(9);
  assert.deepEqual([...planned.size], [0.6, 0.26]);
});

test("SAI-166 plate compiles to the Rust plate recipe document (AC3 wire)", () => {
  const { geometry, holeCenter, meters } = sdk;
  const document = geometry
    .plate({
      size: [meters(0.6), meters(0.26)],
      thickness: meters(0.05),
      hole: { center: holeCenter(meters(0.12), meters(0)), radius: meters(0.035) },
    })
    .toRecipeDocument();
  const plateOp = document.parts[0].plate;
  assert.equal(plateOp.part, "plate");
  assert.deepEqual(plateOp.template.depth, { literal: 0.05 });
  assert.deepEqual(plateOp.template.hole.through.center, [{ literal: 0.12 }, { literal: 0 }]);
  assert.deepEqual(plateOp.template.hole.through.radius, { literal: 0.035 });
  assert.deepEqual(plateOp.template.hole.through.segments, { literal: 32 });
  assert.equal(plateOp.template.profile.length, 4);
  assert.deepEqual(plateOp.template.profile[0], [{ literal: -0.3 }, { literal: -0.13 }]);
  assert.ok(Object.isFrozen(document));
});

// SAI-177: editable storyboard over review references.
// Planning is pure (zero host calls); `sai.board` is
// exactly one transport run; caption edits mirror Rust
// locally over the retained board.
const BOARD_REVISION = "rev177".padEnd(64, "0").slice(0, 64);
function cannedBoardManifest(overrides = {}) {
  const montages = [0, 13, 19, 23, 24, 42, 60, 83];
  const reasons = [
    "shot-start",
    "occlusion-onset",
    "occlusion-peak",
    "pre-hold",
    "hold-start",
    "hold-mid",
    "hold-end",
    "shot-end",
  ];
  const worldOf = (montage) => (montage < 24 ? montage : montage < 60 ? 24 : montage - 36);
  return {
    schema: "saiakera.storyboard.v1",
    source_revision: BOARD_REVISION,
    board_revision: `${BOARD_REVISION}#e0`,
    subject: "sol",
    seed: 7,
    mode: "default_selection",
    look: "neutral",
    coverage: {
      kind: "review_selection",
      covers_all_frames: false,
      complete_interval_check: false,
      checked_frames: 84,
      total_frames: 84,
    },
    panels: montages.map((montage, index) => ({
      index,
      shot: "uno",
      subject: "sol",
      event_id: `uno:${reasons[index]}`,
      reason: reasons[index],
      montage,
      local: montage,
      world: worldOf(montage),
      shot_range: [0, 84],
      camera: { shot: "uno", mode: "fija", eye: [0, 1, 2], target: [0, 0, 0], fov_deg: 40 },
      camera_digest: `camera-${index}`,
      action: `world frame ${worldOf(montage)}`,
      duration: { frames: 84, seconds_numerator: 7, seconds_denominator: 2, seconds: 3.5 },
      caption: `F${montage} · ${reasons[index]} · uno`,
      caption_edited: false,
      source_revision: BOARD_REVISION,
      evidence_ref: `sai-review-evidence/v1:uno:${reasons[index]}:${BOARD_REVISION}`,
      still_ref: `sai-review-still/v1:${montage}:${BOARD_REVISION}`,
      pose_digest: `pose-${worldOf(montage)}`,
    })),
    omitted: [],
    continuation: null,
    counters: {
      preparations: 1,
      worlds_resolved: 48,
      projections: 84,
      encodings: 0,
      encoded_bytes: 0,
      bytes_attached: 0,
      rasterizations: 0,
    },
    approves_take: false,
    ...overrides,
  };
}

test("storyboard: planBoard is pure and refuses before work (AC1)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const wire = sdk.planBoard(film, { dialogue: { "uno:occlusion-peak": "Hold." } });
  assert.equal(wire.limit, 8);
  assert.equal(wire.look, "neutral");
  assert.equal(wire.operation, "manifest");
  assert.equal(wire.dialogue["uno:occlusion-peak"], "Hold.");
  assert.equal(runs.length, 0, "planning starts zero host calls");
  await assert.rejects(client.board(film, { limit: 0 }), /invalid_limit/);
  await assert.rejects(client.board(film, { limit: 9 }), /invalid_limit/);
  await assert.rejects(client.board(film, { look: "noir" }), /invalid_look/);
  await assert.rejects(client.board(film, { cursor: -1 }), /invalid_cursor/);
  assert.throws(() => sdk.planBoard(film, { dialogue: { "uno:x": 3 } }), /invalid_dialogue/);
  assert.equal(runs.length, 0, "refusals start zero host calls");
});

test("storyboard: sai.board delegates once; edits mirror Rust locally (AC1/AC3)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: JSON.stringify(cannedBoardManifest()), stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const manifest = await client.board(film);
  assert.equal(runs.length, 1, "exactly one transport run");
  assert.deepEqual(runs[0].args, ["storyboard", "-"]);
  assert.deepEqual(manifest.panels.map((panel) => panel.montage), [0, 13, 19, 23, 24, 42, 60, 83]);
  assert.equal(manifest.counters.encodings, 0);
  assert.equal(manifest.approvesTake, false);
  assert.equal(manifest.panels[2].camera.mode, "fija");
  assert.equal(manifest.panels[2].duration.frames, 84);

  const edited = client.editCaption(2, "The probe clears the pillar.", manifest.boardRevision);
  assert.equal(edited.editCount, 1);
  assert.equal(edited.boardRevision, `${BOARD_REVISION}#e1`);
  assert.deepEqual([...edited.invalidatedPanels], [2]);
  assert.equal(edited.panels[2].caption, "The probe clears the pillar.");
  assert.equal(edited.panels[2].stillRef, manifest.panels[2].stillRef);
  assert.equal(edited.panels[2].poseDigest, manifest.panels[2].poseDigest);
  assert.equal(edited.panels[2].cameraDigest, manifest.panels[2].cameraDigest);

  assert.throws(
    () => client.editCaption(2, "Late.", manifest.boardRevision),
    (error) => error instanceof SaiakeraInputError && error.code === "stale_board_revision",
  );
  assert.throws(
    () => client.editCaption(99, "Nowhere.", edited.boardRevision),
    (error) => error instanceof SaiakeraInputError && error.code === "unknown_panel",
  );
  assert.throws(
    () => client.editCaption(2, "x".repeat(201), edited.boardRevision),
    (error) => error instanceof SaiakeraInputError && error.code === "invalid_caption",
  );

  const undone = client.undoCaption(edited.boardRevision);
  assert.equal(undone.boardRevision, manifest.boardRevision);
  assert.equal(undone.editCount, 0);
  assert.equal(undone.panels[2].caption, manifest.panels[2].caption);
  assert.equal(undone.panels[2].captionEdited, false);
  assert.throws(
    () => client.undoCaption(undone.boardRevision),
    (error) => error instanceof SaiakeraInputError && error.code === "nothing_to_undo",
  );
  assert.equal(runs.length, 1, "local edits start no host calls");
  assert.throws(() => sdk.parseBoardManifest({ schema: "nope" }), /not "saiakera\.storyboard\.v1"/);
});

test("real binary: storyboard board returns eight panels with zero encodes (AC1/AC3)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (set SAIKERA_BIN)");
    return;
  }
  const client = createSaiakeraClient({ binaryPath: BINARY });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const manifest = await client.board(film, {
    dialogue: { "uno:occlusion-peak": "Hold on the probe." },
  });
  assert.deepEqual(
    manifest.panels.map((panel) => panel.montage),
    [0, 13, 19, 23, 24, 42, 60, 83],
  );
  assert.equal(manifest.counters.encodings, 0);
  assert.equal(manifest.counters.bytesAttached, 0);
  assert.equal(manifest.coverage.completeIntervalCheck, false);
  assert.equal(manifest.approvesTake, false);
  const peak = manifest.panels[2];
  assert.equal(peak.eventId, "uno:occlusion-peak");
  assert.equal(peak.reason, "occlusion-peak");
  assert.equal(peak.dialogue, "Hold on the probe.");
  assert.equal(peak.duration.frames, 84);
  assert.ok(peak.duration.seconds > 0);
  assert.ok(peak.camera.mode.length > 0);
  assert.ok(peak.action.length > 0);
  assert.equal(manifest.panels[0].dialogue, null);

  const edited = client.editCaption(2, "The probe clears the pillar.", manifest.boardRevision);
  assert.equal(edited.panels[2].caption, "The probe clears the pillar.");
  assert.equal(edited.panels[2].stillRef, peak.stillRef);
  assert.equal(edited.panels[2].poseDigest, peak.poseDigest);
  const undone = client.undoCaption(edited.boardRevision);
  assert.equal(undone.boardRevision, manifest.boardRevision);
  assert.equal(undone.panels[2].caption, peak.caption);
});

// SAI-169 evade-and-fall: descriptor mirror, brief/recipe
// expansion, precise refusals, clock and anchor support.
test("evade-fall descriptor mirrors the Rust fixture", () => {
  const fixture = JSON.parse(readFileSync(
    join(PACKAGE_ROOT, "..", "..", "tests", "fixtures", "sai169", "descriptor.json"), "utf8"));
  assert.deepEqual(EVADE_FALL_DESCRIPTOR, fixture);
  assert.equal(EVADE_FALL_DESCRIPTOR.capabilities.cloth_simulation, false);
  assert.equal(EVADE_FALL_DESCRIPTOR.capabilities.planar_cutout_rig, false);
});

test("evade-fall brief form equals the recipe form", async () => {
  const client = createSaiakeraClient({ binaryPath: "unused-binary" });
  const brief = await client.direct({
    scene: "rooftop", actor: "Lur", action: "evade-and-fall",
    camera: "bullet-time", look: "wet-night", duration: 6,
    constraints: ["continuous-camera", "natural-body-motion",
                  "visible-hands", "grounded-feet", "remain-grounded"],
  });
  assert.deepEqual(brief, client.recipe("evade-and-fall"));
  assert.equal(brief.filmRoot.environment, "urban-rooftop");
  assert.equal(brief.timeMapping.holdLocalFrames, 48);
  assert.equal(brief.timeMapping.consecutiveDodgeReadings, 49);
  assert.equal(brief.beats.find((b) => b.name === "impact").world, 48);
});

test("evade-fall refusals name permitted choices and settings", () => {
  const code = (error) => error instanceof SaiakeraError && error.code;
  assert.throws(() => planEvadeFallDirect({ scene: "rooftop", camera: "static" }),
    (e) => code(e) === "unsupported_evade_fall_term" && /bullet-time/.test(e.message));
  assert.throws(() => evadeFallRecipe({ rooftopSizeM: 12 }),
    (e) => code(e) === "unsupported_evade_fall_setting" && /30/.test(e.message));
  assert.throws(() => evadeFallRecipe({ outfit: "cape" }),
    (e) => code(e) === "unsupported_evade_fall_term" && /long-jacket/.test(e.message));
});

test("evade-fall clock and anchor support declarations", () => {
  assert.equal(worldOfEvadeFallLocal(localFrame(84)), 36);
  assert.equal(worldOfEvadeFallLocal(localFrame(85)), 37);
  assert.equal(worldOfEvadeFallLocal(localFrame(96)), 48);
  assert.equal(worldOfEvadeFallLocal(localFrame(144)), null);
  const support = evadeFallAnchorSupport();
  assert.equal(support.planar_mapping, "absent");
  assert.equal(support.planar_cutout_rig, false);
  assert.match(support.skin_deformation, /unsupported/);
});

// SAI-182: animatic playback over held storyboard stills.
// Planning is pure (zero host calls); `sai.animatic` is
// exactly one transport run returning Rust's validated
// range manifest; `sai.animaticMovie` encodes host-side.
function cannedAnimaticManifest(overrides = {}) {
  const ranges = [[0, 13], [13, 19], [19, 23], [23, 24], [24, 42], [42, 60], [60, 83], [83, 84]];
  const montages = [0, 13, 19, 23, 24, 42, 60, 83];
  const worlds = [0, 13, 19, 23, 24, 24, 24, 47];
  return {
    schema: "saiakera.animatic.v1",
    artifact_kind: "animatic",
    certifies_continuous_action: false,
    source_revision: BOARD_REVISION,
    board_revision: `${BOARD_REVISION}#e0`,
    animatic_revision: `${BOARD_REVISION}#e0#a0`,
    edit_count: 0,
    manifest_digest: "d".repeat(64),
    total_source_frames: 84,
    source_rate: { numerator: 24, denominator: 1 },
    output_rate: { numerator: 24, denominator: 1 },
    output_frames: 84,
    duration: { frames: 84, seconds_numerator: 7, seconds_denominator: 2, seconds: 3.5 },
    gap_policy: "refuse",
    fills: [],
    ranges: ranges.map(([source_start, source_end], index) => ({
      panel_index: index,
      event_id: `uno:event-${index}`,
      shot: "uno",
      source_start,
      source_end,
      source_montage: montages[index],
      world: worlds[index],
      still_ref: `sai-review-still/v1:${montages[index]}:${BOARD_REVISION}`,
    })),
    output_ranges: ranges,
    distinct_source_stills: 8,
    held_source_frames: 76,
    approves_take: false,
    ...overrides,
  };
}

test("animatic: planAnimatic is pure and refuses before work (AC1)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const wire = sdk.planAnimatic(film, { gapPolicy: "extend_next", edges: [{ boundary: 4, frame: 25 }] });
  assert.equal(wire.limit, 8);
  assert.equal(wire.gap_policy, "extend_next");
  assert.deepEqual(wire.edges, [{ boundary: 4, frame: 25 }]);
  assert.equal(runs.length, 0, "planning starts zero host calls");
  await assert.rejects(client.animatic(film, { gapPolicy: "smear" }), /invalid_animatic/);
  await assert.rejects(client.animatic(film, { outputRate: { numerator: 0, denominator: 1 } }), /invalid_animatic/);
  await assert.rejects(
    client.animaticMovie(film, ""),
    (error) => error instanceof SaiakeraInputError && error.code === "invalid_argument",
  );
  assert.equal(runs.length, 0, "refusals start zero host calls");
});

test("animatic: sai.animatic delegates once with exact coverage (AC1/AC2)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: JSON.stringify(cannedAnimaticManifest()), stderr: "" };
      },
    },
  });
  const film = await client.direct({ scene: "orrery", seed: 7n });
  const manifest = await client.animatic(film);
  assert.equal(runs.length, 1, "exactly one transport run");
  assert.deepEqual(runs[0].args, ["animatic", "-"]);
  assert.equal(manifest.artifactKind, "animatic");
  assert.equal(manifest.certifiesContinuousAction, false);
  assert.equal(manifest.totalSourceFrames, 84);
  assert.equal(manifest.outputFrames, 84);
  assert.equal(manifest.duration.seconds, 3.5);
  assert.deepEqual(
    manifest.ranges.map((range) => [range.sourceStart, range.sourceEnd]),
    [[0, 13], [13, 19], [19, 23], [23, 24], [24, 42], [42, 60], [60, 83], [83, 84]],
  );
  assert.equal(manifest.distinctSourceStills, 8);
  assert.equal(manifest.heldSourceFrames, 76);
  assert.equal(manifest.approvesTake, false);
});

// SAI-192 finish-visibility publication: one typed request
// over `finish -`, Rust verdicts/counts/keys verbatim, and
// Rust rejection codes preserved through the typed error.
// Golden key digests below are the values the Rust fixture
// measurement publishes (baseline and rear share one frame
// digest because the rear rail covers nothing; the front
// rail's differs), captured from the engine, never derived
// in TypeScript.
const FINISH_BASELINE_DIGEST =
  "4c7faf71398d0f2f6c832d35e000a4f157372ddb031ac5f987832ce410ca4ffc";
const FINISH_CAMERA_DIGEST =
  "e587a98f4061a07c904c8102d6c01a44b28ce233b24f68478e719f1c3fcae3bf";
const FINISH_FRONT_DIGEST =
  "0a1742d76c598b24784e9b371cf339327c0184338b347ef479a99688267f51ac";

function cannedFinishRow(overrides = {}) {
  return {
    sample: 0,
    isolated_px: 8836,
    visible_px: 8836,
    visible_pct: 100,
    subject_depth_cm: 600,
    clipped: false,
    occluders: [],
    ...overrides,
  };
}

function cannedFinishKey(overrides = {}) {
  return {
    revision: "sai171-fixture-r1",
    renderer: "cpu-meshview-native",
    representation: "baseline",
    pass: "geometry",
    width: 576,
    height: 324,
    sample: 0,
    material: "concrete",
    asset_digest: FINISH_BASELINE_DIGEST,
    camera: FINISH_CAMERA_DIGEST,
    clock: "montage",
    origin: "internal_generated",
    ...overrides,
  };
}

function cannedFinishReport() {
  return {
    schema: "saiakera.finish-visibility.v1",
    revision: "sai171-fixture-r1",
    material: "concrete",
    finish_placements: ["front"],
    baseline_verdict: "pass",
    finish_verdict: "fail",
    verdict: "fail",
    divergent: true,
    first_divergent_index: 0,
    divergences: [
      {
        index: 0,
        sample: 0,
        subject: "subject",
        baseline_isolated_px: 8836,
        baseline_visible_px: 8836,
        finish_isolated_px: 8836,
        finish_visible_px: 3384,
        baseline_pct: 100,
        finish_pct: 38.29,
        baseline_ref: "baseline/geometry/sai171-fixture-r1@cpu-meshview-native/576x324/s0/4c7faf71398d",
        finish_ref: "finish/geometry/sai171-fixture-r1@cpu-meshview-native/576x324/s0/0a1742d76c59",
      },
    ],
    measured_samples: 1,
    required_samples: 1,
    covers_all_frames: true,
    certified: false,
    unverified_effects: [],
    measured_min_visible_pct: 90,
    style_preference: null,
    baseline_keys: [cannedFinishKey()],
    finish_keys: [
      cannedFinishKey({
        representation: "finish",
        asset_digest: FINISH_FRONT_DIGEST,
      }),
    ],
    baseline_frames: [cannedFinishRow()],
    finish_frames: [
      cannedFinishRow({
        visible_px: 3384,
        visible_pct: 38.29,
        occluders: [{ by: "rail-1", px: 5452, depth_cm: 400 }],
      }),
    ],
    director_summary: {
      schema: "saiakera.finish-visibility.v1",
      baseline_verdict: "pass",
      finish_verdict: "fail",
      finish_only_failure: true,
      first_divergent_index: 0,
      measured_samples: 1,
      required_samples: 1,
      covers_all_frames: true,
      certified: false,
      unverified_effects: [],
      measured_min_visible_pct: 90,
      notes: ["finish_only_failure", "visibility_diverged_beyond_tolerance"],
    },
  };
}

test("finishVisibility: one transport run carries the wire and types the report (SAI-192)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: JSON.stringify(cannedFinishReport()), stderr: "" };
      },
    },
  });
  const report = await client.finishVisibility({
    finishPlacements: ["front"],
    requiredSamples: 84,
  });
  assert.equal(runs.length, 1, "one domain call is one transport run");
  assert.deepEqual(runs[0].args, ["finish", "-"]);
  assert.deepEqual(JSON.parse(runs[0].stdin), {
    finish_placements: ["front"],
    required_samples: 84,
  });
  assert.equal(report.schema, "saiakera.finish-visibility.v1");
  assert.equal(report.baselineVerdict, "pass");
  assert.equal(report.finishVerdict, "fail");
  assert.equal(report.firstDivergentIndex, 0);
  assert.equal(report.directorSummary.finishOnlyFailure, true);
  assert.equal(report.directorSummary.firstDivergentIndex, 0);
  assert.equal(report.baselineKeys[0].assetDigest, FINISH_BASELINE_DIGEST);
  assert.equal(report.finishKeys[0].assetDigest, FINISH_FRONT_DIGEST);
  assert.equal(report.finishKeys[0].representation, "finish");
  assert.equal(report.finishFrames[0].visiblePx, 3384);
  assert.deepEqual(report.finishFrames[0].occluders, [
    { by: "rail-1", px: 5452, depthCm: 400 },
  ]);
  assert.equal(report.certified, false);
});

test("finishVisibility: Rust rejection codes survive verbatim (SAI-192)", async () => {
  const client = createSaiakeraClient({
    transport: {
      async run() {
        return {
          exitCode: 1,
          stdout: "",
          stderr: JSON.stringify({
            error: {
              code: "incomplete_finish_attribution",
              message: "the finish evidence key names no revision",
              path: "revision",
            },
          }),
        };
      },
    },
  });
  await assert.rejects(
    client.finishVisibility({ revision: "" }),
    (error) =>
      error instanceof SaiakeraInputError &&
      error.code === "incomplete_finish_attribution" &&
      error.path === "revision",
  );
});

test("finishVisibility: real binary agrees with the Rust fixture for rear and front (SAI-192 AC1)", async () => {
  if (!BINARY) {
    return;
  }
  const client = createSaiakeraClient({ binaryPath: BINARY });

  const rear = await client.finishVisibility({ finishPlacements: ["rear"] });
  assert.equal(rear.baselineVerdict, "pass");
  assert.equal(rear.finishVerdict, "pass");
  assert.equal(rear.firstDivergentIndex, null);
  assert.equal(rear.certified, true);
  assert.equal(rear.baselineKeys[0].assetDigest, FINISH_BASELINE_DIGEST);
  assert.equal(rear.finishKeys[0].assetDigest, FINISH_BASELINE_DIGEST);
  assert.equal(rear.baselineKeys[0].camera, FINISH_CAMERA_DIGEST);
  assert.equal(rear.finishFrames[0].isolatedPx, 8836);
  assert.equal(rear.finishFrames[0].visiblePx, 8836);
  assert.equal(rear.finishFrames[0].subjectDepthCm, 600);

  const front = await client.finishVisibility({ finishPlacements: ["front"] });
  assert.equal(front.baselineVerdict, "pass");
  assert.equal(front.finishVerdict, "fail");
  assert.equal(front.directorSummary.finishOnlyFailure, true);
  assert.equal(front.directorSummary.firstDivergentIndex, 0);
  assert.equal(front.finishKeys[0].assetDigest, FINISH_FRONT_DIGEST);
  assert.equal(front.finishKeys[0].camera, FINISH_CAMERA_DIGEST);
  assert.equal(front.finishFrames[0].visiblePx, 3384);
  assert.deepEqual(front.finishFrames[0].occluders, [
    { by: "rail-1", px: 5452, depthCm: 400 },
  ]);

  // The 84-sample rule travels: eight rear samples against
  // a declared 84-frame interval certify nothing (SAI-192 AC2).
  const eight = await client.finishVisibility({
    finishPlacements: ["rear", "rear", "rear", "rear", "rear", "rear", "rear", "rear"],
    requiredSamples: 84,
  });
  assert.equal(eight.coversAllFrames, false);
  assert.equal(eight.certified, false);
  assert.equal(eight.directorSummary.certified, false);
  assert.ok(eight.unverifiedEffects.includes("incomplete_frame_coverage"));

  // And the engine's own rejection code reaches the caller.
  await assert.rejects(
    client.finishVisibility({ revision: "" }),
    (error) =>
      error instanceof SaiakeraInputError &&
      error.code === "incomplete_finish_attribution",
  );
});

// SAI-220 parity: a non-finite number is a valid `number` to
// TypeScript but JSON cannot carry it (`JSON.stringify(NaN)`
// is `null`), so without a local guard it would silently
// become the Rust default on the wire null reads as absent —
// a certified success where the Rust core refuses
// `invalid_tolerance`. The guard refuses before any transport
// run, with the code Rust returns for the same ill-typed
// field on the CLI transport; finite values still delegate.
test("finishVisibility: non-finite numbers refuse locally, never silently default (SAI-220)", async () => {
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return { exitCode: 0, stdout: JSON.stringify(cannedFinishReport()), stderr: "" };
      },
    },
  });
  for (const tolerancePct of [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
    await assert.rejects(
      client.finishVisibility({ tolerancePct }),
      (error) =>
        error instanceof SaiakeraInputError &&
        error.code === "invalid_tolerance" &&
        error.path === "tolerance_pct",
      `tolerancePct ${tolerancePct}`,
    );
  }
  for (const requiredSamples of [Number.NaN, Number.POSITIVE_INFINITY]) {
    await assert.rejects(
      client.finishVisibility({ requiredSamples }),
      (error) =>
        error instanceof SaiakeraInputError &&
        error.code === "invalid_input" &&
        error.path === "required_samples",
      `requiredSamples ${requiredSamples}`,
    );
  }
  assert.equal(runs.length, 0, "no transport run carries a rewritten default");
  // Negative control: finite values still travel to the engine.
  const report = await client.finishVisibility({ tolerancePct: 0, requiredSamples: 1 });
  assert.equal(runs.length, 1, "finite values delegate in one run");
  assert.equal(report.schema, "saiakera.finish-visibility.v1");
});

// SAI-228: typed Comfy composition. The builder is pure
// authoring — immutability, exact u64 seeds, verbatim unknown
// custom fields and Rust-mirroring runtime codes, all with
// zero transport runs (no execution during authoring, AC3).
test("comfy builder composes immutable typed graphs with declared requirements (AC1/AC5)", () => {
  const mutable = { text: "a red cube" };
  let b = sdk.ComfyGraphBuilder.fromBindings();
  b = b.addNode("4", "CheckpointLoaderSimple", { ckpt_name: "pinned.safetensors" });
  b = b.addNode("6", "CLIPTextEncode", { ...mutable, clip: b.node("4").output("clip") });
  mutable.text = "mutated after add";
  const branched = b.addNode("7", "CLIPTextEncode", {
    text: "blurry",
    clip: b.node("4").output("clip"),
  });
  const graph = branched.build();
  assert.equal(graph.prompt["6"].inputs.text, "a red cube", "add-time copy isolates caller mutation");
  assert.throws(() => b.node("7"), /not in this graph/, "branch isolation: the base builder never changes");
  assert.ok(Object.isFrozen(graph) && Object.isFrozen(graph.prompt) && Object.isFrozen(graph.prompt["6"].inputs));
  assert.throws(() => {
    graph.prompt["6"].inputs.text = "x";
  }, TypeError);
  assert.deepEqual(graph.requirements.node_packages, ["comfy.sd"]);
  assert.deepEqual(graph.requirements.models, [{ name: "pinned.safetensors", status: "declared" }]);
  assert.equal(graph.catalogRevision, sdk.COMFY_CATALOG_REVISION);
  assert.equal(graph.requirements.catalog_revision, sdk.COMFY_CATALOG_REVISION);
  assert.ok(graph.workflowJson().includes('"clip":["4",1]'));
});

test("comfy builder preserves u64 seeds and unknown custom fields verbatim (AC2)", () => {
  const graph = sdk.textToImageGraph({
    prompt: "a red cube",
    model: "pinned.safetensors",
    seed: 9007199254740993n,
    steps: 4,
    cfg: 7,
    width: 64,
    height: 64,
  });
  assert.equal(graph.prompt["3"].inputs.seed, 9007199254740993n);
  assert.ok(graph.workflowJson().includes('"seed":9007199254740993'), "exact token, never rounded");
  assert.ok(!graph.workflowJson().includes("9007199254740992"));
  const raw = sdk.ComfyGraphBuilder.fromBindings()
    .addNodeRaw("20", "GhostNode", { future: { nested: [1, 2.5, true, null] } })
    .build();
  assert.deepEqual(raw.prompt["20"].inputs.future, { nested: [1, 2.5, true, null] });
  assert.equal(raw.requirements.nodes[0].status, "unknown");
  assert.ok(raw.requirements.unresolved.some((entry) => entry.includes("GhostNode")));
  assert.ok(raw.workflowJson().includes('"future":{"nested":[1,2.5,true,null]}'));
  const template = sdk.textToImageTemplate();
  assert.ok(template.workflowJson().includes('"{{saiakera.seed}}"'));
  assert.ok(template.requirements.models.some((model) => model.status === "unknown" && model.name === undefined));
  assert.ok(!template.requirements.models.some((model) => model.status === "declared"));
  assert.ok(template.requirements.unresolved.length > 0, "dynamic model stays unresolved, never invented");
});

// SAI-245 (A02): the executable seed contract vs exact graph
// seeds. Frontier 0 / 65535 / 65536 / 2^53+1 / u64::MAX on
// every applicable route: the typed execution seams refuse
// above 65535 before any transport run (zero effects), while
// graph authoring serializes every u64 digit for digit.
test("executable seed bound refuses before effects while graph seeds stay exact (SAI-245)", async () => {
  const U64_MAX = (1n << 64n) - 1n;
  const outOfRange = (error) =>
    error instanceof SaiakeraInputError && error.code === "seed_out_of_range";
  assert.equal(sdk.EXECUTABLE_SEED_MAX, 65535n);
  assert.equal(sdk.assertExecutableSeed(0n), 0n);
  assert.equal(sdk.executableSeed(65535n), 65535n);
  assert.throws(() => sdk.assertExecutableSeed(-1n), /\[0, 2\^64\)/);
  for (const seed of [65536n, 9007199254740993n, U64_MAX]) {
    assert.throws(
      () => sdk.assertExecutableSeed(seed),
      outOfRange,
      `seed ${seed} refuses whole with the stable code`,
    );
    assert.throws(() => sdk.executableSeed(seed), outOfRange);
  }
  // Exact graph serialization is untouched at every frontier
  // value, through both the typed helper and the raw builder.
  for (const seed of [0n, 65535n, 9007199254740993n, U64_MAX]) {
    const graph = sdk.textToImageGraph({
      prompt: "a red cube",
      model: "pinned.safetensors",
      seed,
    });
    assert.equal(graph.prompt["3"].inputs.seed, seed);
    assert.ok(
      graph.workflowJson().includes(`"seed":${seed.toString(10)}`),
      "raw decimal token, never rounded or truncated",
    );
  }
  const raw = sdk.ComfyGraphBuilder.fromBindings()
    .addNodeRaw("3", "GhostSampler", { seed: U64_MAX })
    .build();
  assert.equal(raw.prompt["3"].inputs.seed, U64_MAX);
  assert.ok(raw.workflowJson().includes('"seed":18446744073709551615'));

  const job = {
    schema: "saiakera.jobs-report.v1",
    job_id: "job-1",
    base_id: "base-1",
    project_id: "project-1",
    state: "complete",
    generation: 1,
    owner: "local-owner",
    idempotency_key: "k1",
    base_revision: "rev",
    backend: "comfy-image-v1+wf-x-mt-y",
    input: { frame: 42, count: 4, fps: 64, end_cm: 64 },
    input_digest: "d".repeat(64),
    quota: { cantidad: 1, unidad: "frames" },
    expires_on: "2026-12-31",
    history: [],
  };
  const runs = [];
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        return {
          exitCode: 0,
          stdout: JSON.stringify(
            request.args[1] === "image"
              ? { job, created: true }
              : { schema: "saiakera.comfy-recipe-plan.v1" },
          ),
          stderr: "",
        };
      },
    },
  });
  const submit = (seed) =>
    client.comfySubmitImage(
      {
        workflowJson: "{}",
        prompt: "a red cube",
        model: "pinned.safetensors",
        seed,
        idempotencyKey: "k1",
        expiresOn: "2026-12-31",
      },
      { jobsDir: "/tmp/comfy-store" },
    );
  for (const seed of [0n, 65535n]) {
    const before = runs.length;
    await submit(seed);
    assert.equal(runs.length, before + 1, `seed ${seed} submits`);
    assert.ok(runs[runs.length - 1].args.includes(`--seed=${seed.toString(10)}`));
  }
  for (const seed of [65536n, 9007199254740993n, U64_MAX]) {
    const before = runs.length;
    await assert.rejects(submit(seed), outOfRange, `seed ${seed} refuses before sending`);
    assert.equal(runs.length, before, "refused with zero transport runs");
  }
  const recipeCode = (error) =>
    error instanceof SaiakeraInputError && error.code === "comfy_recipe_invalid_request";
  const plan = (seed) =>
    client.comfyRecipePlan({ prompt: "a portrait", model: "pinned.safetensors", seed });
  for (const seed of [0, 65535]) {
    const before = runs.length;
    await plan(seed);
    assert.equal(runs.length, before + 1, `recipe seed ${seed} plans`);
    assert.ok(runs[runs.length - 1].args.includes(`--seed=${seed}`));
  }
  for (const seed of [65536, 9007199254740992]) {
    const before = runs.length;
    await assert.rejects(plan(seed), recipeCode, `recipe seed ${seed} refuses before sending`);
    assert.equal(runs.length, before, "refused with zero transport runs");
  }
});

// SAI-267 drift catcher: the shared validation limits are
// generated constants (seed bound from the published schema,
// dimension/cfg bounds from capabilities limits), every
// mirrored check and message renders from them, and the
// exported values still equal the committed generated
// source. Mutating any one copy — the generated constant,
// a message literal, or a hand-reintroduced seed literal —
// fails here; mutating the Rust/schema source fails
// check-contracts.mjs against the live binary instead.
test("shared validation limits come from the generated canonical constants (SAI-267)", () => {
  const generatedSource = readFileSync(
    join(PACKAGE_ROOT, "src", "generated.ts"),
    "utf8",
  );
  const generatedValue = (name) => {
    const seed = new RegExp(`export const ${name}: bigint = (\\d+)n;`).exec(
      generatedSource,
    );
    if (seed) return BigInt(seed[1]);
    const plain = new RegExp(`export const ${name} = (-?[0-9]+(?:\\.[0-9]+)?);`).exec(
      generatedSource,
    );
    assert.ok(plain, `generated.ts exports ${name}`);
    return Number(plain[1]);
  };
  assert.equal(sdk.EXECUTABLE_SEED_MAX, generatedValue("EXECUTABLE_SEED_MAX"));
  assert.equal(
    sdk.COMFY_IMAGE_MIN_DIMENSION_PX,
    generatedValue("COMFY_IMAGE_MIN_DIMENSION_PX"),
  );
  assert.equal(
    sdk.COMFY_IMAGE_MAX_DIMENSION_PX,
    generatedValue("COMFY_IMAGE_MAX_DIMENSION_PX"),
  );
  assert.equal(sdk.COMFY_CFG_MIN, generatedValue("COMFY_CFG_MIN"));
  assert.equal(sdk.COMFY_CFG_MAX, generatedValue("COMFY_CFG_MAX"));
  // Characterization pins of the current contract values.
  assert.equal(sdk.EXECUTABLE_SEED_MAX, 65535n);
  assert.equal(sdk.COMFY_IMAGE_MIN_DIMENSION_PX, 16);
  assert.equal(sdk.COMFY_IMAGE_MAX_DIMENSION_PX, 8192);
  assert.equal(sdk.COMFY_CFG_MIN, 0);
  assert.equal(sdk.COMFY_CFG_MAX, 100);
  // Messages render the bound from the constant: if a copy
  // hardcodes a diverging number, these substrings break.
  const bound = `0..=${sdk.EXECUTABLE_SEED_MAX}`;
  assert.throws(
    () => sdk.assertExecutableSeed(65536n),
    (error) =>
      error instanceof SaiakeraInputError &&
      error.code === "seed_out_of_range" &&
      error.message.includes("seed 65536 exceeds the v1 executable range") &&
      error.message.split(bound).length - 1 === 2 &&
      error.message.endsWith("nothing was submitted"),
  );
  assert.throws(
    () => sdk.portraitRecipeRequest({ prompt: "p", model: "m", seed: 70000 }),
    (error) =>
      error instanceof SaiakeraInputError &&
      error.code === "comfy_recipe_invalid_request" &&
      error.message.includes("recipe parameters are invalid: seed 70000 exceeds") &&
      error.message.split(bound).length - 1 === 2,
  );
  assert.throws(
    () => sdk.portraitRecipeRequest({ prompt: "p", model: "m", width: 8193 }),
    (error) =>
      error.message.includes(
        `width and height must be within ${sdk.COMFY_IMAGE_MIN_DIMENSION_PX}..=${sdk.COMFY_IMAGE_MAX_DIMENSION_PX} pixels`,
      ),
  );
  assert.throws(
    () => sdk.portraitRecipeRequest({ prompt: "p", model: "m", cfg: 100.5 }),
    (error) =>
      error.message.includes(
        `cfg must be a finite value within ${sdk.COMFY_CFG_MIN}..=${sdk.COMFY_CFG_MAX}`,
      ),
  );
  // Boundaries still pass (characterization, unchanged).
  assert.equal(sdk.assertExecutableSeed(sdk.EXECUTABLE_SEED_MAX), sdk.EXECUTABLE_SEED_MAX);
  const atBounds = sdk.portraitRecipeRequest({
    prompt: "p",
    model: "m",
    seed: 65535,
    width: 16,
    height: 8192,
    cfg: 100,
  });
  assert.equal(atBounds.width, 16);
  assert.equal(atBounds.height, 8192);
});

// SAI-252: the generative seed is its own job-input field,
// separate from the cinematic frame. `submitJob` sends
// `--frame` and `--seed` independently (frame=24 with
// seed=65535 is valid; seed=65536 refuses before any transport
// run), and a job view carrying `"seed"` reads it back as a
// number beside — never through — its frame, while a legacy
// view without the field stays seedless.
test("job seed field is separate from frame on the wire (SAI-252)", async () => {
  const wire = (input) => ({
    schema: "saiakera.jobs-report.v1",
    job_id: "job-1",
    base_id: "base-1",
    project_id: "project-1",
    state: "complete",
    generation: 1,
    owner: "local-owner",
    idempotency_key: "k252",
    base_revision: "rev",
    backend: "comfy-image-v1+wf-x-mt-y",
    input,
    input_digest: "d".repeat(64),
    quota: { cantidad: 1, unidad: "frames" },
    expires_on: "2026-12-31",
    history: [],
  });
  const runs = [];
  let current = wire({ frame: 24, count: 4, fps: 64, end_cm: 64, seed: 65535 });
  const client = createSaiakeraClient({
    jobsDir: "jobs-dir",
    transport: {
      async run(request) {
        runs.push(request.args);
        return {
          exitCode: 0,
          stdout: JSON.stringify(
            request.args[1] === "status" ? current : { job: current, created: true },
          ),
          stderr: "",
        };
      },
    },
  });
  const submission = (seed) => ({
    idempotencyKey: "k252",
    baseRevision: "rev",
    backend: "comfy-image-v1+wf-x-mt-y",
    input: { frame: 24, count: 4, fps: 64, endCm: 64, seed },
    quota: { amount: 1, unit: "frames" },
    expiresOn: "2026-12-31",
  });
  const submitted = await client.submitJob(submission(65535));
  assert.ok(runs[0].includes("--frame=24"), "cinematic frame travels untouched");
  assert.ok(runs[0].includes("--seed=65535"), "generative seed travels in its own flag");
  assert.equal(submitted.job.input.frame, 24);
  assert.equal(submitted.job.input.seed, 65535, "seed reads back beside frame, exact");
  const before = runs.length;
  await assert.rejects(
    client.submitJob(submission(65536)),
    (error) => error instanceof SaiakeraInputError && error.code === "seed_out_of_range",
    "seed above the v1 field bound refuses whole",
  );
  assert.equal(runs.length, before, "refused with zero transport runs");
  current = wire({ frame: 42, count: 4, fps: 64, end_cm: 64 });
  const legacy = await client.jobStatus("job-1");
  assert.equal(legacy.input.frame, 42);
  assert.equal(legacy.input.seed, undefined, "legacy view stays seedless on the wire");
});

// SAI-260: job inputs are a discriminated union. A media
// submission sends only media flags (steps/width/height/seed,
// never frame/count/fps/end-cm) and a media view parses by
// kind into widthPx/heightPx; a cinematic submission sends
// only view-clock flags and parses with kind "cinematic".
// The legacy flat forms keep reading exactly as before
// (covered by the SAI-252 test above).
test("job input union: media and cinematic domains travel separately (SAI-260)", async () => {
  const wire = (input) => ({
    schema: "saiakera.jobs-report.v1",
    job_id: "job-260",
    base_id: "base-260",
    project_id: "project-260",
    state: "accepted",
    generation: 0,
    owner: "local-owner",
    idempotency_key: "k260",
    base_revision: "rev",
    backend: "fake-render-v1",
    input,
    input_digest: "d".repeat(64),
    quota: { cantidad: 1, unidad: "frames" },
    expires_on: "2026-12-31",
    history: [],
  });
  const runs = [];
  let current = wire({ kind: "media", seed: 42, steps: 20, width_px: 512, height_px: 512 });
  const client = createSaiakeraClient({
    jobsDir: "jobs-dir",
    transport: {
      async run(request) {
        runs.push(request.args);
        return {
          exitCode: 0,
          stdout: JSON.stringify(
            request.args[1] === "status" ? current : { job: current, created: true },
          ),
          stderr: "",
        };
      },
    },
  });
  const mediaView = await client.jobStatus("job-260");
  assert.deepEqual(mediaView.input, {
    kind: "media",
    seed: 42,
    steps: 20,
    widthPx: 512,
    heightPx: 512,
  });
  current = wire({ kind: "cinematic", frame: 72, count: 960, fps: 24, end_cm: 550 });
  const cinematicView = await client.jobStatus("job-260");
  assert.deepEqual(cinematicView.input, {
    kind: "cinematic",
    frame: 72,
    count: 960,
    fps: 24,
    endCm: 550,
  });

  const base = {
    idempotencyKey: "k260",
    baseRevision: "rev",
    backend: "fake-render-v1",
    quota: { amount: 1, unit: "frames" },
    expiresOn: "2026-12-31",
  };
  await client.submitJob({
    ...base,
    input: { kind: "media", seed: 42, steps: 20, widthPx: 512, heightPx: 512 },
  });
  const mediaArgs = runs.at(-1);
  for (const flag of ["--steps=20", "--width=512", "--height=512", "--seed=42"]) {
    assert.ok(mediaArgs.includes(flag), `media flag ${flag} sent`);
  }
  for (const flag of ["--frame=72", "--count=", "--fps=", "--end-cm="]) {
    assert.ok(
      !mediaArgs.some((arg) => arg.startsWith(flag)),
      `no cinematic flag ${flag} on the media route`,
    );
  }
  await client.submitJob({
    ...base,
    input: { kind: "cinematic", frame: 72, count: 960, fps: 24, endCm: 550 },
  });
  const cinematicArgs = runs.at(-1);
  assert.ok(cinematicArgs.includes("--frame=72"));
  assert.ok(!cinematicArgs.some((arg) => arg.startsWith("--seed=")), "cinematic carries no seed");
  assert.ok(!cinematicArgs.some((arg) => arg.startsWith("--steps=")), "cinematic carries no steps");

  const before = runs.length;
  await assert.rejects(
    client.submitJob({
      ...base,
      input: { kind: "media", seed: 65536, steps: 20, widthPx: 512, heightPx: 512 },
    }),
    (error) => error instanceof SaiakeraInputError && error.code === "seed_out_of_range",
    "media seed above the v1 bound refuses whole",
  );
  assert.equal(runs.length, before, "refused with zero transport runs");
});

test("comfy builder runtime validation mirrors Rust codes with zero execution (AC3)", () => {
  let runs = 0;
  const client = createSaiakeraClient({
    transport: {
      async run() {
        runs += 1;
        return { exitCode: 0, stdout: "{}", stderr: "" };
      },
    },
  });
  void client; // the builder never reaches the transport at all
  const b = sdk.ComfyGraphBuilder.fromBindings().addNode("4", "CheckpointLoaderSimple", {
    ckpt_name: "pinned.safetensors",
  });
  const codeIs = (code) => (error) => error instanceof SaiakeraInputError && error.code === code;
  assert.throws(
    () => b.addNode("6", "CLIPTextEncode", { text: "x", clip: b.node("4").output("model") }),
    codeIs("comfy_prompt_type_mismatch"),
  );
  assert.throws(
    () => b.addNode("6", "CLIPTextEncode", { text: "x", clip: "4" }),
    codeIs("comfy_prompt_type_mismatch"),
    "a JS caller bypassing the types still refuses at runtime",
  );
  assert.throws(
    () => b.addNode("4", "CLIPTextEncode", { text: "x", clip: b.node("4").output("clip") }),
    codeIs("comfy_graph_duplicate_node"),
  );
  assert.throws(
    () => sdk.ComfyGraphBuilder.fromBindings().addNodeDynamic("1", "NoSuchNode", {}),
    codeIs("comfy_prompt_unknown_node"),
  );
  const foreign = sdk.ComfyGraphBuilder.fromBindings()
    .addNode("9", "CheckpointLoaderSimple", { ckpt_name: "pinned.safetensors" })
    .node("9")
    .output("clip");
  assert.throws(
    () => b.addNode("6", "CLIPTextEncode", { text: "x", clip: foreign }),
    codeIs("comfy_prompt_dangling_reference"),
  );
  const partial = sdk.ComfyGraphBuilder.fromBindings().addNodeDynamic("3", "KSampler", { seed: 1n });
  assert.throws(() => partial.build(), codeIs("comfy_prompt_missing_input"));
  assert.throws(
    () => sdk.textToImageGraph({ prompt: "x", model: "uncataloged.safetensors", seed: 1n }),
    codeIs("comfy_prompt_type_mismatch"),
  );
  assert.equal(runs, 0, "authoring executed nothing: zero transport runs");
});

// SAI-228 AC4 (mock leg): the clean consumer surface maps to
// the Rust contracts exactly — validate by path, submit by
// stdin graph — and the example runs against dist alone.
test("comfyValidatePrompt and comfySubmitImage map to the Rust CLI contracts (AC4)", async () => {
  const runs = [];
  const report = {
    schema: "saiakera.comfy-prompt-validation.v1",
    catalog_revision: "r".repeat(64),
    workflow_digest: "d".repeat(64),
    valid: true,
    requirements: {
      schema: "saiakera.comfy-graph-requirements.v1",
      catalog_revision: "r".repeat(64),
      nodes: [],
    },
  };
  const job = {
    schema: "saiakera.jobs-report.v1",
    job_id: "job-1",
    base_id: "base-1",
    project_id: "project-1",
    state: "complete",
    generation: 1,
    owner: "local-owner",
    idempotency_key: "k1",
    base_revision: "rev",
    backend: "comfy-image-v1+wf-x-mt-y",
    input: { frame: 42, count: 4, fps: 64, end_cm: 64 },
    input_digest: "d".repeat(64),
    quota: { cantidad: 1, unidad: "frames" },
    expires_on: "2026-12-31",
    history: [],
  };
  const transport = {
    async run(request) {
      runs.push(request);
      const isValidate = request.args[1] === "prompt";
      return {
        exitCode: 0,
        stdout: JSON.stringify(
          isValidate
            ? report
            : { job, created: true, rendered: true, receipt: undefined },
        ),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport });
  const validated = await client.comfyValidatePrompt("workflow.json", {
    expectedRevision: "a".repeat(64),
    endpoint: "http://127.0.0.1:8188",
  });
  assert.equal(validated.valid, true);
  assert.deepEqual(runs[0].args, [
    "media",
    "prompt",
    "validate",
    "workflow.json",
    `--expected-revision=${"a".repeat(64)}`,
    "--endpoint=http://127.0.0.1:8188",
  ]);
  const graph = sdk.textToImageGraph({
    prompt: "a red cube",
    model: "pinned.safetensors",
    seed: 42n,
    steps: 4,
    cfg: 7,
    width: 64,
    height: 64,
  });
  const submitted = await client.comfySubmitImage(
    {
      workflowJson: graph.workflowJson(),
      prompt: "a red cube",
      model: "pinned.safetensors",
      seed: 42n,
      steps: 4,
      cfg: 7,
      width: 64,
      height: 64,
      idempotencyKey: "k1",
      expiresOn: "2026-12-31",
    },
    { jobsDir: "/tmp/comfy-store", endpoint: "http://127.0.0.1:8188" },
  );
  assert.equal(submitted.job.jobId, "job-1");
  assert.equal(runs[1].stdin, graph.workflowJson(), "the exact graph document travels on stdin");
  assert.ok(runs[1].args.includes("--workflow=-"));
  assert.ok(runs[1].args.includes("--seed=42"));
  assert.ok(runs[1].args.includes("--endpoint=http://127.0.0.1:8188"));
  assert.equal(runs.length, 2, "one domain call is one transport run");
});

test("comfy bindings regenerate byte-for-byte from the pinned observation (AC1)", () => {
  const script = join(PACKAGE_ROOT, "scripts", "generate-comfy-bindings.mjs");
  const out = spawnSync(process.execPath, [script, "--check"], {
    cwd: PACKAGE_ROOT,
    encoding: "utf8",
  });
  assert.equal(out.status, 0, `${out.stdout}\n${out.stderr}`);
  assert.match(out.stdout, /comfy bindings check PASS/);
});

test("clean consumer example builds a typed graph from dist alone (AC4)", () => {
  const example = join(PACKAGE_ROOT, "examples", "comfy-workflow.mjs");
  const out = spawnSync(process.execPath, [example], {
    cwd: PACKAGE_ROOT,
    encoding: "utf8",
  });
  assert.equal(out.status, 0, `${out.stdout}\n${out.stderr}`);
  const document = JSON.parse(out.stdout);
  assert.equal(document.catalogRevision, sdk.COMFY_CATALOG_REVISION);
  assert.equal(document.manualNodes, 2);
  assert.deepEqual(document.requirements.models, [
    { name: "pinned.safetensors", status: "declared" },
  ]);
  assert.equal(document.workflow["4"].inputs.ckpt_name, "pinned.safetensors");
  assert.equal(document.workflow["3"].inputs.seed, 42);
});

test("comfyValidatePrompt reaches Rust and refuses an absent endpoint (real binary)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (SAIKERA_BIN or cargo metadata)");
    return;
  }
  const probe = createServer();
  await new Promise((resolve) => probe.listen(0, "127.0.0.1", resolve));
  const deadPort = probe.address().port;
  await new Promise((resolve) => probe.close(resolve));
  const dir = tempDir("sai228-");
  try {
    const path = join(dir, "graph.json");
    writeFileSync(
      path,
      JSON.stringify({ "1": { class_type: "KSampler", inputs: {} } }),
    );
    const client = createSaiakeraClient({ binaryPath: BINARY });
    await assert.rejects(
      client.comfyValidatePrompt(path, { endpoint: `http://127.0.0.1:${deadPort}` }),
      (error) => error instanceof SaiakeraInputError && error.code === "comfy_backend_unavailable",
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// SAI-229: blueprint import/compose. Pure TS mirrors Rust
// conversion (widgets in served order, reroutes, subgraph
// expansion, explicit ports); the CLI client methods map to
// the Rust contracts; authoring executes nothing.
function pinnedSchemaSet() {
  const document = JSON.parse(
    readFileSync(join(PACKAGE_ROOT, "fixtures", "comfy-object-info.json"), "utf8"),
  );
  return sdk.comfySchemaSetFromObjectInfo(sdk.COMFY_CATALOG_REVISION, document);
}

function readFixture(name) {
  return JSON.parse(readFileSync(join(PACKAGE_ROOT, "fixtures", name), "utf8"));
}

test("blueprint visual import compiles widgets, reroutes and preserved source (AC1/AC3/AC5)", () => {
  const schemas = pinnedSchemaSet();
  const source = readFixture("comfy-visual-workflow.json");
  const blueprint = sdk.importVisualWorkflow(source, schemas);
  assert.equal(blueprint.schema, "saiakera.comfy-blueprint.v1");
  assert.equal(blueprint.source_kind, "visual_workflow");
  assert.deepEqual(blueprint.source, source, "source preserved verbatim");
  const prompt = blueprint.prompt;
  assert.equal(prompt["4"].inputs.ckpt_name, "pinned.safetensors");
  assert.equal(prompt["6"].inputs.text, "a red cube");
  assert.equal(prompt["3"].inputs.seed, 42);
  assert.deepEqual(prompt["3"].inputs.positive, ["6", 0]);
  assert.deepEqual(prompt["9"].inputs.images, ["8", 0], "reroute expanded away");
  assert.equal(prompt["10"], undefined);
  assert.equal(Object.keys(prompt).length, 7);
  assert.ok(
    blueprint.diagnostics.some(
      (diag) => diag.code === "comfy_blueprint_frontend_field" && diag.field === "control_after_generate",
    ),
    "seed control widget classified, never silent",
  );
  assert.ok(
    blueprint.diagnostics.some(
      (diag) => diag.code === "comfy_blueprint_frontend_field" && diag.field === "groups",
    ),
  );
  assert.ok(
    blueprint.requirements.models.some(
      (model) => model.name === "pinned.safetensors" && model.status === "declared",
    ),
  );
  assert.ok(blueprint.ports.some((port) => port.name === "4.model" && port.port_type === "MODEL"));
  // Caller mutation after import cannot reach the record.
  source.nodes[0].widgets_values[0] = "mutated.safetensors";
  assert.equal(blueprint.source.nodes[0].widgets_values[0], "pinned.safetensors");
});

test("blueprint subgraph import expands the instance and promoted widget (AC1)", () => {
  const schemas = pinnedSchemaSet();
  const source = readFixture("comfy-blueprint.json");
  const blueprint = sdk.importVisualWorkflow(source, schemas);
  assert.deepEqual(blueprint.expanded_subgraphs, ["20"]);
  const prompt = blueprint.prompt;
  assert.equal(prompt["20"], undefined, "instance expanded away");
  assert.equal(prompt["20/2"].inputs.text, "a red cube", "promoted widget feeds inner encode");
  assert.deepEqual(prompt["20/2"].inputs.clip, ["20/1", 1]);
  assert.equal(prompt["20/4"].inputs.seed, 7);
  assert.deepEqual(prompt["20/4"].inputs.positive, ["20/2", 0]);
  assert.deepEqual(prompt["20/4"].inputs.negative, ["20/5", 0]);
  assert.deepEqual(prompt["21"].inputs.images, ["20/6", 0], "boundary output resolves to inner decode");
  assert.equal(prompt["21"].inputs.filename_prefix, "sai229-blueprint");
});

test("blueprint import rejects frontend-only behavior and widget mismatches (AC3)", () => {
  const schemas = pinnedSchemaSet();
  const codeIs = (code) => (error) => error instanceof SaiakeraInputError && error.code === code;
  const muted = readFixture("comfy-visual-workflow.json");
  muted.nodes[4].mode = 1;
  assert.throws(
    () => sdk.importVisualWorkflow(muted, schemas),
    codeIs("comfy_blueprint_frontend_unsupported"),
  );
  const shortWidgets = readFixture("comfy-visual-workflow.json");
  shortWidgets.nodes[4].widgets_values = [42, 20];
  assert.throws(
    () => sdk.importVisualWorkflow(shortWidgets, schemas),
    codeIs("comfy_blueprint_widget_mismatch"),
  );
  // Without a schema set, widgets cannot be mapped: refused,
  // never guessed (bindings order is alphabetical, not served).
  assert.throws(
    () => sdk.importVisualWorkflow(readFixture("comfy-visual-workflow.json")),
    codeIs("comfy_blueprint_widget_mismatch"),
  );
  assert.throws(
    () =>
      sdk.importApiPrompt({
        "6": { class_type: "CLIPTextEncode", inputs: { text: "x", clip: ["9", 1] } },
      }),
    codeIs("comfy_blueprint_dangling_reference"),
  );
});

test("blueprint compose rewires explicit ports under stable ids (AC2)", () => {
  const schemas = pinnedSchemaSet();
  const left = sdk.importApiPrompt(
    {
      "4": { class_type: "CheckpointLoaderSimple", inputs: { ckpt_name: "pinned.safetensors" } },
      "6": { class_type: "CLIPTextEncode", inputs: { text: "left prompt", clip: ["4", 1] } },
    },
    schemas,
  );
  const right = sdk.importApiPrompt(
    {
      "4": { class_type: "CheckpointLoaderSimple", inputs: { ckpt_name: "pinned.safetensors" } },
      "5": { class_type: "EmptyLatentImage", inputs: { width: 64, height: 64, batch_size: 1 } },
      "6": { class_type: "CLIPTextEncode", inputs: { text: "right prompt", clip: ["4", 1] } },
      "7": { class_type: "CLIPTextEncode", inputs: { text: "blurry", clip: ["4", 1] } },
      "3": {
        class_type: "KSampler",
        inputs: {
          seed: 42, steps: 4, cfg: 7, sampler_name: "euler", scheduler: "normal",
          denoise: 1, model: ["4", 0], positive: ["6", 0], negative: ["7", 0],
          latent_image: ["5", 0],
        },
      },
      "8": { class_type: "VAEDecode", inputs: { samples: ["3", 0], vae: ["4", 2] } },
      "9": { class_type: "SaveImage", inputs: { filename_prefix: "saiakera", images: ["8", 0] } },
    },
    schemas,
  );
  assert.equal(left.source_kind, "api_prompt");
  const connection = {
    from_fragment: "left",
    from_port: "6#0",
    to_fragment: "right",
    to_node_id: "3",
    to_input: "positive",
  };
  const composed = sdk.composeBlueprints("left", left, "right", right, [connection], schemas);
  assert.equal(composed.schema, "saiakera.comfy-blueprint-composition.v1");
  assert.deepEqual(composed.prompt["right/3"].inputs.positive, ["left/6", 0]);
  assert.deepEqual(composed.prompt["right/6"].inputs.clip, ["right/4", 1]);
  assert.ok(
    composed.id_map.some(
      (entry) => entry.fragment === "left" && entry.original_id === "6" && entry.composed_id === "left/6",
    ),
  );
  assert.equal(composed.sources.length, 2);
  assert.deepEqual(composed.sources[0].source, left.source, "fragment source retained");
  assert.deepEqual(composed.connections, [connection]);
  assert.ok(JSON.parse(sdk.blueprintPromptJson(composed))["right/3"]);
  const codeIs = (code) => (error) => error instanceof SaiakeraInputError && error.code === code;
  assert.throws(
    () =>
      sdk.composeBlueprints("left", left, "right", right, [{ ...connection, from_port: "6.nope" }], schemas),
    codeIs("comfy_blueprint_port_unknown"),
  );
  assert.throws(
    () => sdk.composeBlueprints("left", left, "right", right, [connection, connection], schemas),
    codeIs("comfy_blueprint_connection_invalid"),
  );
});

test("comfyBlueprintImport and comfyBlueprintCompose map to the Rust CLI contracts (AC2/AC4)", async () => {
  const runs = [];
  const blueprintRecord = {
    schema: "saiakera.comfy-blueprint.v1",
    source_kind: "visual_workflow",
    source_digest: "a".repeat(64),
    source: { nodes: [] },
    catalog_revision: "r".repeat(64),
    prompt: {},
    workflow_digest: "b".repeat(64),
    ports: [],
    requirements: {
      schema: "saiakera.comfy-graph-requirements.v1",
      catalog_revision: "r".repeat(64),
      nodes: [],
    },
  };
  const composedRecord = {
    schema: "saiakera.comfy-blueprint-composition.v1",
    catalog_revision: "r".repeat(64),
    prompt: {},
    workflow_digest: "c".repeat(64),
    sources: [],
    id_map: [],
    ports: [],
    requirements: blueprintRecord.requirements,
  };
  const client = createSaiakeraClient({
    transport: {
      async run(request) {
        runs.push(request);
        const payload = request.args[1] === "blueprint" && request.args[2] === "compose"
          ? composedRecord
          : blueprintRecord;
        return { exitCode: 0, stdout: JSON.stringify(payload), stderr: "" };
      },
    },
  });
  const imported = await client.comfyBlueprintImport("/tmp/workflow.json", {
    kind: "visual",
    catalogPath: "/tmp/object-info.json",
    expectedRevision: "r".repeat(64),
  });
  assert.equal(imported.source_digest, "a".repeat(64), "Rust digest travels verbatim");
  assert.deepEqual(runs[0].args, [
    "media", "blueprint", "import", "/tmp/workflow.json",
    "--kind=visual", "--catalog=/tmp/object-info.json",
    `--expected-revision=${"r".repeat(64)}`,
  ]);
  const composed = await client.comfyBlueprintCompose("/tmp/left.json", "/tmp/right.json", {
    names: ["left", "right"],
    connections: [
      {
        from_fragment: "left",
        from_port: "6#0",
        to_fragment: "right",
        to_node_id: "3",
        to_input: "positive",
      },
    ],
    catalogNone: true,
  });
  assert.equal(composed.schema, "saiakera.comfy-blueprint-composition.v1");
  assert.ok(runs[1].args.includes("--names=left,right"));
  assert.ok(runs[1].args.includes("--connect=left:6#0>right:3.positive"));
  assert.ok(runs[1].args.includes("--catalog=none"));
  assert.equal(runs.length, 2, "one domain call is one transport run");
});

test("clean consumer example imports a blueprint from dist alone (AC4)", () => {
  const example = join(PACKAGE_ROOT, "examples", "comfy-blueprint.mjs");
  const out = spawnSync(process.execPath, [example], {
    cwd: PACKAGE_ROOT,
    encoding: "utf8",
  });
  assert.equal(out.status, 0, `${out.stdout}\n${out.stderr}`);
  const document = JSON.parse(out.stdout);
  assert.deepEqual(document.expandedSubgraphs, ["20"]);
  assert.equal(document.innerText, "a red cube");
  assert.deepEqual(document.saveInputs.images, ["20/6", 0]);
});

// SAI-231: versioned media recipes. The pure helper mirrors
// Rust's published defaults/codes; the client methods map
// one-to-one to `media recipe describe|plan|run`; the real
// binary legs prove the identical reports and the
// pre-effect stale refusal.
test("portraitRecipeRequest resolves Rust defaults and refuses invalid typed inputs (AC1)", () => {
  const resolved = sdk.portraitRecipeRequest({
    prompt: "portrait of a lighthouse keeper at dawn",
    model: "pinned.safetensors",
  });
  assert.deepEqual(resolved, {
    prompt: "portrait of a lighthouse keeper at dawn",
    model: "pinned.safetensors",
    negativePrompt: "",
    seed: 42,
    steps: 20,
    cfg: 7,
    width: 512,
    height: 512,
    authorized: [],
  });
  const explicit = sdk.portraitRecipeRequest({
    prompt: "a portrait",
    model: "pinned.safetensors",
    seed: 7,
    authorized: ["KSampler"],
    runtimeLockDigest: "f".repeat(64),
  });
  assert.equal(explicit.seed, 7);
  assert.deepEqual(explicit.authorized, ["KSampler"]);
  assert.equal(explicit.runtimeLockDigest, "f".repeat(64));
  const codeIs = (code) => (error) =>
    error instanceof SaiakeraInputError && error.code === code;
  assert.throws(
    () => sdk.portraitRecipeRequest({ prompt: "  ", model: "pinned.safetensors" }),
    codeIs("comfy_recipe_invalid_request"),
  );
  assert.throws(
    () => sdk.portraitRecipeRequest({ prompt: "a portrait", model: "" }),
    codeIs("comfy_recipe_invalid_request"),
  );
  assert.throws(
    () =>
      sdk.portraitRecipeRequest({
        prompt: "a portrait",
        model: "pinned.safetensors",
        seed: 70000,
      }),
    codeIs("comfy_recipe_invalid_request"),
  );
  assert.throws(
    () =>
      sdk.portraitRecipeRequest({
        prompt: "a portrait",
        model: "pinned.safetensors",
        width: 8,
      }),
    codeIs("comfy_recipe_invalid_request"),
  );
});

test("comfyRecipeDescribe/Plan/Run map to the Rust CLI contracts (AC2/AC3)", async () => {
  const runs = [];
  const describeReport = {
    schema: "saiakera.comfy-media-recipe-describe.v1",
    recipe: {
      schema: "saiakera.comfy-media-recipe.v1",
      recipe_id: "character-portrait",
      recipe_version: "1",
      capability: "comfy-image-v1",
      summary: "fixture",
      inputs: [],
      outputs: [],
      workflow: {},
      workflow_digest: "d".repeat(64),
      requirements: {
        schema: "saiakera.comfy-graph-requirements.v1",
        catalog_revision: "",
        nodes: [],
      },
    },
    catalog_revision: "",
    readiness: { status: "unknown", reasons: ["catalog snapshot not observed"] },
  };
  const planReport = {
    schema: "saiakera.comfy-recipe-plan.v1",
    recipe_id: "character-portrait",
    recipe_version: "1",
    capability: "comfy-image-v1",
    prompt: "portrait of a lighthouse keeper at dawn",
    negative_prompt: "",
    model: "pinned.safetensors",
    seed: 7,
    steps: 20,
    cfg: 7,
    width: 512,
    height: 512,
    workflow: {},
    template_digest: "d".repeat(64),
    workflow_digest: "e".repeat(64),
    catalog_revision: "",
    requirements: {
      schema: "saiakera.comfy-graph-requirements.v1",
      catalog_revision: "",
      nodes: [],
    },
    authorized: ["KSampler"],
    plan_digest: "f".repeat(64),
  };
  const job = {
    schema: "saiakera.jobs-report.v1",
    job_id: "job-1",
    base_id: "base-1",
    project_id: "project-1",
    state: "complete",
    generation: 1,
    owner: "local-owner",
    idempotency_key: "k1",
    base_revision: "rev",
    backend: "comfy-image-v1+wf-x-mt-y",
    input: { frame: 7, count: 20, fps: 512, end_cm: 512 },
    input_digest: "d".repeat(64),
    quota: { cantidad: 1, unidad: "frames" },
    expires_on: "2026-12-31",
    history: [],
  };
  const transport = {
    async run(request) {
      runs.push(request.args);
      const sub = request.args[2];
      if (sub === "describe") {
        return { exitCode: 0, stdout: JSON.stringify(describeReport), stderr: "" };
      }
      if (sub === "plan") {
        return { exitCode: 0, stdout: JSON.stringify(planReport), stderr: "" };
      }
      return {
        exitCode: 0,
        stdout: JSON.stringify({
          recipe: {
            schema: "saiakera.comfy-recipe-plan.v1",
            recipe_id: "character-portrait",
            recipe_version: "1",
            capability: "comfy-image-v1",
            plan_digest: "f".repeat(64),
          },
          job,
          created: true,
          rendered: true,
          comfy: { prompt_id: "prompt-1" },
        }),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport });
  const described = await client.comfyRecipeDescribe({
    catalogNone: true,
    model: "pinned.safetensors",
  });
  assert.equal(described.recipe.capability, "comfy-image-v1");
  assert.equal(described.recipe.recipe_id, "character-portrait");
  assert.deepEqual(runs[0], [
    "media",
    "recipe",
    "describe",
    "--model=pinned.safetensors",
    "--catalog=none",
  ]);
  const request = sdk.portraitRecipeRequest({
    prompt: "portrait of a lighthouse keeper at dawn",
    model: "pinned.safetensors",
    seed: 7,
    authorized: ["KSampler"],
  });
  const plan = await client.comfyRecipePlan(request, { catalogNone: true });
  assert.equal(plan.plan_digest, "f".repeat(64));
  assert.ok(runs[1].includes("--prompt=portrait of a lighthouse keeper at dawn"));
  assert.ok(runs[1].includes("--seed=7"));
  assert.ok(runs[1].includes("--authorized=KSampler"));
  assert.ok(runs[1].includes("--catalog=none"));
  const ran = await client.comfyRecipeRun(
    "/tmp/portrait-plan.json",
    { idempotencyKey: "k1", expiresOn: "2026-12-31" },
    { jobsDir: "/tmp/recipe-store", catalogNone: true, authorized: ["KSampler"] },
  );
  assert.equal(ran.recipe.recipeId, "character-portrait");
  assert.equal(ran.recipe.capability, "comfy-image-v1");
  assert.equal(ran.job.jobId, "job-1");
  assert.equal(ran.comfy.prompt_id, "prompt-1");
  assert.ok(runs[2].includes("/tmp/portrait-plan.json"));
  assert.ok(runs[2].includes("--authorized=KSampler"));
  assert.equal(runs.length, 3, "one domain call is one transport run");

  const paidTransport = {
    async run() {
      return {
        exitCode: 1,
        stdout: "",
        stderr: JSON.stringify({
          error: {
            code: "comfy_recipe_paid_node_unauthorized",
            message: "paid node classes KSampler without explicit authorization",
            path: "authorized",
          },
        }),
      };
    },
  };
  const paidClient = createSaiakeraClient({ transport: paidTransport });
  await assert.rejects(
    paidClient.comfyRecipeRun(
      "/tmp/portrait-plan.json",
      { idempotencyKey: "k2", expiresOn: "2026-12-31" },
      { jobsDir: "/tmp/recipe-store", catalogNone: true },
    ),
    (error) =>
      error instanceof SaiakeraInputError &&
      error.code === "comfy_recipe_paid_node_unauthorized",
  );
});

test("comfyInstallPlan/Status map to the Rust CLI contracts (SAI-232)", async () => {
  const runs = [];
  const planReport = {
    schema: "saiakera.comfy-install-plan.v1",
    status: "degraded",
    read_only: true,
    network: false,
    plan_digest: "a".repeat(64),
    target_cache_dir: "/tmp/sai232-cache",
    sources: [],
    download_budget_bytes: 24000000000,
    disk_budget_bytes: 32000000000,
    accelerator: "nvidia-cuda12.6",
    python_series: "3.12",
    pinned_comfy_cli: "1.33.0",
    toolchain: [],
    required_nodes: ["KSampler"],
    platform: "linux-x86_64-gnu",
    unknowns: ["comfy-cli is missing"],
    counters: { tool_probes: 2, staging_writes: 0, new_world_samples: 0 },
  };
  const statusReport = {
    schema: "saiakera.comfy-install-status.v1",
    cache_dir: "/tmp/sai232-cache",
    platform: "linux-x86_64-gnu",
    installed: false,
    active_instance_id: null,
    active_version: null,
    generations: [],
    unknowns: [],
  };
  const transport = {
    async run(request) {
      runs.push(request.args);
      const sub = request.args[2];
      return {
        exitCode: 0,
        stdout: JSON.stringify(sub === "plan" ? planReport : statusReport),
        stderr: "",
      };
    },
  };
  const client = createSaiakeraClient({ transport });
  const plan = await client.comfyInstallPlan({
    cachePath: "/tmp/sai232-cache",
    comfyCliPath: "/opt/comfy",
    downloadBudgetBytes: 9000000000,
  });
  assert.equal(plan.schema, "saiakera.comfy-install-plan.v1");
  assert.equal(plan.pinned_comfy_cli, "1.33.0");
  assert.deepEqual(runs[0], [
    "media",
    "install",
    "plan",
    "--cache=/tmp/sai232-cache",
    "--comfy-cli=/opt/comfy",
    "--download-budget=9000000000",
  ]);
  const status = await client.comfyInstallStatus({ cachePath: "/tmp/sai232-cache" });
  assert.equal(status.installed, false);
  assert.deepEqual(runs[1], ["media", "install", "status", "--cache=/tmp/sai232-cache"]);
  assert.equal(runs.length, 2, "one domain call is one transport run");
  assert.equal(sdk.PINNED_COMFY_CLI_VERSION, "1.33.0");
});

test("mediaProvenance maps to provenance --summary (SAI-247)", async () => {
  const runs = [];
  const summary = {
    schema: "saiakera.media-provenance-summary.v1",
    artifact_digest: {
      status: "measured",
      value: "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881",
      source: "inspected_artifact_bytes",
    },
    cinematic_approval: false,
    bitwise_deterministic_claim: false,
  };
  const transport = {
    async run(request) {
      runs.push(request.args);
      return { exitCode: 0, stdout: JSON.stringify(summary), stderr: "" };
    },
  };
  const client = createSaiakeraClient({ transport });
  const reported = await client.mediaProvenance("artifact.png", {
    receiptPath: "receipt.json",
    visualStatus: "incomplete",
  });
  assert.equal(reported.schema, "saiakera.media-provenance-summary.v1");
  assert.equal(reported.artifact_digest.status, "measured");
  assert.deepEqual(runs[0], [
    "provenance",
    "artifact.png",
    "--summary",
    "--receipt=receipt.json",
    "--visual=incomplete",
  ]);
  assert.equal(runs.length, 1, "one domain call is one transport run");
});

test("mediaProvenance reaches Rust over the committed artifact (real binary, SAI-247)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (SAIKERA_BIN or cargo metadata)");
    return;
  }
  const evidencePng = join(PACKAGE_ROOT, "..", "..", "evidence", "sai225-comfy-real.png");
  if (!existsSync(evidencePng)) {
    t.skip("committed SAI-225 evidence artifact not present in this checkout");
    return;
  }
  const client = createSaiakeraClient({ binaryPath: BINARY });
  const summary = await client.mediaProvenance(evidencePng);
  assert.equal(summary.schema, "saiakera.media-provenance-summary.v1");
  assert.equal(
    summary.artifact_digest.value,
    "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881",
  );
  assert.equal(summary.artifact_digest.status, "measured");
  assert.equal(summary.embedded_status.value, "recovered");
  assert.equal(summary.cinematic_approval, false);
  assert.equal(summary.bitwise_deterministic_claim, false);
  const topic = await client.topic("media provenance artifact digest");
  const entry = (topic.results ?? []).find((r) => r.name === "media-provenance");
  assert.ok(entry, "topic names the provenance operation");
  assert.equal(entry.available, true);
});

test("mediaProvenance inspects two committed artifacts in one client session (SAI-255)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (SAIKERA_BIN or cargo metadata)");
    return;
  }
  const pngA = join(PACKAGE_ROOT, "..", "..", "evidence", "sai225-comfy-real.png");
  const pngB = join(PACKAGE_ROOT, "..", "..", "evidence", "sai232-comfy-real.png");
  if (!existsSync(pngA) || !existsSync(pngB)) {
    t.skip("committed SAI-225/SAI-232 evidence artifacts not present in this checkout");
    return;
  }
  const client = createSaiakeraClient({ binaryPath: BINARY });
  const summaryA = await client.mediaProvenance(pngA);
  const summaryB = await client.mediaProvenance(pngB);
  assert.equal(summaryA.schema, "saiakera.media-provenance-summary.v1");
  assert.equal(summaryB.schema, "saiakera.media-provenance-summary.v1");
  assert.equal(
    summaryA.artifact_digest.value,
    "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881",
  );
  assert.equal(
    summaryB.artifact_digest.value,
    "1b8b4c8be24adc135c8ef2593af030c3cad8b5fec5fba0754444b547ffd4ea50",
  );
  assert.equal(summaryA.artifact_digest.status, "measured");
  assert.equal(summaryB.artifact_digest.status, "measured");
  assert.equal(summaryA.embedded_status.value, "recovered");
  assert.equal(summaryB.embedded_status.value, "recovered");
  assert.equal(summaryA.cinematic_approval, false);
  assert.equal(summaryB.cinematic_approval, false);
  assert.notEqual(summaryA.report_digest, summaryB.report_digest);
});

test("comfyRecipeDescribe/Plan reach Rust and a tampered plan refuses before effects (real binary)", async (t) => {
  if (!BINARY) {
    t.skip("no saiakera binary resolvable (SAIKERA_BIN or cargo metadata)");
    return;
  }
  const dir = tempDir("sai231-");
  try {
    const client = createSaiakeraClient({ binaryPath: BINARY });
    const described = await client.comfyRecipeDescribe({ catalogNone: true });
    assert.equal(described.schema, "saiakera.comfy-media-recipe-describe.v1");
    assert.equal(described.recipe.recipe_id, "character-portrait");
    assert.equal(described.recipe.capability, "comfy-image-v1");
    assert.equal(described.readiness.status, "unknown");
    const catalogPath = join(PACKAGE_ROOT, "fixtures", "comfy-object-info.json");
    const request = sdk.portraitRecipeRequest({
      prompt: "portrait of a lighthouse keeper at dawn",
      model: "pinned.safetensors",
      seed: 7,
    });
    const plan = await client.comfyRecipePlan(request, { catalogPath });
    assert.equal(plan.schema, "saiakera.comfy-recipe-plan.v1");
    assert.equal(plan.catalog_revision.length, 64);
    assert.equal(
      plan.requirements.schema,
      "saiakera.comfy-graph-requirements.v1",
    );
    assert.equal(plan.workflow["4"].inputs.ckpt_name, "pinned.safetensors");
    // Exact wire numbers travel as decimal text (protectBigIntegers).
    assert.equal(String(plan.workflow["3"].inputs.seed), "7");
    await assert.rejects(
      client.comfyRecipePlan(
        sdk.portraitRecipeRequest({
          prompt: "portrait of a lighthouse keeper at dawn",
          model: "absent.safetensors",
        }),
        { catalogPath },
      ),
      (error) =>
        error instanceof SaiakeraInputError && error.code === "comfy_model_missing",
    );
    // The plan file is the exact CLI emission (a plan object
    // round-tripped through SDK JSON loses exact-number typing
    // and Rust refuses it at decode — declared in the client).
    const emitted = spawnSync(
      BINARY,
      [
        "media",
        "recipe",
        "plan",
        "--prompt=portrait of a lighthouse keeper at dawn",
        "--model=pinned.safetensors",
        "--seed=7",
        "--catalog=none",
      ],
      { encoding: "utf8" },
    );
    assert.equal(emitted.status, 0, `${emitted.stdout}\n${emitted.stderr}`);
    const planPath = join(dir, "plan.json");
    writeFileSync(
      planPath,
      emitted.stdout.replace(
        "portrait of a lighthouse keeper at dawn",
        "a tampered portrait request",
      ),
    );
    const storeDir = join(dir, "store");
    await assert.rejects(
      client.comfyRecipeRun(
        planPath,
        { idempotencyKey: "sdk-k1", expiresOn: "2026-12-31" },
        { jobsDir: storeDir, catalogNone: true },
      ),
      (error) =>
        error instanceof SaiakeraInputError &&
        error.code === "comfy_recipe_stale_plan",
    );
    assert.equal(
      existsSync(storeDir),
      false,
      "a refused run creates no store directory",
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("clean consumer example resolves a portrait recipe request from dist alone (AC4)", () => {
  const example = join(PACKAGE_ROOT, "examples", "comfy-recipe.mjs");
  const out = spawnSync(process.execPath, [example], {
    cwd: PACKAGE_ROOT,
    encoding: "utf8",
  });
  assert.equal(out.status, 0, `${out.stdout}\n${out.stderr}`);
  const document = JSON.parse(out.stdout);
  assert.equal(document.recipeId, "character-portrait");
  assert.equal(document.capability, "comfy-image-v1");
  assert.equal(document.request.seed, 7);
  assert.equal(document.request.model, "pinned.safetensors");
});
