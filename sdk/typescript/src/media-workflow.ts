// Typed Comfy workflow composition (SAI-228 AC1/AC3/AC5).
//
// A builder over observed node schemas composes immutable
// ComfyUI API graphs with named, typed ports — and nothing
// else: authoring never submits, polls or executes (AC3).
// Submission stays with the job contract (`comfySubmitImage`
// in client.ts, SAI-225); authoritative re-validation stays
// in Rust (`media prompt validate`, same diagnostics shape).
//
// Two schema sources feed the same runtime checks:
// - the generated bindings (`./comfy-bindings.js`, pinned to
//   one catalog revision): `ComfyGraphBuilder.fromBindings()`
//   gives compile-time input/output typing per node class;
// - live describe cards (`comfySchemaSetFromCards` over
//   SAI-227 reports): `addNodeDynamic` validates against the
//   observed revision the caller fetched.
// `addNodeRaw` is the explicit escape hatch for a class the
// schema set does not spell: the node is preserved verbatim
// and its requirements stay `unknown` (AC2/AC5), never guessed.
//
// Graph-level integer seeds are exact `bigint` (`Seed`):
// `workflowJson()` emits the raw decimal token, so
// 9007199254740993 never rounds through a double. The v1 job
// submission path still caps the seed in its own generative
// field (0..=65535, declared in client.ts; SAI-252) — validation
// and composition preserve u64; submission refuses beyond v1.

import { SaiakeraError, SaiakeraInputError } from "./errors.js";
import { Seed, seedFromNumber } from "./seed.js";
import {
  COMFY_CATALOG_REVISION,
  COMFY_NODE_SCHEMAS,
  type ComfyBoundClassType,
  type ComfyNodeInputMap,
  type ComfyNodeOutputListMap,
  type ComfyNodeOutputMap,
  type ComfyPort,
  type ComfySentinel,
} from "./comfy-bindings.js";
import type {
  ComfyCatalogDescribeReport,
  ComfyGraphRequirements,
  ComfyGraphRequirementsComfyGraphModelRequirement,
  ComfyGraphRequirementsComfyGraphNodeRequirement,
} from "./generated.js";

const PORT_MARKER = Symbol("saiakeraComfyPort");

/** One observed input of a node class, raw type verbatim. */
export interface ComfyNodeSchemaInput {
  readonly name: string;
  readonly section: "required" | "optional";
  readonly type: string;
  readonly values?: readonly string[];
}

/** One observed output of a node class, raw type verbatim. */
export interface ComfyNodeSchemaOutput {
  readonly name?: string;
  readonly type: string;
}

/** Observed schema of one node class under a catalog revision. */
export interface ComfyNodeSchema {
  readonly classType: string;
  readonly pythonModule?: string;
  readonly inputs: readonly ComfyNodeSchemaInput[];
  readonly outputs: readonly ComfyNodeSchemaOutput[];
}

/** A revision-pinned set of observed node schemas. */
export interface ComfySchemaSet {
  readonly catalogRevision: string;
  readonly nodes: Readonly<Record<string, ComfyNodeSchema>>;
}

/** One composed graph node in ComfyUI API format. */
export interface ComfyGraphNode {
  readonly class_type: string;
  readonly inputs: Readonly<Record<string, unknown>>;
}

/**
 * An immutable composed graph: the API-format prompt plus the
 * declared requirements emitted beside it (AC5). Serialize
 * with `workflowJson()` — never `JSON.stringify(prompt)`:
 * bigint seeds travel as raw decimal number tokens.
 */
export interface ComfyGraph {
  readonly catalogRevision: string;
  readonly prompt: Readonly<Record<string, ComfyGraphNode>>;
  readonly requirements: ComfyGraphRequirements;
  workflowJson(): string;
}

/** Sentinel names the SAI-225 binder substitutes at submission. */
export const COMFY_SENTINEL_NAMES = [
  "prompt",
  "negative",
  "model",
  "seed",
  "steps",
  "cfg",
  "width",
  "height",
] as const;

