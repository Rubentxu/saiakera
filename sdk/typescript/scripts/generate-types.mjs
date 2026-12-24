// Schema-to-types generator (SAI-147 AC2/AC4).
//
// Reads the published schema map (`saiakera schema`, the exact
// values discovery::schema_values() plus the CLI note types
// publish) and emits src/generated.ts. Nothing here is
// hand-maintained: any contract change in Rust changes this
// output, and scripts/check-contracts.mjs fails until the SDK is
// regenerated and reviewed.
//
// Mapping (wire-faithful, no domain rules):
// - integer/number -> number, except format uint64/int64 -> string
//   (decimal wire text: a double cannot carry every u64; see
//   src/seed.ts for the exact codec);
// - string/boolean -> string/boolean; const/enum -> literal union;
// - $ref -> the emitted interface/type for that definition;
// - object -> interface with required/optional properties;
//   additionalProperties:false stays exact, a schema-valued
//   additionalProperties becomes an index signature;
// - anything unrecognised -> unknown (never guessed);
// - validation-limit constants (SAI-267): the executable
//   seed maximum from the published schema, the media
//   dimension/cfg bounds from capabilities limits — both
//   rendered, never hand-copied; a missing source fails.
//
// Usage:
//   node scripts/generate-types.mjs --binary /path/to/saiakera
//   node scripts/generate-types.mjs --schemas schemas.json --fingerprint <hex>

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const GENERATOR_VERSION = 2;

const PACKAGE_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

