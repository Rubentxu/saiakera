// Comfy node bindings generator (SAI-228 AC1).
//
// Reads one pinned observed `/object_info` document (the exact
// JSON a ComfyUI server answers; default
// `fixtures/comfy-object-info.json`, the SAI-227 snapshot
// extended to spell the approved built-in workflow's inputs)
// and emits `src/comfy-bindings.ts`: per-node input/output
// interfaces with raw server type strings preserved verbatim,
// plus the runtime schema table the workflow builder validates
// against. Nothing here is hand-maintained: regenerate and
// review the diff as a contract change when the observation
// moves to a new catalog revision.
//
//   node scripts/generate-comfy-bindings.mjs --revision <64-hex>
//   node scripts/generate-comfy-bindings.mjs --check
//
// `--revision` is the Rust-computed catalog revision of the
// fixture document (blake3 of its canonical encoding; obtain
// it with `saiakera media catalog search --endpoint=<server
// serving the fixture>`). `--check` regenerates with the
// revision recorded in the committed file and requires a
// byte-for-byte match, so drift fails loudly.

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const GENERATOR_VERSION = 1;

const PACKAGE_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_FIXTURE = join(PACKAGE_ROOT, "fixtures", "comfy-object-info.json");
const DEFAULT_OUT = join(PACKAGE_ROOT, "src", "comfy-bindings.ts");

const LINK_TYPES = new Set([
  "MODEL",
  "CLIP",
  "VAE",
  "LATENT",
  "IMAGE",
  "CONDITIONING",
  "MASK",
]);

const MODEL_SUFFIXES = [".safetensors", ".ckpt", ".gguf", ".pt", ".pth", ".bin", ".onnx"];

// Numeric inputs that bind through a `{{saiakera.*}}` sentinel
// at job submission also accept that typed sentinel here.
const NUMERIC_SENTINELS = new Map([
  ["seed", "seed"],
  ["steps", "steps"],
  ["cfg", "cfg"],
  ["width", "width"],
  ["height", "height"],
]);

function pascalCase(classType) {
  const cleaned = classType.replace(/[^A-Za-z0-9_]/g, "");
  return /^[A-Za-z_]/.test(cleaned) ? cleaned : `Node${cleaned}`;
}

function isModelChoice(values) {
  return values.some((value) =>
    MODEL_SUFFIXES.some((suffix) => value.toLowerCase().endsWith(suffix)),
  );
}

function inputHead(spec) {
  if (!Array.isArray(spec) || spec.length === 0) return { kind: "untyped" };
  const head = spec[0];
  if (Array.isArray(head)) return { kind: "choice", values: head };
  if (typeof head === "string") return { kind: "named", type: head };
  return { kind: "untyped" };
}

function describeNode(raw) {
  const sections = raw?.input && typeof raw.input === "object" ? raw.input : {};
  const inputs = [];
  for (const section of ["required", "optional"]) {
    const fields = sections[section];
    if (!fields || typeof fields !== "object") continue;
    for (const name of Object.keys(fields).sort()) {
      const head = inputHead(fields[name]);
      inputs.push({
        name,
        section,
        head,
        type:
          head.kind === "choice"
            ? "list"
            : head.kind === "named"
              ? head.type
              : "unknown",
        values:
          head.kind === "choice"
            ? head.values.filter((value) => typeof value === "string")
            : undefined,
      });
    }
  }
  const rawOutputs = Array.isArray(raw?.output) ? raw.output : [];
  const rawNames = Array.isArray(raw?.output_name) ? raw.output_name : [];
  const outputs = rawOutputs.map((entry, index) => ({
    name: typeof rawNames[index] === "string" ? rawNames[index] : undefined,
    type: typeof entry === "string" ? entry : "unknown",
  }));
  return {
    pythonModule:
      typeof raw?.python_module === "string" ? raw.python_module : undefined,
    inputs,
    outputs,
  };
}

function tsInputType(input) {
  const sentiment = NUMERIC_SENTINELS.get(input.name);
  const sentinel = sentiment ? ` | ComfySentinel<${JSON.stringify(sentiment)}>` : "";
  if (input.head.kind === "choice") {
    const literals = (input.values ?? [])
      .map((value) => JSON.stringify(value))
      .join(" | ");
    const modelSentinel =
      input.values !== undefined && isModelChoice(input.values)
        ? ` | ComfySentinel<"model">`
        : "";
    return `${literals || "string"}${modelSentinel}`;
  }
  if (input.head.kind !== "named") return "unknown";
  switch (input.head.type) {
    case "INT":
      return input.name === "seed"
        ? `Seed | ComfySentinel<"seed">`
        : `number${sentinel}`;
    case "FLOAT":
      return `number${sentinel}`;
    case "STRING":
      return "string";
    case "BOOLEAN":
      return "boolean";
    default:
      if (LINK_TYPES.has(input.head.type)) {
        return `ComfyPort<${JSON.stringify(input.head.type)}>`;
      }
      // Unknown custom type: a verbatim link or a verbatim
      // literal (custom value types such as ACME_WIDGET).
      return `ComfyPort<${JSON.stringify(input.head.type)}> | string | number | boolean`;
  }
}