/** One bindable `{{saiakera.*}}` sentinel name. */
export type ComfySentinelName = (typeof COMFY_SENTINEL_NAMES)[number];

/**
 * The typed sentinel a template input admits where the
 * generated bindings spell it (for example `seed` on a
 * sampler). The wire value is the plain `{{saiakera.name}}`
 * string the Rust binder replaces whole at submission.
 */
export function comfySentinel<N extends ComfySentinelName>(
  name: N,
): ComfySentinel<N> {
  if (!(COMFY_SENTINEL_NAMES as readonly string[]).includes(name)) {
    throw new SaiakeraInputError(
      "comfy_prompt_invalid",
      `unknown saiakera sentinel "${name}"; expected one of ${COMFY_SENTINEL_NAMES.join(", ")}`,
    );
  }
  return `{{saiakera.${name}}}` as ComfySentinel<N>;
}

function isSentinelString(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.startsWith("{{saiakera.") &&
    value.endsWith("}}")
  );
}

function isComfyPort(value: unknown): value is ComfyPort {
  return (
    typeof value === "object" &&
    value !== null &&
    (value as { [PORT_MARKER]?: unknown })[PORT_MARKER] === true
  );
}

function makePort(
  nodeId: string,
  outputIndex: number,
  outputName: string | undefined,
  type: string,
): ComfyPort {
  const port: Record<string | symbol, unknown> = { nodeId, outputIndex, type };
  if (outputName !== undefined) {
    port["outputName"] = outputName;
  }
  Object.defineProperty(port, PORT_MARKER, { value: true, enumerable: false });
  return Object.freeze(port) as ComfyPort;
}

function cloneWireValue(value: unknown, path: string): unknown {
  if (isComfyPort(value)) {
    throw new SaiakeraInputError(
      "comfy_prompt_invalid",
      `a port at ${path} must be a direct input value, not nested inside a literal`,
      path,
    );
  }
  if (
    value === null ||
    typeof value === "string" ||
    typeof value === "boolean" ||
    typeof value === "bigint"
  ) {
    if (typeof value === "bigint" && (value < 0n || value > (1n << 64n) - 1n)) {
      throw new SaiakeraInputError(
        "comfy_prompt_type_mismatch",
        `integer at ${path} is outside the exact u64 range`,
        path,
      );
    }
    return value;
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new SaiakeraInputError(
        "comfy_prompt_type_mismatch",
        `number at ${path} must be finite`,
        path,
      );
    }
    return value;
  }
  if (Array.isArray(value)) {
    return Object.freeze(
      value.map((entry, index) => cloneWireValue(entry, `${path}[${index}]`)),
    );
  }
  if (typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(value)) {
      out[key] = cloneWireValue(entry, `${path}.${key}`);
    }
    return Object.freeze(out);
  }
  throw new SaiakeraInputError(
    "comfy_prompt_invalid",
    `graph input at ${path} is not a JSON value (got ${typeof value})`,
    path,
  );
}

type OutputsFor<C extends string> = C extends keyof ComfyNodeOutputMap
  ? ComfyNodeOutputMap[C]
  : Record<string, ComfyPort<string>>;

type OutputListFor<C extends string> = C extends keyof ComfyNodeOutputListMap
  ? ComfyNodeOutputListMap[C]
  : readonly string[];

type OutputAt<C extends string, I extends number> =
  OutputListFor<C>[I] extends string ? OutputListFor<C>[I] : string;

/**
 * Handle of one composed node: its named, typed output ports.
 * Created by `ComfyGraphBuilder.node()`; the generic names
 * the node's class so `output("clip")` returns exactly
 * `ComfyPort<"CLIP">` and `port(0)` the tuple-typed port.
 * Runtime checks mirror the compile-time ones: an unspelled
 * output name or index throws instead of inventing a port.
 */