function pascalCase(key) {
  return key
    .split(/[^a-zA-Z0-9]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join("");
}

function titleOf(schema, key) {
  const raw = typeof schema?.title === "string" && schema.title ? schema.title : pascalCase(key);
  const cleaned = raw.replace(/[^a-zA-Z0-9_]/g, "");
  return cleaned.length > 0 && /^[A-Za-z_]/.test(cleaned) ? cleaned : pascalCase(key);
}

function docLine(description) {
  if (typeof description !== "string") return undefined;
  const first = description.split("\n")[0].trim().replace(/\*\//g, "* /");
  return first.length > 0 ? first : undefined;
}

/**
 * Media validation limits emitted as constants (SAI-267):
 * [generated name, capabilities-limits key]. Rust publishes
 * each value from the constant that enforces it
 * (`limits_value()` in discovery.rs); this generator only
 * renders it — a missing or non-numeric key fails generation
 * loudly instead of emitting a guessed bound. The
 * executable seed maximum is not in this list: it already
 * lives in the published job schema (see
 * `executableSeedMaxFromSchemas`).
 */
export const MEDIA_LIMIT_KEYS = [
  ["COMFY_IMAGE_MIN_DIMENSION_PX", "comfy_image_min_dimension_px"],
  ["COMFY_IMAGE_MAX_DIMENSION_PX", "comfy_image_max_dimension_px"],
  ["COMFY_CFG_MIN", "comfy_cfg_min"],
  ["COMFY_CFG_MAX", "comfy_cfg_max"],
];

/**
 * Largest executable seed the v1 job contract accepts, read
 * from the published schema map (SAI-267): the media job
 * input's `seed` is the transparent `ExecutableSeed` schema
 * (`format: "uint16"` inlined), so its `maximum` is the
 * canonical bound Rust enforces as `ExecutableSeed::MAX`.
 * Every `uint16`-bounded `seed` copy in the map must agree;
 * a missing or disagreeing bound fails generation instead
 * of emitting a guessed constant.
 */
export function executableSeedMaxFromSchemas(schemas) {
  const found = new Set();
  const visit = (node) => {
    if (node === null || typeof node !== "object") return;
    if (Array.isArray(node)) {
      for (const item of node) visit(item);
      return;
    }
    const seed = node.properties?.seed;
    if (
      seed !== null &&
      typeof seed === "object" &&
      seed.format === "uint16" &&
      typeof seed.maximum === "number"
    ) {
      found.add(seed.maximum);
    }
    for (const value of Object.values(node)) visit(value);
  };
  visit(schemas);
  if (found.size !== 1) {
    throw new Error(
      `executable seed bound: expected exactly one uint16 seed maximum in the schema map, found ${found.size === 0 ? "none" : [...found].join(", ")}`,
    );
  }
  return [...found][0];
}

function mediaLimitLines(limits) {
  const lines = [];
  for (const [exportName, key] of MEDIA_LIMIT_KEYS) {
    const value = limits?.[key];
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new Error(
        `media limit ${key}: expected a finite number in capabilities limits, got ${JSON.stringify(value)}`,
      );
    }
    lines.push(`export const ${exportName} = ${JSON.stringify(value)};`);
  }
  return lines;
}

/** Canonical JSON digest of the schema map (stable across runs). */
export function schemaDigest(schemas) {
  const keys = Object.keys(schemas).sort();
  const canonical = {};
  for (const key of keys) canonical[key] = schemas[key];
  return createHash("sha256").update(JSON.stringify(canonical)).digest("hex");
}

function buildNameMap(schemas) {
  // Main type per schema key, from its published title.
  const mainNames = new Map();
  for (const [key, schema] of Object.entries(schemas)) {
    mainNames.set(key, titleOf(schema, key));
  }
  // Count definition names across schemas: unique names stay bare
  // (ClockRangeRow reads naturally); colliding names (Interpolation
  // in film and modulos) get their schema-title prefix.
  const counts = new Map();
  for (const schema of Object.values(schemas)) {
    for (const defName of Object.keys(schema?.$defs ?? {})) {
      counts.set(defName, (counts.get(defName) ?? 0) + 1);
    }
  }
  const defNames = new Map(); // `${key}#${defName}` -> emitted name
  for (const [key, schema] of Object.entries(schemas)) {
    const prefix = mainNames.get(key);
    for (const defName of Object.keys(schema?.$defs ?? {})) {
      const emitted = counts.get(defName) > 1 ? `${prefix}${defName}` : defName;
      defNames.set(`${key}#${defName}`, emitted);
    }
  }
  return { mainNames, defNames };
}

function refTarget(ref) {
  const match = /^#\/\$defs\/(.+)$/.exec(ref);
  return match ? match[1] : undefined;
}

function schemaToTs(schema, ctx) {
  if (schema === null || typeof schema !== "object" || Array.isArray(schema)) {
    return "unknown";
  }
  if (typeof schema.$ref === "string") {
    const defName = refTarget(schema.$ref);
    const emitted = defName ? ctx.defNames.get(`${ctx.key}#${defName}`) : undefined;
    return emitted ?? "unknown";
  }
  if ("const" in schema) {
    return JSON.stringify(schema.const);
  }
  if (Array.isArray(schema.enum)) {
    return schema.enum.map((value) => JSON.stringify(value)).join(" | ") || "never";
  }
  for (const combinator of ["oneOf", "anyOf"]) {
    if (Array.isArray(schema[combinator]) && schema[combinator].length > 0) {
      return schema[combinator].map((sub) => schemaToTs(sub, ctx)).join(" | ");
    }
  }
  if (Array.isArray(schema.allOf) && schema.allOf.length > 0) {
    return schema.allOf.map((sub) => schemaToTs(sub, ctx)).join(" & ");
  }
  const type = schema.type;
  if (Array.isArray(type)) {
    // JSON Schema union form (`type: ["string", "null"]`).
    const member = (name) => {
      if (name === "null") return "null";
      if (name === "string") return "string";
      if (name === "boolean") return "boolean";
      if (name === "integer" || name === "number") {
        return schema.format === "uint64" || schema.format === "int64" ? "string" : "number";
      }
      if (name === "array") return "unknown[]";
      if (name === "object") return "Record<string, unknown>";
      return "unknown";
    };
    return type.map(member).join(" | ") || "unknown";
  }
  if (type === "array") {
    const item = schemaToTs(schema.items ?? {}, ctx);
    return item.includes(" ") && !item.startsWith("(") && !item.startsWith("{")
      ? `(${item})[]`
      : `${item}[]`;
  }
  if (type === "object" || schema.properties !== undefined) {
    return objectLiteral(schema, ctx);
  }
  if (type === "integer" || type === "number") {
    // 64-bit integers cross as decimal text: JSON numbers would
    // round through a double on the TypeScript side (AC5).
    return schema.format === "uint64" || schema.format === "int64" ? "string" : "number";
  }
  if (type === "string") return "string";
  if (type === "boolean") return "boolean";
  if (type === "null") return "null";
  return "unknown";
}

function objectLiteral(schema, ctx) {
  const properties = schema.properties ?? {};
  const required = new Set(Array.isArray(schema.required) ? schema.required : []);
  const lines = [];
  for (const [name, subSchema] of Object.entries(properties)) {
    const doc = docLine(subSchema?.description);
    if (doc) lines.push(`    /** ${doc} */`);
    const optional = required.has(name) ? "" : "?";
    const key = /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(name) ? name : JSON.stringify(name);
    lines.push(`    ${key}${optional}: ${schemaToTs(subSchema, ctx)};`);
  }
  const additional = schema.additionalProperties;
  if (additional !== undefined && additional !== false) {
    // With named properties present the index must be a supertype of
    // every property type; `unknown` is the only safe choice there.
    // Property-free maps keep their precise value type.
    const hasProperties = Object.keys(properties).length > 0;
    const valueType =
      hasProperties || additional === true ? "unknown" : schemaToTs(additional, ctx);
    lines.push(`    [key: string]: ${valueType};`);
  }
  if (lines.length === 0) return "Record<string, unknown>";
  return `{\n${lines.join("\n")}\n  }`;
}

function emitNamed(name, schema, ctx) {
  const doc = docLine(schema?.description);
  const header = doc ? `/** ${doc} */\n` : "";
  const isObject =
    schema?.type === "object" || schema?.properties !== undefined;
  if (isObject) {
    const body = objectLiteral(schema, ctx);
    if (body.startsWith("{")) {
      // Re-indent the literal as an interface body.
      const inner = body.slice(1, -1).replace(/^ {2}/gm, "");
      return `${header}export interface ${name} {${inner}}`;
    }
    return `${header}export type ${name} = ${body};`;
  }
  return `${header}export type ${name} = ${schemaToTs(schema, ctx)};`;
}

/**
 * Generate the full generated.ts text from a schema map.
 * `fingerprint` is the engine's discovery schema fingerprint
 * (capabilities.discovery.schema_fingerprint) at generation time.
 * `limits` (the capabilities limits vocabulary) supplies the
 * media validation constants (SAI-267); when omitted
 * (schemas-only generation) those constants are left out
 * and only the schema-derived seed bound is emitted.
 */
export function generateTypes(schemas, fingerprint, limits) {
  const { mainNames, defNames } = buildNameMap(schemas);
  const blocks = [];
  for (const key of Object.keys(schemas).sort()) {
    const schema = schemas[key];
    const ctx = { key, defNames };
    const defs = schema?.$defs ?? {};
    for (const defName of Object.keys(defs).sort()) {
      blocks.push(emitNamed(defNames.get(`${key}#${defName}`), defs[defName], ctx));
    }
    blocks.push(emitNamed(mainNames.get(key), schema, ctx));
  }
  const keys = Object.keys(schemas).sort();
  // SAI-267: shared validation limits, generated from the
  // canonical contracts — never hand-maintained literals.
  // The seed bound comes from the published schema maximum;
  // the dimension/cfg bounds come from capabilities limits
  // (published by Rust from its enforcing constants).
  const limitLines = [
    "/** Largest seed the v1 executable job input accepts; generated from the published job schema seed maximum (SAI-267). */",
    `export const EXECUTABLE_SEED_MAX: bigint = ${executableSeedMaxFromSchemas(schemas)}n;`,
    ...(limits === undefined
      ? []
      : [
          "/** Smallest comfy image dimension in pixels; generated from capabilities limits (SAI-267). */",
          ...mediaLimitLines(limits),
        ]),
  ];
  const header = [
    "// GENERATED by scripts/generate-types.mjs — do not edit by hand.",
    "// Source: the published schema map (`saiakera schema`) plus the",
    "// discovery schema fingerprint from `capabilities --json`.",
    `// schema_fingerprint: ${fingerprint ?? "unknown-at-generation"}`,
    `// schema_map_sha256: ${schemaDigest(schemas)}`,
    `// generator_version: ${GENERATOR_VERSION}`,
    "// Compatibility action when check-contracts.mjs fails: run",
    "// `node scripts/generate-types.mjs --binary <saiakera>`, review the",
    "// diff as a contract change, update fixtures/tests that relied on",
    "// the old shape, and only then commit the regenerated types.",
    "",
    `export const SCHEMA_KEYS = ${JSON.stringify(keys)} as const;`,
    "",
    ...limitLines,
    "",
  ].join("\n");
  return `${header}\n${blocks.join("\n\n")}\n`;
}

function readFlag(args, name) {
  const index = args.indexOf(name);
  if (index === -1) return undefined;
  return args[index + 1];
}

function runBinary(binary, args) {
  try {
    return execFileSync(binary, args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  } catch (error) {
    const stderr = error?.stderr ? String(error.stderr) : "";
    throw new Error(`could not run ${binary} ${args.join(" ")}: ${error.message}${stderr ? `\n${stderr}` : ""}`);
  }
}

function main(argv) {
  const args = argv.slice(2);
  const outPath = readFlag(args, "--out") ?? join(PACKAGE_ROOT, "src", "generated.ts");
  let schemas;
  let limits;
  let fingerprint = readFlag(args, "--fingerprint");
  const schemasPath = readFlag(args, "--schemas");
  const binary = readFlag(args, "--binary") ?? process.env.SAIKERA_BIN;
  if (schemasPath !== undefined) {
    schemas = JSON.parse(readFileSync(schemasPath, "utf8"));
  } else if (binary !== undefined) {
    schemas = JSON.parse(runBinary(binary, ["schema"]));
    const caps = JSON.parse(runBinary(binary, ["capabilities", "--json"]));
    limits = caps?.limits;
    if (fingerprint === undefined) {
      fingerprint = caps?.discovery?.schema_fingerprint;
    }
  } else {
    console.error(
      "generate-types needs --binary <saiakera> (or SAIKERA_BIN) or --schemas <file>; compatibility action: build saiakera first (cargo build --release --locked) and pass its binary path",
    );
    process.exit(2);
  }
  const text = generateTypes(schemas, fingerprint, limits);
  writeFileSync(outPath, text);
  console.log(`generated ${outPath} (${Object.keys(schemas).length} schemas, fingerprint ${fingerprint ?? "unknown"})`);
}

const isMain =
  process.argv[1] !== undefined &&
  fileURLToPath(import.meta.url) === process.argv[1];
if (isMain) {
  main(process.argv);
}