function tsPropertyName(name) {
  return /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(name) ? name : JSON.stringify(name);
}

/**
 * Generate the full comfy-bindings.ts text from one observed
 * `/object_info` document and its Rust catalog revision.
 */
export function generateBindings(document, revision) {
  const classTypes = Object.keys(document).sort();
  const nodes = new Map(classTypes.map((id) => [id, describeNode(document[id])]));
  const blocks = [];

  blocks.push(
    [
      `/** Catalog revision of the pinned observation (blake3, Rust-computed). */`,
      `export const COMFY_CATALOG_REVISION = ${JSON.stringify(revision)};`,
      "",
      `/** Number of observed node classes in the pinned snapshot. */`,
      `export const COMFY_BINDINGS_NODE_COUNT = ${classTypes.length};`,
    ].join("\n"),
  );

  // Runtime schema table (the builder's authoritative specs).
  const tableLines = ["export const COMFY_NODE_SCHEMAS = {"];
  for (const classType of classTypes) {
    const node = nodes.get(classType);
    tableLines.push(`  ${JSON.stringify(classType)}: {`);
    tableLines.push(`    classType: ${JSON.stringify(classType)},`);
    if (node.pythonModule !== undefined) {
      tableLines.push(`    pythonModule: ${JSON.stringify(node.pythonModule)},`);
    }
    tableLines.push("    inputs: [");
    for (const input of node.inputs) {
      const values =
        input.values !== undefined && input.values.length > 0
          ? `, values: [${input.values.map((value) => JSON.stringify(value)).join(", ")}]`
          : "";
      tableLines.push(
        `      { name: ${JSON.stringify(input.name)}, section: ${JSON.stringify(input.section)}, type: ${JSON.stringify(input.type)}${values} },`,
      );
    }
    tableLines.push("    ],");
    tableLines.push("    outputs: [");
    for (const output of node.outputs) {
      const name =
        output.name !== undefined ? `name: ${JSON.stringify(output.name)}, ` : "";
      tableLines.push(`      { ${name}type: ${JSON.stringify(output.type)} },`);
    }
    tableLines.push("    ],");
    tableLines.push("  },");
  }
  tableLines.push("} as const;");
  blocks.push(tableLines.join("\n"));

  blocks.push(
    `/** Node class types spelled by the pinned observation. */\nexport type ComfyBoundClassType = keyof typeof COMFY_NODE_SCHEMAS;`,
  );

  // Per-node input/output interfaces and lookup maps.
  const inputMapLines = ["export interface ComfyNodeInputMap {"];
  const outputMapLines = ["export interface ComfyNodeOutputMap {"];
  const outputListMapLines = ["export interface ComfyNodeOutputListMap {"];
  for (const classType of classTypes) {
    const node = nodes.get(classType);
    const pascal = pascalCase(classType);
    const inputLines = [`export interface ${pascal}Inputs {`];
    for (const input of node.inputs) {
      const optional = input.section === "optional" ? "?" : "";
      inputLines.push(
        `  readonly ${tsPropertyName(input.name)}${optional}: ${tsInputType(input)};`,
      );
    }
    inputLines.push("}");
    blocks.push(inputLines.join("\n"));

    const namedOutputs = node.outputs.filter((output) => output.name !== undefined);
    if (namedOutputs.length > 0) {
      const outputLines = [`export interface ${pascal}Outputs {`];
      for (const output of namedOutputs) {
        outputLines.push(
          `  readonly ${tsPropertyName(output.name)}: ComfyPort<${JSON.stringify(output.type)}>;`,
        );
      }
      outputLines.push("}");
      blocks.push(outputLines.join("\n"));
    } else {
      blocks.push(`export type ${pascal}Outputs = Record<never, never>;`);
    }
    const list = node.outputs.map((output) => JSON.stringify(output.type)).join(", ");
    blocks.push(
      `export type ${pascal}OutputList = [${list}${node.outputs.length === 1 ? "," : ""}];`,
    );

    inputMapLines.push(`  ${JSON.stringify(classType)}: ${pascal}Inputs;`);
    outputMapLines.push(`  ${JSON.stringify(classType)}: ${pascal}Outputs;`);
    outputListMapLines.push(`  ${JSON.stringify(classType)}: ${pascal}OutputList;`);
  }
  inputMapLines.push("}");
  outputMapLines.push("}");
  outputListMapLines.push("}");
  blocks.push(inputMapLines.join("\n"));
  blocks.push(outputMapLines.join("\n"));
  blocks.push(outputListMapLines.join("\n"));

  const header = [
    "// GENERATED by scripts/generate-comfy-bindings.mjs — do not edit by hand.",
    "// Source: the pinned observed catalog in",
    "// `fixtures/comfy-object-info.json` under the Rust-computed",
    `// catalog revision recorded below (${classTypes.length} node classes).`,
    "// Regenerate with:",
    "//   node scripts/generate-comfy-bindings.mjs --revision <64-hex>",
    "// (`--check` verifies the committed file without writing.)",
    "// Compatibility action when --check fails: re-observe the",
    "// catalog, regenerate, review the diff as a contract change,",
    "// and update builder fixtures/tests that relied on the old shape.",
    "",
    'import type { Seed } from "./seed.js";',
    "",
    "/**",
    " * A named, typed output port of a composed graph node. The",
    " * type parameter is the raw server output type, verbatim",
    " * (unknown custom types included). Ports are created only",
    " * by workflow builder handles; a structural look-alike is",
    " * rejected by the builder at runtime.",
    " */",
    "export type ComfyPort<T extends string = string> = {",
    "  readonly nodeId: string;",
    "  readonly outputIndex: number;",
    "  readonly outputName?: string;",
    "  readonly type: T;",
    "};",
    "",
    "/**",
    " * A `{{saiakera.*}}` workflow sentinel bound at job",
    " * submission (SAI-225), admitted only where the generated",
    " * input type spells it. Authoring never executes it.",
    " */",
    "export type ComfySentinel<N extends string = string> = string & {",
    "  readonly __saiakeraSentinel: N;",
    "};",
    "",
  ].join("\n");
  return `${header}\n${blocks.join("\n\n")}\n`;
}