export class ComfyNodeHandle<C extends string = string> {
  readonly #schemas: ComfySchemaSet;
  readonly #nodeId: string;
  readonly #classType: string;

  constructor(schemas: ComfySchemaSet, nodeId: string, classType: string) {
    this.#schemas = schemas;
    this.#nodeId = nodeId;
    this.#classType = classType;
  }

  /** Graph node id this handle's ports originate from. */
  get id(): string {
    return this.#nodeId;
  }

  /** Node class type, verbatim. */
  get classType(): string {
    return this.#classType;
  }

  #schemaOutput(index: number): ComfyNodeSchemaOutput {
    const schema = this.#schemas.nodes[this.#classType];
    if (schema === undefined) {
      // Raw/unobserved class: the port type stays the literal
      // "unknown" so typed consumers refuse it (AC5) while
      // raw-to-raw composition remains possible.
      return { type: "unknown" };
    }
    const output = schema.outputs[index];
    if (output === undefined) {
      throw new SaiakeraInputError(
        "comfy_prompt_dangling_reference",
        `node "${this.#nodeId}" (${this.#classType}) spells no output ${index} in catalog revision ${this.#schemas.catalogRevision}`,
      );
    }
    return output;
  }

  /** The port at a numeric output index, typed by position. */
  port<I extends number>(index: I): ComfyPort<OutputAt<C, I>> {
    const output = this.#schemaOutput(index);
    return makePort(
      this.#nodeId,
      index,
      output.name,
      output.type,
    ) as ComfyPort<OutputAt<C, I>>;
  }

  /** The named port the observed schema spells, typed by name. */
  output<N extends keyof OutputsFor<C>>(name: N): OutputsFor<C>[N] {
    return this.named(String(name)) as OutputsFor<C>[N];
  }

  /** The named port, resolved at runtime against the schema. */
  named(name: string): ComfyPort<string> {
    const schema = this.#schemas.nodes[this.#classType];
    const index = schema?.outputs.findIndex((output) => output.name === name) ?? -1;
    if (index < 0 || schema === undefined) {
      throw new SaiakeraInputError(
        "comfy_prompt_dangling_reference",
        `node "${this.#nodeId}" (${this.#classType}) spells no output named "${name}"`,
      );
    }
    const output = schema.outputs[index] as ComfyNodeSchemaOutput;
    return makePort(this.#nodeId, index, output.name, output.type);
  }
}

interface BuilderNodeRecord {
  readonly id: string;
  readonly classType: string;
  readonly raw: boolean;
  readonly inputs: Readonly<Record<string, unknown>>;
  readonly links: Readonly<Record<string, ComfyPort>>;
}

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

function isModelInput(spec: ComfyNodeSchemaInput): boolean {
  return (
    spec.type === "list" &&
    (spec.values ?? []).some((value) =>
      MODEL_SUFFIXES.some((suffix) => value.toLowerCase().endsWith(suffix)),
    )
  );
}

/**
 * Immutable builder for one ComfyUI API graph under one
 * schema set. Every `addNode*` returns a new builder; the
 * receiver never changes, and inputs are deep-copied and
 * frozen at add time, so later mutation of caller objects
 * cannot reach a composed graph. `build()` validates the
 * whole graph (required inputs, dangling links) and freezes
 * the result with its declared requirements. Nothing here
 * executes: there is deliberately no submit/run method.
 */
export class ComfyGraphBuilder {
  readonly #schemas: ComfySchemaSet;
  readonly #nodes: readonly BuilderNodeRecord[];

  constructor(schemas: ComfySchemaSet, nodes: readonly BuilderNodeRecord[] = []) {
    this.#schemas = schemas;
    this.#nodes = Object.freeze([...nodes]);
  }

  /** The schema set this builder validates against. */
  get schemas(): ComfySchemaSet {
    return this.#schemas;
  }

  /** Builder over the generated pinned bindings (AC1). */
  static fromBindings(): ComfyGraphBuilder {
    return new ComfyGraphBuilder({
      catalogRevision: COMFY_CATALOG_REVISION,
      nodes: COMFY_NODE_SCHEMAS,
    });
  }