function readFlag(args, name) {
  const index = args.indexOf(name);
  return index === -1 ? undefined : args[index + 1];
}

function diffHint(expected, actual) {
  const a = expected.split("\n");
  const b = actual.split("\n");
  for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
    if (a[i] !== b[i]) {
      return `first difference at line ${i + 1}:\n  committed: ${a[i] ?? "<missing>"}\n  generated: ${b[i] ?? "<missing>"}`;
    }
  }
  return "files differ only in trailing whitespace";
}

function main(argv) {
  const args = argv.slice(2);
  const fixturePath = readFlag(args, "--fixture") ?? DEFAULT_FIXTURE;
  const outPath = readFlag(args, "--out") ?? DEFAULT_OUT;
  const document = JSON.parse(readFileSync(fixturePath, "utf8"));
  if (args.includes("--check")) {
    let committed;
    try {
      committed = readFileSync(outPath, "utf8");
    } catch {
      console.error(`FAIL committed bindings missing at ${outPath}; compatibility action: run node scripts/generate-comfy-bindings.mjs --revision <64-hex>`);
      process.exit(1);
    }
    const match = /COMFY_CATALOG_REVISION = "([0-9a-f]{64})"/.exec(committed);
    if (!match) {
      console.error("FAIL committed bindings record no catalog revision; compatibility action: regenerate with --revision <64-hex>");
      process.exit(1);
    }
    const regenerated = generateBindings(document, match[1]);
    if (regenerated !== committed) {
      console.error(`FAIL comfy bindings drift from the pinned observation: ${diffHint(committed, regenerated)}; compatibility action: review the diff as a contract change, update fixtures/tests, then re-run --check`);
      process.exit(1);
    }
    console.log(`comfy bindings check PASS revision=${match[1]} nodes=${Object.keys(document).length}`);
    return;
  }
  const revision = readFlag(args, "--revision");
  if (revision === undefined || !/^[0-9a-f]{64}$/.test(revision)) {
    console.error(
      "generate-comfy-bindings needs --revision <64 lowercase hex> (or --check); obtain it from `saiakera media catalog search --endpoint=<server serving the fixture>`",
    );
    process.exit(2);
  }
  const text = generateBindings(document, revision);
  writeFileSync(outPath, text);
  console.log(`generated ${outPath} (${Object.keys(document).length} node classes, revision ${revision})`);
}

const isMain =
  process.argv[1] !== undefined &&
  fileURLToPath(import.meta.url) === process.argv[1];
if (isMain) {
  main(process.argv);
}