  /**
   * Add one node whose class the generated bindings spell;
   * inputs are compile-time typed per node class and
   * re-validated at runtime against the same schemas.
   */
  addNode<C extends ComfyBoundClassType>(
    id: string,
    classType: C,
    inputs: ComfyNodeInputMap[C],
  ): ComfyGraphBuilder {
    return this.#add(id, classType, inputs as unknown as Record<string, unknown>, false);
  }

  /**
   * Add one node validated against this builder's schema set
   * (for example one built from live describe cards). An
   * unspelled class throws `comfy_prompt_unknown_node`.
   */
  addNodeDynamic(
    id: string,
    classType: string,
    inputs: Readonly<Record<string, unknown>>,
  ): ComfyGraphBuilder {
    return this.#add(id, classType, inputs, false);
  }

  /**
   * Add one node verbatim, without a schema check (AC2): the
   * escape hatch for custom classes the schema set does not
   * spell. Its requirements stay `unknown`; fields are never
   * stripped, renamed or coerced.
   */
  addNodeRaw(
    id: string,
    classType: string,
    inputs: Readonly<Record<string, unknown>>,
  ): ComfyGraphBuilder {
    return this.#add(id, classType, inputs, true);
  }

  /**
   * Handle of an already-added node, for its typed ports.
   * The generic names the expected class; a mismatch with
   * the composed node's actual class throws at port use.
   */
  node<C extends string = string>(id: string): ComfyNodeHandle<C> {
    const record = this.#nodes.find((node) => node.id === id);
    if (record === undefined) {
      throw new SaiakeraInputError(
        "comfy_prompt_dangling_reference",
        `node "${id}" is not in this graph yet; ports originate only from composed nodes`,
      );
    }
    return new ComfyNodeHandle<C>(this.#schemas, record.id, record.classType);
  }

  #checkLiteral(
    nodeId: string,
    classType: string,
    spec: ComfyNodeSchemaInput,
    value: unknown,
  ): unknown {
    const path = `${nodeId}.${spec.name}`;
    if (isSentinelString(value)) {
      return value;
    }
    const mismatch = (expected: string): never => {
      throw new SaiakeraInputError(
        "comfy_prompt_type_mismatch",
        `node "${nodeId}" (${classType}) input "${spec.name}" expects ${expected} in catalog revision ${this.#schemas.catalogRevision}`,
        path,
      );
    };
    if (spec.type === "list") {
      if (typeof value !== "string") mismatch("one of the observed choice values");
      if (spec.values !== undefined && !spec.values.includes(value as string)) {
        mismatch(`one of ${spec.values.map((entry) => JSON.stringify(entry)).join(", ")}`);
      }
      return value;
    }
    switch (spec.type) {
      case "INT": {
        if (typeof value === "bigint") return value;
        if (typeof value !== "number" || !Number.isInteger(value)) {
          return mismatch('raw type "INT"');
        }
        // Dynamic seed numbers convert exactly or refuse:
        // an unsafe double must never silently round (AC2).
        return spec.name === "seed" ? seedFromNumber(value) : value;
      }
      case "FLOAT":
        return typeof value === "number" ? value : mismatch('raw type "FLOAT"');
      case "STRING":
        return typeof value === "string" ? value : mismatch('raw type "STRING"');
      case "BOOLEAN":
        return typeof value === "boolean" ? value : mismatch('raw type "BOOLEAN"');
      default:
        if (LINK_TYPES.has(spec.type)) {
          return mismatch(`a link of raw type "${spec.type}"`);
        }
        // Unknown custom type: the literal is preserved
        // verbatim; only a link is equality-checked above.
        return cloneWireValue(value, path);
    }
  }

  #add(
    id: string,
    classType: string,
    inputs: Readonly<Record<string, unknown>>,
    raw: boolean,
  ): ComfyGraphBuilder {
    if (
      typeof id !== "string" ||
      id.length === 0 ||
      id.length > 128 ||
      [...id].some((char) => char <= " ")
    ) {
      throw new SaiakeraInputError(
        "comfy_prompt_invalid",
        `graph node id ${JSON.stringify(id)} must be 1..128 visible characters`,
      );
    }
    if (typeof classType !== "string" || classType.length === 0) {
      throw new SaiakeraInputError(
        "comfy_prompt_invalid",
        `node "${id}" class type must be a non-empty string`,
      );
    }
    if (this.#nodes.some((node) => node.id === id)) {
      throw new SaiakeraInputError(
        "comfy_graph_duplicate_node",
        `node "${id}" is already in this graph; ids are immutable once composed`,
      );
    }
    if (this.#nodes.length >= 512) {
      throw new SaiakeraInputError(
        "comfy_prompt_invalid",
        "graph already holds 512 nodes, the bounded maximum",
      );
    }
    const schema = raw ? undefined : this.#schemas.nodes[classType];
    if (!raw && schema === undefined) {
      throw new SaiakeraInputError(
        "comfy_prompt_unknown_node",
        `node class "${classType}" is not in catalog revision ${this.#schemas.catalogRevision}; use addNodeRaw only for a deliberately unobserved class`,
      );
    }
    const wireInputs: Record<string, unknown> = {};
    const links: Record<string, ComfyPort> = {};
    for (const [name, value] of Object.entries(inputs)) {
      const path = `${id}.${name}`;
      const spec = schema?.inputs.find((input) => input.name === name);
      if (isComfyPort(value)) {
        const targetKnown = this.#nodes.some((node) => node.id === value.nodeId);
        if (!targetKnown) {
          throw new SaiakeraInputError(
            "comfy_prompt_dangling_reference",
            `node "${id}" input "${name}" links from "${value.nodeId}", which is not in this graph`,
            path,
          );
        }
        if (spec !== undefined) {
          if (spec.type === "list") {
            throw new SaiakeraInputError(
              "comfy_prompt_type_mismatch",
              `node "${id}" (${classType}) input "${name}" is a choice input and cannot take a link`,
              path,
            );
          }
          if (value.type !== spec.type) {
            throw new SaiakeraInputError(
              "comfy_prompt_type_mismatch",
              `node "${id}" (${classType}) input "${name}" expects raw type "${spec.type}" but the port spells "${value.type}"`,
              path,
            );
          }
        } else if (!raw && schema !== undefined) {
          // Unknown input on a known node: preserved like
          // Rust (unknown, not an error); the port's origin
          // is still dangling-checked above.
        }
        links[name] = value;
        wireInputs[name] = Object.freeze([value.nodeId, value.outputIndex]);
        continue;
      }
      wireInputs[name] =
        spec !== undefined && !raw
          ? this.#checkLiteral(id, classType, spec, value)
          : cloneWireValue(value, path);
    }
    const record: BuilderNodeRecord = Object.freeze({
      id,
      classType,
      raw,
      inputs: Object.freeze(wireInputs),
      links: Object.freeze(links),
    });
    return new ComfyGraphBuilder(this.#schemas, [...this.#nodes, record]);
  }

  /**
   * Freeze the composed graph after whole-graph checks
   * (required inputs spelled, every link target present).
   * The requirements beside the graph mirror the Rust
   * validation shape: observed node packages and literally
   * declared models are declared; sentinel/dynamic sources
   * and unobserved classes remain `unknown` (AC5).
   */
  build(): ComfyGraph {
    if (this.#nodes.length === 0 || this.#nodes.length > 512) {
      throw new SaiakeraInputError(
        "comfy_prompt_invalid",
        `graph node count ${this.#nodes.length} is outside 1..=512`,
      );
    }
    const byId = new Map(this.#nodes.map((node) => [node.id, node] as const));
    const prompt: Record<string, ComfyGraphNode> = {};
    const nodeRequirements: ComfyGraphRequirementsComfyGraphNodeRequirement[] = [];
    const packages = new Set<string>();
    const declaredModels = new Map<string, ComfyGraphRequirementsComfyGraphModelRequirement>();
    const unknownModels: ComfyGraphRequirementsComfyGraphModelRequirement[] = [];
    const unresolved = new Set<string>();

    const sorted = [...this.#nodes].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
    for (const record of sorted) {
      const schema = this.#schemas.nodes[record.classType];
      nodeRequirements.push({
        node_id: record.id,
        class_type: record.classType,
        ...(schema?.pythonModule ? { python_module: schema.pythonModule } : {}),
        status: schema !== undefined ? "observed" : "unknown",
      });
      if (schema === undefined) {
        unresolved.add(
          `node "${record.id}" class "${record.classType}" has no observed node package or schema`,
        );
      } else {
        if (schema.pythonModule) packages.add(schema.pythonModule);
        for (const spec of schema.inputs) {
          if (spec.section === "required" && !(spec.name in record.inputs)) {
            throw new SaiakeraInputError(
              "comfy_prompt_missing_input",
              `node "${record.id}" (${record.classType}) is missing required input "${spec.name}"`,
              `${record.id}.${spec.name}`,
            );
          }
          if (!(spec.name in record.inputs)) continue;
          const value = record.inputs[spec.name];
          const isLink = spec.name in record.links;
          if (isSentinelString(value)) {
            unresolved.add(`node "${record.id}" input "${spec.name}" is dynamic (${value})`);
          }
          if (isModelInput(spec)) {
            if (!isLink && !isSentinelString(value) && typeof value === "string") {
              declaredModels.set(value, {
                name: value,
                status: "declared",
              });
            } else {
              unknownModels.push({
                status: "unknown",
                detail: isLink
                  ? `model input "${spec.name}" of node "${record.id}" is supplied by a link; the model file is dynamic`
                  : `model input "${spec.name}" of node "${record.id}" binds "${String(value)}" at submission`,
              });
            }
          }
        }
        for (const name of Object.keys(record.inputs)) {
          if (!schema.inputs.some((spec) => spec.name === name)) {
            unresolved.add(
              `node "${record.id}" (${record.classType}) input "${name}" is not spelled by catalog revision ${this.#schemas.catalogRevision}; the field is preserved verbatim`,
            );
          }
        }
      }
      for (const [name, port] of Object.entries(record.links)) {
        if (!byId.has(port.nodeId)) {
          throw new SaiakeraInputError(
            "comfy_prompt_dangling_reference",
            `node "${record.id}" input "${name}" links from "${port.nodeId}", which is not a graph node`,
            `${record.id}.${name}`,
          );
        }
        if (record.raw || schema === undefined) {
          unresolved.add(
            `link "${record.id}.${name}" port type from "${port.nodeId}" (${port.type}) is unresolved`,
          );
        }
      }
    }
    for (const record of this.#nodes) {
      prompt[record.id] = Object.freeze({
        class_type: record.classType,
        inputs: record.inputs,
      });
    }
    unknownModels.sort((a, b) => ((a.detail ?? "") < (b.detail ?? "") ? -1 : (a.detail ?? "") > (b.detail ?? "") ? 1 : 0));
    const models = [...declaredModels.values(), ...unknownModels];
    const sortedUnresolved = [...unresolved].sort().slice(0, 64);
    // The wire type spells mutable arrays (Rust parity); the
    // runtime value is deeply frozen, so a mutation attempt
    // throws under strict ESM instead of reaching the graph.
    const frozenList = <T,>(values: readonly T[]): T[] =>
      Object.freeze([...values]) as unknown as T[];
    models.forEach((model) => Object.freeze(model));
    nodeRequirements.forEach((node) => Object.freeze(node));
    const requirements: ComfyGraphRequirements = {
      schema: "saiakera.comfy-graph-requirements.v1",
      catalog_revision: this.#schemas.catalogRevision,
      nodes: frozenList(nodeRequirements),
      ...(packages.size > 0 ? { node_packages: frozenList([...packages].sort()) } : {}),
      ...(models.length > 0 ? { models: frozenList(models) } : {}),
      ...(sortedUnresolved.length > 0 ? { unresolved: frozenList(sortedUnresolved) } : {}),
    };
    const frozenPrompt = Object.freeze(prompt) as Readonly<Record<string, ComfyGraphNode>>;
    return Object.freeze({
      catalogRevision: this.#schemas.catalogRevision,
      prompt: frozenPrompt,
      requirements: Object.freeze(requirements),
      workflowJson(): string {
        return serializePrompt(frozenPrompt);
      },
    }) as ComfyGraph;
  }
}

function serializeWireValue(value: unknown): string {
  if (typeof value === "bigint") {
    return value.toString(10);
  }
  if (typeof value === "string") {
    return JSON.stringify(value);
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new SaiakeraError(
        "comfy_prompt_invalid",
        `graph number ${String(value)} is not finite and cannot serialize`,
      );
    }
    return JSON.stringify(value);
  }
  if (typeof value === "boolean" || value === null) {
    return String(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map((entry) => serializeWireValue(entry)).join(",")}]`;
  }
  if (typeof value === "object") {
    const parts = Object.entries(value).map(
      ([key, entry]) => `${JSON.stringify(key)}:${serializeWireValue(entry)}`,
    );
    return `{${parts.join(",")}}`;
  }
  throw new SaiakeraError(
    "comfy_prompt_invalid",
    `graph value of type ${typeof value} cannot serialize to JSON`,
  );
}

function serializePrompt(prompt: Readonly<Record<string, ComfyGraphNode>>): string {
  const parts = Object.entries(prompt).map(([id, node]) => {
    const inputs = Object.entries(node.inputs)
      .map(([name, value]) => `${JSON.stringify(name)}:${serializeWireValue(value)}`)
      .join(",");
    return `${JSON.stringify(id)}:{"class_type":${JSON.stringify(node.class_type)},"inputs":{${inputs}}}`;
  });
  return `{${parts.join(",")}}`;
}

/** Build a revision-pinned schema set from SAI-227 describe cards. */
export function comfySchemaSetFromCards(
  revision: string,
  cards: readonly ComfyCatalogDescribeReport[],
): ComfySchemaSet {
  const nodes: Record<string, ComfyNodeSchema> = {};
  for (const card of cards) {
    if (card.kind !== "node") continue;
    nodes[card.id] = Object.freeze({
      classType: card.id,
      ...(card.python_module ? { pythonModule: card.python_module } : {}),
      inputs: Object.freeze(
        (card.inputs ?? []).map((input) =>
          Object.freeze({
            name: input.name,
            section: (input.section === "optional" ? "optional" : "required") as
              | "required"
              | "optional",
            type: input.type,
            ...((input.values ?? []).length > 0 ? { values: Object.freeze([...(input.values ?? [])]) } : {}),
          }),
        ),
      ),
      outputs: Object.freeze(
        (card.outputs ?? []).map((output) =>
          Object.freeze({
            ...(output.name ? { name: output.name } : {}),
            type: output.type,
          }),
        ),
      ),
    });
  }
  return Object.freeze({ catalogRevision: revision, nodes: Object.freeze(nodes) });
}

/** Parameters of the approved built-in text-to-image shape. */
export interface TextToImageParams {
  readonly prompt: string;
  readonly negative?: string;
  readonly model: string;
  /** Exact u64 seed; submission keeps the v1 job cap (see header). */
  readonly seed: Seed;
  readonly steps?: number;
  readonly cfg?: number;
  readonly width?: number;
  readonly height?: number;
  readonly samplerName?: string;
  readonly scheduler?: string;
  readonly denoise?: number;
  readonly filenamePrefix?: string;
}

function textToImageBuilder(params: {
    prompt: unknown;
    negative: unknown;
    model: unknown;
    seed: unknown;
    steps: unknown;
    cfg: unknown;
    width: unknown;
    height: unknown;
    samplerName: string;
    scheduler: string;
    denoise: number;
    filenamePrefix: string;
  },
): ComfyGraph {
  const b0 = ComfyGraphBuilder.fromBindings();
  const b1 = b0.addNode("4", "CheckpointLoaderSimple", {
    ckpt_name: params.model as "pinned.safetensors",
  });
  const loader = b1.node<"CheckpointLoaderSimple">("4");
  const b2 = b1.addNode("5", "EmptyLatentImage", {
    width: params.width as number,
    height: params.height as number,
    batch_size: 1,
  });
  const latent = b2.node<"EmptyLatentImage">("5");
  const b3 = b2.addNode("6", "CLIPTextEncode", {
    text: params.prompt as string,
    clip: loader.output("clip"),
  });
  const positive = b3.node<"CLIPTextEncode">("6");
  const b4 = b3.addNode("7", "CLIPTextEncode", {
    text: params.negative as string,
    clip: loader.output("clip"),
  });
  const negative = b4.node<"CLIPTextEncode">("7");
  const b5 = b4.addNode("3", "KSampler", {
    seed: params.seed as Seed,
    steps: params.steps as number,
    cfg: params.cfg as number,
    sampler_name: params.samplerName as "euler",
    scheduler: params.scheduler as "normal",
    denoise: params.denoise,
    model: loader.output("model"),
    positive: positive.port(0),
    negative: negative.port(0),
    latent_image: latent.port(0),
  });
  const sampled = b5.node<"KSampler">("3");
  const b6 = b5.addNode("8", "VAEDecode", {
    samples: sampled.port(0),
    vae: loader.output("vae"),
  });
  const decoded = b6.node<"VAEDecode">("8");
  const b7 = b6.addNode("9", "SaveImage", {
    filename_prefix: params.filenamePrefix,
    images: decoded.port(0),
  });
  return b7.build();
}

/**
 * The approved built-in image graph (load, encode ±, sample,
 * decode, save) composed through typed ports over the pinned
 * bindings. The model literal is runtime-checked against the
 * observed choices; an uncataloged model throws
 * `comfy_prompt_type_mismatch` before anything is submitted.
 */
export function textToImageGraph(params: TextToImageParams): ComfyGraph {
  return textToImageBuilder({
    prompt: params.prompt,
    negative: params.negative ?? "",
    model: params.model,
    seed: params.seed,
    steps: params.steps ?? 20,
    cfg: params.cfg ?? 7,
    width: params.width ?? 512,
    height: params.height ?? 512,
    samplerName: params.samplerName ?? "euler",
    scheduler: params.scheduler ?? "normal",
    denoise: params.denoise ?? 1,
    filenamePrefix: params.filenamePrefix ?? "saiakera",
  });
}

/**
 * The same graph as an SAI-225 workflow template: prompt,
 * model and numeric parameters are `{{saiakera.*}}` sentinels
 * the job binder substitutes at submission. Requirements
 * honestly report the model as `unknown` (dynamic, AC5).
 */
export function textToImageTemplate(
  params: {
    readonly samplerName?: string;
    readonly scheduler?: string;
    readonly denoise?: number;
    readonly filenamePrefix?: string;
  } = {},
): ComfyGraph {
  return textToImageBuilder({
    prompt: comfySentinel("prompt"),
    negative: comfySentinel("negative"),
    model: comfySentinel("model"),
    seed: comfySentinel("seed"),
    steps: comfySentinel("steps"),
    cfg: comfySentinel("cfg"),
    width: comfySentinel("width"),
    height: comfySentinel("height"),
    samplerName: params.samplerName ?? "euler",
    scheduler: params.scheduler ?? "normal",
    denoise: params.denoise ?? 1,
    filenamePrefix: params.filenamePrefix ?? "saiakera",
  });
}
