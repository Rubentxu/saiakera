// Blueprint import and composition (SAI-229 AC1-AC5).
//
// Pure document-in/document-out mirror of the Rust
// `media_comfy` blueprint surface: API prompts and visual
// workflow JSON import separately into a preserved-source
// blueprint record, supported subgraphs expand, unsupported
// frontend-only behavior refuses with Rust-stable codes, and
// two fragments compose through explicit named ports under
// stable remapped ids. Authoring never submits or executes;
// submission stays `comfySubmitImage` (SAI-228) and
// authoritative re-validation stays Rust (`media prompt
// validate` / the CLI import, which this module mirrors).
//
// Digests are Rust-computed (blake3 over the canonical
// document, the SAI-228 precedent): pure-TS records carry
// empty `source_digest`/`workflow_digest` until round-tripped
// through Rust or the CLI client methods in client.ts, which
// publish the real digests. Types derive from the published
// schemas in `./generated.js`; Rust remains the authority.

import { SaiakeraInputError } from "./errors.js";
import type { ComfyNodeSchema, ComfySchemaSet } from "./media-workflow.js";
import type {
  ComfyBlueprint,
  ComfyBlueprintConnection,
  ComfyComposedBlueprint,
  ComfyGraphRequirements,
} from "./generated.js";

interface BpDiagnostic {
  code: string;
  severity: string;
  node_id?: string;
  field?: string;
  message: string;
}

interface BpPort {
  name: string;
  node_id: string;
  output_index: number;
  port_type: string;
  status: string;
}

interface PromptNode {
  class_type: string;
  inputs: Record<string, unknown>;
}

type PromptMap = Record<string, PromptNode>;

const PRIMITIVE_TYPES = new Set(["INT", "FLOAT", "STRING", "BOOLEAN", "list"]);
const MODEL_SUFFIXES = [".safetensors", ".ckpt", ".gguf", ".pt", ".pth", ".bin", ".onnx"];
const MAX_DIAGNOSTICS = 256;
const MAX_NODES = 512;
const MAX_DEPTH = 8;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function deepClone<T>(value: T): T {
  if (Array.isArray(value)) {
    return value.map((entry) => deepClone(entry)) as T;
  }
  if (isRecord(value)) {
    const out: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(value)) out[key] = deepClone(entry);
    return out as T;
  }
  return value;
}

function pushDiag(
  diagnostics: BpDiagnostic[],
  code: string,
  severity: string,
  message: string,
  nodeId?: string,
  field?: string,
): void {
  if (diagnostics.length < MAX_DIAGNOSTICS) {
    diagnostics.push({
      code,
      severity,
      ...(nodeId !== undefined ? { node_id: nodeId } : {}),
      ...(field !== undefined ? { field } : {}),
      message,
    });
  }
}

/** Throw the first error diagnostic (all error messages joined). */
function throwIfErrors(diagnostics: BpDiagnostic[]): void {
  const errors = diagnostics.filter((diag) => diag.severity === "error");
  if (errors.length > 0) {
    const first = errors[0] as BpDiagnostic;
    throw new SaiakeraInputError(
      first.code,
      errors.map((diag) => diag.message).join("; "),
      first.field,
    );
  }
}

function asPromptLink(value: unknown): [string, number] | undefined {
  if (!Array.isArray(value) || value.length !== 2) return undefined;
  const [target, index] = value;
  if (typeof target !== "string" || typeof index !== "number" || !Number.isInteger(index)) {
    return undefined;
  }
  return [target, index];
}

function isSentinel(value: unknown): boolean {
  return (
    typeof value === "string" &&
    value.startsWith("{{saiakera.") &&
    value.endsWith("}}")
  );
}

/**
 * Build a revision-pinned schema set from a served
 * `/object_info` document value, preserving the document's
 * input order per class (the frontend widget order visual
 * import maps against). The revision is caller-supplied
 * (Rust-computed blake3 of the canonical document, exactly
 * like `comfySchemaSetFromCards`); untyped spec heads stay
 * `"unknown"` and are preserved verbatim downstream.
 */
export function comfySchemaSetFromObjectInfo(
  revision: string,
  document: Record<string, unknown>,
): ComfySchemaSet {
  const nodes: Record<string, ComfyNodeSchema> = {};
  for (const [classType, rawValue] of Object.entries(document)) {
    if (!isRecord(rawValue)) continue;
    const inputs: ComfyNodeSchema["inputs"][number][] = [];
    const inputDoc = isRecord(rawValue["input"]) ? rawValue["input"] : {};
    for (const section of ["required", "optional"] as const) {
      const fields = isRecord(inputDoc[section]) ? inputDoc[section] : {};
      for (const [name, spec] of Object.entries(fields)) {
        const head = Array.isArray(spec) ? spec[0] : undefined;
        inputs.push(
          Array.isArray(head)
            ? Object.freeze({
                name,
                section,
                type: "list",
                values: Object.freeze(
                  head.filter((entry): entry is string => typeof entry === "string"),
                ),
              })
            : Object.freeze({
                name,
                section,
                type: typeof head === "string" ? head : "unknown",
              }),
        );
      }
    }
    const outputTypes = Array.isArray(rawValue["output"]) ? rawValue["output"] : [];
    const outputNames = Array.isArray(rawValue["output_name"])
      ? rawValue["output_name"]
      : [];
    const outputs = outputTypes.map((type, index) => {
      const name = typeof outputNames[index] === "string" ? outputNames[index] : undefined;
      return Object.freeze({
        ...(name ? { name } : {}),
        type: typeof type === "string" ? type : "unknown",
      });
    });
    const pythonModule =
      typeof rawValue["python_module"] === "string" && rawValue["python_module"] !== ""
        ? rawValue["python_module"]
        : undefined;
    nodes[classType] = Object.freeze({
      classType,
      ...(pythonModule ? { pythonModule } : {}),
      inputs: Object.freeze(inputs),
      outputs: Object.freeze(outputs),
    });
  }
  return Object.freeze({ catalogRevision: revision, nodes: Object.freeze(nodes) });
}

function derivePorts(prompt: PromptMap, schemas?: ComfySchemaSet): BpPort[] {
  const referenced = new Map<string, number[]>();
  for (const node of Object.values(prompt)) {
    for (const value of Object.values(node.inputs)) {
      const link = asPromptLink(value);
      if (link !== undefined) {
        const seen = referenced.get(link[0]) ?? [];
        if (!seen.includes(link[1])) seen.push(link[1]);
        referenced.set(link[0], seen);
      }
    }
  }
  const ports: BpPort[] = [];
  for (const nodeId of Object.keys(prompt).sort()) {
    const node = prompt[nodeId] as PromptNode;
    const schema = schemas?.nodes[node.class_type];
    if (schema !== undefined) {
      schema.outputs.forEach((output, index) => {
        ports.push({
          name: output.name ? `${nodeId}.${output.name}` : `${nodeId}#${index}`,
          node_id: nodeId,
          output_index: index,
          port_type: output.type,
          status: "observed",
        });
      });
    } else {
      for (const index of referenced.get(nodeId) ?? []) {
        ports.push({
          name: `${nodeId}#${index}`,
          node_id: nodeId,
          output_index: index,
          port_type: "unknown",
          status: "unknown",
        });
      }
    }
  }
  return ports;
}

function isModelSpec(spec: ComfyNodeSchema["inputs"][number]): boolean {
  return (
    spec.type === "list" &&
    (spec.values ?? []).some((value) =>
      MODEL_SUFFIXES.some((suffix) => value.toLowerCase().endsWith(suffix)),
    )
  );
}

/** Declared requirements for one compiled prompt (AC5 mirror). */
function requirementsForPrompt(
  prompt: PromptMap,
  schemas?: ComfySchemaSet,
): ComfyGraphRequirements {
  const nodes: ComfyGraphRequirements["nodes"] = [];
  const packages = new Set<string>();
  const declared = new Map<string, { name: string; status: string }>();
  const unknownModels: { status: string; detail: string }[] = [];
  const unresolved = new Set<string>();
  for (const nodeId of Object.keys(prompt).sort()) {
    const node = prompt[nodeId] as PromptNode;
    const schema = schemas?.nodes[node.class_type];
    nodes.push({
      node_id: nodeId,
      class_type: node.class_type,
      ...(schema?.pythonModule ? { python_module: schema.pythonModule } : {}),
      status: schema !== undefined ? "observed" : "unknown",
    });
    if (schema === undefined) {
      unresolved.add(
        `node "${nodeId}" class "${node.class_type}" has no observed node package or schema`,
      );
    } else {
      if (schema.pythonModule) packages.add(schema.pythonModule);
      for (const spec of schema.inputs) {
        if (!(spec.name in node.inputs)) continue;
        const value = node.inputs[spec.name];
        if (isSentinel(value)) {
          unresolved.add(`node "${nodeId}" input "${spec.name}" is dynamic (${String(value)})`);
        }
        if (isModelSpec(spec)) {
          if (typeof value === "string" && !isSentinel(value) && asPromptLink(value) === undefined) {
            declared.set(value, { name: value, status: "declared" });
          } else {
            unknownModels.push({
              status: "unknown",
              detail:
                asPromptLink(value) !== undefined
                  ? `model input "${spec.name}" of node "${nodeId}" is supplied by a link; the model file is dynamic`
                  : `model input "${spec.name}" of node "${nodeId}" binds "${String(value)}" at submission`,
            });
          }
        }
      }
      for (const name of Object.keys(node.inputs)) {
        if (!schema.inputs.some((spec) => spec.name === name)) {
          unresolved.add(
            `node "${nodeId}" (${node.class_type}) input "${name}" is not spelled by catalog revision ${schemas?.catalogRevision ?? ""}; the field is preserved verbatim`,
          );
        }
      }
    }
    if (schemas === undefined) {
      for (const value of Object.values(node.inputs)) {
        if (
          typeof value === "string" &&
          MODEL_SUFFIXES.some((suffix) => value.toLowerCase().endsWith(suffix))
        ) {
          declared.set(value, { name: value, status: "declared" });
        }
      }
    }
  }
  unknownModels.sort((a, b) => (a.detail < b.detail ? -1 : a.detail > b.detail ? 1 : 0));
  return {
    schema: "saiakera.comfy-graph-requirements.v1",
    catalog_revision: schemas?.catalogRevision ?? "",
    nodes,
    ...(packages.size > 0 ? { node_packages: [...packages].sort() } : {}),
    ...([...declared.values(), ...unknownModels].length > 0
      ? { models: [...declared.values(), ...unknownModels] }
      : {}),
    ...(unresolved.size > 0 ? { unresolved: [...unresolved].sort().slice(0, 64) } : {}),
  };
}

function checkPromptLinks(prompt: PromptMap, diagnostics: BpDiagnostic[]): void {
  for (const [nodeId, node] of Object.entries(prompt)) {
    for (const [name, value] of Object.entries(node.inputs)) {
      const link = asPromptLink(value);
      if (link !== undefined && !(link[0] in prompt)) {
        pushDiag(
          diagnostics,
          "comfy_blueprint_dangling_reference",
          "error",
          `node "${nodeId}" input "${name}" links from "${link[0]}", which is not a graph node`,
          nodeId,
          name,
        );
      }
    }
  }
}

/**
 * Import one API-format prompt (`{id: {class_type, inputs}}`)
 * as a blueprint, separately from visual import. The source
 * is preserved verbatim beside the compiled graph (the same
 * document); dangling links refuse. With `schemas`, ports
 * and requirements are observed; without, they stay
 * `unknown`. Authoritative type validation against a live
 * revision stays Rust (`media prompt validate`).
 */
export function importApiPrompt(
  source: unknown,
  schemas?: ComfySchemaSet,
): ComfyBlueprint {
  const diagnostics: BpDiagnostic[] = [];
  if (!isRecord(source)) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_invalid_source",
      "error",
      "API prompt must be a JSON object of nodes",
    );
    throwIfErrors(diagnostics);
  }
  const entries = Object.entries(source as Record<string, unknown>);
  if (entries.length === 0 || entries.length > MAX_NODES) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_invalid_source",
      "error",
      `API prompt node count ${entries.length} is outside 1..=${MAX_NODES}`,
    );
    throwIfErrors(diagnostics);
  }
  const prompt: PromptMap = {};
  for (const [nodeId, raw] of entries) {
    if (!isRecord(raw) || typeof raw["class_type"] !== "string" || raw["class_type"] === "") {
      pushDiag(
        diagnostics,
        "comfy_blueprint_invalid_source",
        "error",
        `prompt node "${nodeId}" has no class_type string`,
        nodeId,
        "class_type",
      );
      continue;
    }
    const inputsRaw = raw["inputs"] === undefined ? {} : raw["inputs"];
    if (!isRecord(inputsRaw)) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_invalid_source",
        "error",
        `prompt node "${nodeId}" inputs must be an object`,
        nodeId,
        "inputs",
      );
      continue;
    }
    for (const field of Object.keys(raw)) {
      if (field !== "class_type" && field !== "inputs") {
        pushDiag(
          diagnostics,
          "comfy_blueprint_unknown_field",
          "unknown",
          `prompt node "${nodeId}" field "${field}" is outside the API node shape; preserved verbatim in the graph`,
          nodeId,
          field,
        );
      }
    }
    prompt[nodeId] = {
      class_type: raw["class_type"],
      inputs: deepClone(inputsRaw) as Record<string, unknown>,
      ...deepClone(
        Object.fromEntries(
          Object.entries(raw).filter(([key]) => key !== "class_type" && key !== "inputs"),
        ),
      ),
    } as PromptNode;
  }
  throwIfErrors(diagnostics);
  checkPromptLinks(prompt, diagnostics);
  throwIfErrors(diagnostics);
  return {
    schema: "saiakera.comfy-blueprint.v1",
    source_kind: "api_prompt",
    source_digest: "",
    source: deepClone(source),
    catalog_revision: schemas?.catalogRevision ?? "",
    prompt,
    workflow_digest: "",
    ports: derivePorts(prompt, schemas),
    requirements: requirementsForPrompt(prompt, schemas),
    ...(diagnostics.length > 0 ? { diagnostics } : {}),
    expanded_subgraphs: [],
  } as unknown as ComfyBlueprint;
}

interface VisLink {
  id: number;
  src: string;
  srcSlot: number;
  dst: string;
  dstSlot: number;
}

type BoundaryValue = { kind: "literal"; value: unknown } | { kind: "link"; nodeId: string; slot: number };
type BoundaryMap = Map<number, BoundaryValue>;

function visId(value: unknown): string | undefined {
  if (typeof value === "string") return value;
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  return undefined;
}

function parseVisLink(raw: unknown): VisLink | undefined {
  if (Array.isArray(raw)) {
    if (raw.length < 5) return undefined;
    const id = raw[0];
    const src = visId(raw[1]);
    const dst = visId(raw[3]);
    if (typeof id !== "number" || src === undefined || dst === undefined) return undefined;
    if (typeof raw[2] !== "number" || typeof raw[4] !== "number") return undefined;
    return { id, src, srcSlot: raw[2], dst, dstSlot: raw[4] };
  }
  if (!isRecord(raw)) return undefined;
  const id = raw["id"];
  const src = visId(raw["origin_id"] ?? raw["src"]);
  const dst = visId(raw["target_id"] ?? raw["dst"]);
  const srcSlot = raw["origin_slot"] ?? raw["src_slot"];
  const dstSlot = raw["target_slot"] ?? raw["dst_slot"];
  if (
    typeof id !== "number" ||
    src === undefined ||
    dst === undefined ||
    typeof srcSlot !== "number" ||
    typeof dstSlot !== "number"
  ) {
    return undefined;
  }
  return { id, src, srcSlot, dst, dstSlot };
}

function parseVisLinks(raw: unknown): { links: VisLink[]; malformed: number } {
  if (!Array.isArray(raw)) return { links: [], malformed: 0 };
  const links: VisLink[] = [];
  let malformed = 0;
  for (const entry of raw) {
    const link = parseVisLink(entry);
    if (link !== undefined) links.push(link);
    else malformed += 1;
  }
  return { links, malformed };
}

interface ScopeContext {
  nodesById: Map<string, Record<string, unknown>>;
  links: VisLink[];
  linksById: Map<number, VisLink>;
  prefix: string;
  boundary: BoundaryMap;
  depth: number;
  stack: string[];
}

class VisualConverter {
  readonly diagnostics: BpDiagnostic[] = [];
  readonly expanded: string[] = [];
  readonly usedDefinitions: string[] = [];

  constructor(
    private readonly schemas: ComfySchemaSet | undefined,
    private readonly definitions: Map<string, Record<string, unknown>>,
  ) {}

  private error(code: string, message: string, nodeId?: string, field?: string): void {
    pushDiag(this.diagnostics, code, "error", message, nodeId, field);
  }

  private unknown(code: string, message: string, nodeId?: string, field?: string): void {
    pushDiag(this.diagnostics, code, "unknown", message, nodeId, field);
  }

  private resolveSource(
    scope: ScopeContext,
    src: string,
    slot: number,
    seen: string[],
  ): BoundaryValue | undefined {
    if (src === "-10") return scope.boundary.get(slot);
    const marker = `${scope.prefix}${src}#${slot}`;
    if (seen.includes(marker) || scope.depth > MAX_DEPTH) return undefined;
    seen.push(marker);
    const node = scope.nodesById.get(src);
    if (node === undefined) return undefined;
    const ty = typeof node["type"] === "string" ? node["type"] : "";
    let resolved: BoundaryValue | undefined;
    if (ty === "Reroute") {
      const inputs = Array.isArray(node["inputs"]) ? node["inputs"] : [];
      const linkId = isRecord(inputs[0]) ? inputs[0]["link"] : undefined;
      const rec = typeof linkId === "number" ? scope.linksById.get(linkId) : undefined;
      resolved =
        rec !== undefined
          ? this.resolveSource(scope, rec.src, rec.srcSlot, seen)
          : undefined;
    } else if (this.definitions.has(ty)) {
      const def = this.definitions.get(ty) as Record<string, unknown>;
      const outputs = Array.isArray(def["outputs"]) ? def["outputs"] : [];
      if (slot < outputs.length) {
        const inner = this.scopeFor(def, `${scope.prefix}${src}/`, scope.depth + 1, [
          ...scope.stack,
          ty,
        ]);
        const innerBoundary = this.instanceBoundary(scope, node, def);
        inner.boundary = innerBoundary;
        const rec = inner.links.find((link) => link.dst === "-20" && link.dstSlot === slot);
        resolved =
          rec !== undefined
            ? this.resolveSource(inner, rec.src, rec.srcSlot, seen)
            : undefined;
      }
    } else {
      resolved = { kind: "link", nodeId: `${scope.prefix}${src}`, slot };
    }
    seen.pop();
    return resolved;
  }

  scopeFor(
    doc: Record<string, unknown>,
    prefix: string,
    depth: number,
    stack: string[],
  ): ScopeContext {
    const nodes = Array.isArray(doc["nodes"]) ? doc["nodes"] : [];
    const nodesById = new Map<string, Record<string, unknown>>();
    for (const node of nodes) {
      if (isRecord(node)) {
        const id = visId(node["id"]);
        if (id !== undefined && !nodesById.has(id)) nodesById.set(id, node);
      }
    }
    const { links } = parseVisLinks(doc["links"]);
    return {
      nodesById,
      links,
      linksById: new Map(links.map((link) => [link.id, link])),
      prefix,
      boundary: new Map(),
      depth,
      stack,
    };
  }

  private instanceBoundary(
    scope: ScopeContext,
    instance: Record<string, unknown>,
    def: Record<string, unknown>,
  ): BoundaryMap {
    const out: BoundaryMap = new Map();
    const defInputs = Array.isArray(def["inputs"]) ? def["inputs"] : [];
    const instInputs = Array.isArray(instance["inputs"]) ? instance["inputs"] : [];
    const isWidgetPort = (entry: unknown): boolean =>
      isRecord(entry) &&
      (entry["widget"] !== undefined ||
        (typeof entry["type"] === "string" && PRIMITIVE_TYPES.has(entry["type"])));
    const widgetPorts = defInputs
      .map((entry, index) => (isWidgetPort(entry) ? index : -1))
      .filter((index) => index >= 0);
    const widgetValues = new Map<number, unknown>();
    const rawWidgets = instance["widgets_values"];
    if (Array.isArray(rawWidgets)) {
      widgetPorts.forEach((port, at) => {
        if (at < rawWidgets.length) widgetValues.set(port, rawWidgets[at]);
      });
    } else if (isRecord(rawWidgets)) {
      for (const port of widgetPorts) {
        const entry = defInputs[port];
        const name = isRecord(entry) && typeof entry["name"] === "string" ? entry["name"] : undefined;
        if (name !== undefined && name in rawWidgets) widgetValues.set(port, rawWidgets[name]);
      }
    }
    defInputs.forEach((_entry, index) => {
      const inst = instInputs[index];
      const linkId = isRecord(inst) ? inst["link"] : undefined;
      if (typeof linkId === "number") {
        const rec = scope.linksById.get(linkId);
        if (rec !== undefined) {
          const value = this.resolveSource(scope, rec.src, rec.srcSlot, []);
          if (value !== undefined) out.set(index, value);
        }
      } else if (widgetValues.has(index)) {
        out.set(index, { kind: "literal", value: widgetValues.get(index) });
      }
    });
    return out;
  }

  convert(
    scope: ScopeContext,
    nodes: Record<string, unknown>[],
    prompt: PromptMap,
  ): void {
    if (nodes.length > MAX_NODES) {
      this.error(
        "comfy_blueprint_invalid_source",
        `visual scope holds ${nodes.length} nodes, over the ${MAX_NODES}-node bound`,
        undefined,
        "nodes",
      );
      return;
    }
    const presentation = new Set([
      "id", "type", "pos", "size", "flags", "order", "mode", "inputs",
      "outputs", "properties", "widgets_values", "title", "color", "bgcolor",
    ]);
    for (const node of nodes) {
      const id = visId(node["id"]);
      if (id === undefined) {
        this.error(
          "comfy_blueprint_invalid_source",
          "visual node without an id cannot be imported",
          undefined,
          "id",
        );
        continue;
      }
      const expandedId = `${scope.prefix}${id}`;
      const ty = typeof node["type"] === "string" ? node["type"] : "";
      if (ty === "") {
        this.error(
          "comfy_blueprint_invalid_source",
          "visual node without a type string cannot be imported",
          expandedId,
          "type",
        );
        continue;
      }
      const mode = typeof node["mode"] === "number" ? node["mode"] : 0;
      if (mode !== 0) {
        this.error(
          "comfy_blueprint_frontend_unsupported",
          `node "${expandedId}" (${ty}) has frontend mode ${mode} (muted, bypassed or pinned); activate it (mode 0) in the frontend or remove it before import — disabled behavior is never compiled or silently dropped`,
          expandedId,
          "mode",
        );
        continue;
      }
      for (const field of Object.keys(node)) {
        if (!presentation.has(field)) {
          this.unknown(
            "comfy_blueprint_unknown_field",
            `node "${expandedId}" field "${field}" is outside the visual node shape; preserved verbatim in the retained source`,
            expandedId,
            field,
          );
        }
      }
      const outputs = Array.isArray(node["outputs"]) ? node["outputs"] : [];
      for (const output of outputs) {
        const refs = isRecord(output) && Array.isArray(output["links"]) ? output["links"] : [];
        for (const ref of refs) {
          if (typeof ref === "number" && !scope.linksById.has(ref)) {
            this.error(
              "comfy_blueprint_dangling_reference",
              `node "${expandedId}" output references link ${ref}, which is not in this scope's links`,
              expandedId,
              "outputs",
            );
          }
        }
      }
      if (ty === "Reroute") continue;
      if (ty === "GroupNode" || ty.endsWith("GroupNode")) {
        this.error(
          "comfy_blueprint_frontend_unsupported",
          `node "${expandedId}" is a frontend group node ("${ty}"); expand the group in the frontend or import its inner nodes directly`,
          expandedId,
          "type",
        );
        continue;
      }
      if (this.definitions.has(ty)) {
        this.expandSubgraph(scope, node, expandedId, ty, prompt);
        continue;
      }
      this.emitNode(scope, node, id, expandedId, ty, prompt);
    }
  }

  private expandSubgraph(
    scope: ScopeContext,
    node: Record<string, unknown>,
    expandedId: string,
    ty: string,
    prompt: PromptMap,
  ): void {
    if (scope.stack.includes(ty)) {
      this.error(
        "comfy_blueprint_frontend_unsupported",
        `subgraph "${ty}" expands itself (cycle through the current expansion stack); break the cycle in the frontend before import`,
        expandedId,
        "type",
      );
      return;
    }
    if (scope.depth >= MAX_DEPTH) {
      this.error(
        "comfy_blueprint_frontend_unsupported",
        `subgraph nesting at node "${expandedId}" exceeds the ${MAX_DEPTH}-level expansion bound`,
        expandedId,
        "type",
      );
      return;
    }
    const def = this.definitions.get(ty) as Record<string, unknown>;
    if (!this.usedDefinitions.includes(ty)) this.usedDefinitions.push(ty);
    const boundary = this.instanceBoundary(scope, node, def);
    const defInputs = Array.isArray(def["inputs"]) ? def["inputs"] : [];
    const { links: innerLinks } = parseVisLinks(def["links"]);
    for (const rec of innerLinks) {
      if (rec.src === "-10" && !boundary.has(rec.srcSlot)) {
        const portName =
          isRecord(defInputs[rec.srcSlot]) && typeof defInputs[rec.srcSlot]["name"] === "string"
            ? (defInputs[rec.srcSlot]["name"] as string)
            : "?";
        this.error(
          "comfy_blueprint_frontend_unsupported",
          `subgraph instance "${expandedId}" leaves input port ${rec.srcSlot} ("${portName}") unbound — no parent link and no widget value feeds it; wire it or set its widget in the frontend`,
          expandedId,
          portName,
        );
      }
    }
    this.expanded.push(expandedId);
    const inner = this.scopeFor(def, `${expandedId}/`, scope.depth + 1, [...scope.stack, ty]);
    inner.boundary = boundary;
    const innerNodes = (Array.isArray(def["nodes"]) ? def["nodes"] : []).filter(isRecord);
    this.convert(inner, innerNodes, prompt);
  }

  private emitNode(
    scope: ScopeContext,
    node: Record<string, unknown>,
    id: string,
    expandedId: string,
    ty: string,
    prompt: PromptMap,
  ): void {
    const inputsArr = (Array.isArray(node["inputs"]) ? node["inputs"] : []).filter(isRecord);
    const schema = this.schemas?.nodes[ty];
    const orderAll = schema?.inputs.map((input) => input.name) ?? [];
    const inputNameAt = (slot: number): string | undefined => {
      const entry = inputsArr[slot];
      const name = entry !== undefined && typeof entry["name"] === "string" ? entry["name"] : undefined;
      return name ?? orderAll[slot];
    };
    const linkedNames = new Set<string>();
    for (const entry of inputsArr) {
      if (typeof entry["link"] === "number" && typeof entry["name"] === "string") {
        linkedNames.add(entry["name"]);
      }
    }
    for (const rec of scope.links) {
      if (rec.dst === id) {
        const name = inputNameAt(rec.dstSlot);
        if (name !== undefined) linkedNames.add(name);
      }
    }
    const rawWidgets = node["widgets_values"];
    const widgetsPresent =
      (Array.isArray(rawWidgets) && rawWidgets.length > 0) ||
      (isRecord(rawWidgets) && Object.keys(rawWidgets).length > 0) ||
      (rawWidgets !== undefined && !Array.isArray(rawWidgets) && !isRecord(rawWidgets));
    let widgetNames: string[] = [];
    if (this.schemas !== undefined) {
      if (schema !== undefined) {
        widgetNames = schema.inputs
          .filter((input) => PRIMITIVE_TYPES.has(input.type) && !linkedNames.has(input.name))
          .map((input) => input.name);
      } else if (widgetsPresent) {
        this.error(
          "comfy_blueprint_widget_mismatch",
          `node "${expandedId}" class "${ty}" is not observed in catalog revision ${this.schemas.catalogRevision}; its widgets_values cannot be mapped to input names`,
          expandedId,
          "widgets_values",
        );
      }
    } else if (widgetsPresent) {
      this.error(
        "comfy_blueprint_widget_mismatch",
        `node "${expandedId}" (${ty}) carries widgets_values; visual import needs a catalog snapshot (served /object_info text or a live endpoint) to map them onto input names`,
        expandedId,
        "widgets_values",
      );
    }
    const compiled: Record<string, unknown> = {};
    if (Array.isArray(rawWidgets)) {
      const values = [...rawWidgets];
      if (values.length === widgetNames.length + 1) {
        const seedAt = widgetNames.indexOf("seed");
        const control = seedAt >= 0 ? values[seedAt + 1] : undefined;
        if (
          typeof control === "string" &&
          ["fixed", "increment", "decrement", "randomize"].includes(control)
        ) {
          values.splice(seedAt + 1, 1);
          this.unknown(
            "comfy_blueprint_frontend_field",
            `node "${expandedId}" seed control widget "${control}" is frontend-only (regenerate behavior); it does not reach the compiled prompt and stays verbatim in the retained source`,
            expandedId,
            "control_after_generate",
          );
        }
      }
      if (values.length !== widgetNames.length) {
        this.error(
          "comfy_blueprint_widget_mismatch",
          `node "${expandedId}" (${ty}) widgets_values has ${values.length} values for ${widgetNames.length} widget inputs (${widgetNames.join(", ")}); align the frontend widgets with the observed schema or re-save the workflow`,
          expandedId,
          "widgets_values",
        );
      } else {
        widgetNames.forEach((name, at) => {
          compiled[name] = values[at];
        });
      }
    } else if (isRecord(rawWidgets)) {
      for (const [key, value] of Object.entries(rawWidgets)) {
        if (widgetNames.includes(key)) {
          compiled[key] = value;
        } else {
          this.error(
            "comfy_blueprint_widget_mismatch",
            `node "${expandedId}" (${ty}) widgets_values names "${key}", which is not one of its widget inputs (${widgetNames.join(", ")}); the value is refused, never dropped`,
            expandedId,
            key,
          );
        }
      }
      for (const name of widgetNames) {
        if (!(name in rawWidgets)) {
          this.error(
            "comfy_blueprint_widget_mismatch",
            `node "${expandedId}" (${ty}) widgets_values is missing widget "${name}"`,
            expandedId,
            name,
          );
        }
      }
    } else if (rawWidgets !== undefined) {
      this.error(
        "comfy_blueprint_widget_mismatch",
        `node "${expandedId}" (${ty}) widgets_values must be an array or a name-keyed object`,
        expandedId,
        "widgets_values",
      );
    }
    const jobs: { name: string; rec: VisLink }[] = [];
    const processed = new Set<number>();
    inputsArr.forEach((entry, slot) => {
      const linkId = entry["link"];
      if (typeof linkId !== "number") return;
      processed.add(linkId);
      const rec = scope.linksById.get(linkId);
      if (rec === undefined) {
        this.error(
          "comfy_blueprint_dangling_reference",
          `node "${expandedId}" input references link ${linkId}, which is not in this scope's links`,
          expandedId,
          typeof entry["name"] === "string" ? entry["name"] : undefined,
        );
        return;
      }
      if (rec.dst !== id) {
        this.error(
          "comfy_blueprint_dangling_reference",
          `link ${linkId} targets node "${rec.dst}" but node "${expandedId}" declares it; the saved link tables disagree`,
          expandedId,
        );
        return;
      }
      const name = inputNameAt(slot);
      if (name === undefined) {
        this.error(
          "comfy_blueprint_invalid_source",
          `node "${expandedId}" input slot ${slot} has no name in the saved inputs or the observed schema; the link cannot be compiled`,
          expandedId,
        );
        return;
      }
      jobs.push({ name, rec });
    });
    for (const rec of scope.links) {
      if (rec.dst === id && !processed.has(rec.id)) {
        const name = inputNameAt(rec.dstSlot);
        if (name === undefined) {
          this.error(
            "comfy_blueprint_invalid_source",
            `link ${rec.id} targets slot ${rec.dstSlot} of node "${expandedId}", which neither the saved inputs nor the observed schema names`,
            expandedId,
          );
        } else {
          jobs.push({ name, rec });
        }
      }
    }
    for (const job of jobs) {
      const resolved = this.resolveSource(scope, job.rec.src, job.rec.srcSlot, []);
      if (resolved === undefined) {
        this.error(
          "comfy_blueprint_dangling_reference",
          `node "${expandedId}" input "${job.name}" link ${job.rec.id} source "${job.rec.src}" cannot be resolved (missing node, reroute cycle, or unbound subgraph boundary)`,
          expandedId,
          job.name,
        );
      } else if (resolved.kind === "literal") {
        compiled[job.name] = resolved.value;
      } else {
        compiled[job.name] = [resolved.nodeId, resolved.slot];
      }
    }
    if (expandedId in prompt) {
      this.error(
        "comfy_blueprint_invalid_source",
        `expanded node id "${expandedId}" is produced twice; the source reuses a visual id inside one scope`,
        expandedId,
      );
      return;
    }
    prompt[expandedId] = { class_type: ty, inputs: compiled };
    if (Object.keys(prompt).length > MAX_NODES) {
      this.error(
        "comfy_blueprint_invalid_source",
        `expanded prompt exceeds the ${MAX_NODES}-node bound`,
        undefined,
        "nodes",
      );
    }
  }
}

/**
 * Import one visual (frontend) workflow document as a
 * blueprint, separately from API import. Relative to the
 * Rust converter this relies on caller-supplied `schemas`
 * keeping served input order (see
 * `comfySchemaSetFromObjectInfo`; the generated bindings are
 * alphabetical and are *not* a widget order). Unsupported
 * frontend-only behavior throws `SaiakeraInputError` with
 * the Rust-stable code and every error message joined; the
 * input document is never mutated or dropped from.
 */
export function importVisualWorkflow(
  source: unknown,
  schemas?: ComfySchemaSet,
): ComfyBlueprint {
  const diagnostics: BpDiagnostic[] = [];
  if (!isRecord(source)) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_invalid_source",
      "error",
      "visual workflow must be a JSON object with a nodes array",
    );
    throwIfErrors(diagnostics);
  }
  const doc = source as Record<string, unknown>;
  const knownTop = new Set([
    "id", "revision", "last_node_id", "last_link_id", "nodes", "links",
    "groups", "config", "extra", "version", "definitions", "state",
  ]);
  for (const key of Object.keys(doc)) {
    if (!knownTop.has(key)) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_unknown_field",
        "unknown",
        `visual workflow field "${key}" is outside the imported shape; preserved verbatim in the retained source`,
        undefined,
        key,
      );
    }
  }
  if (isRecord(doc["extra"]) && doc["extra"]["linearMode"] === true) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_frontend_unsupported",
      "error",
      "workflow carries App Mode bindings (extra.linearMode); import it with App Mode off, or bind the app inputs as regular nodes first",
      undefined,
      "extra.linearMode",
    );
  }
  if (Array.isArray(doc["groups"]) && doc["groups"].length > 0) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_frontend_field",
      "unknown",
      `${doc["groups"].length} canvas group(s) are presentation-only; they do not reach the compiled prompt and stay verbatim in the retained source`,
      undefined,
      "groups",
    );
  }
  const definitions = new Map<string, Record<string, unknown>>();
  if (isRecord(doc["definitions"])) {
    for (const key of Object.keys(doc["definitions"])) {
      if (key !== "subgraphs") {
        pushDiag(
          diagnostics,
          "comfy_blueprint_unknown_field",
          "unknown",
          `definitions field "${key}" is outside the imported subgraph shape; preserved verbatim in the retained source`,
          undefined,
          `definitions.${key}`,
        );
      }
    }
    const subgraphs = Array.isArray(doc["definitions"]["subgraphs"])
      ? doc["definitions"]["subgraphs"]
      : [];
    for (const def of subgraphs) {
      if (isRecord(def) && typeof def["id"] === "string" && def["id"] !== "") {
        definitions.set(def["id"], def);
      } else {
        pushDiag(
          diagnostics,
          "comfy_blueprint_invalid_source",
          "error",
          "subgraph definition without a string id cannot be expanded",
          undefined,
          "definitions.subgraphs",
        );
      }
    }
  }
  if (!Array.isArray(doc["nodes"])) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_invalid_source",
      "error",
      "visual workflow has no nodes array",
      undefined,
      "nodes",
    );
    throwIfErrors(diagnostics);
  }
  const { malformed } = parseVisLinks(doc["links"]);
  if (malformed > 0) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_invalid_source",
      "error",
      `${malformed} link ${malformed === 1 ? "entry matches" : "entries match"} neither the tuple nor the object link shape`,
      undefined,
      "links",
    );
  }
  const converter = new VisualConverter(schemas, definitions);
  const scopeDoc: Record<string, unknown> = {
    nodes: doc["nodes"],
    links: doc["links"],
  };
  const topScope = converter.scopeFor(scopeDoc, "", 0, []);
  const prompt: PromptMap = {};
  converter.convert(
    topScope,
    (doc["nodes"] as unknown[]).filter(isRecord),
    prompt,
  );
  for (const id of definitions.keys()) {
    if (!converter.usedDefinitions.includes(id)) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_unknown_field",
        "unknown",
        `subgraph definition "${id}" is preserved in the retained source but no instance expands it`,
        undefined,
        "definitions.subgraphs",
      );
    }
  }
  diagnostics.push(...converter.diagnostics);
  throwIfErrors(diagnostics);
  checkPromptLinks(prompt, diagnostics);
  throwIfErrors(diagnostics);
  return {
    schema: "saiakera.comfy-blueprint.v1",
    source_kind: "visual_workflow",
    source_digest: "",
    source: deepClone(source),
    catalog_revision: schemas?.catalogRevision ?? "",
    prompt,
    workflow_digest: "",
    ports: derivePorts(prompt, schemas),
    requirements: requirementsForPrompt(prompt, schemas),
    ...(diagnostics.length > 0 ? { diagnostics } : {}),
    ...(converter.expanded.length > 0 ? { expanded_subgraphs: converter.expanded } : {}),
  } as unknown as ComfyBlueprint;
}

function validFragmentName(name: string): boolean {
  return (
    name.length >= 1 &&
    name.length <= 64 &&
    !name.includes("/") &&
    [...name].every((char) => char > " " && char !== "\u007f")
  );
}

function promptOf(blueprint: ComfyBlueprint): PromptMap {
  return blueprint.prompt as PromptMap;
}

/**
 * Compose two imported fragments through explicit named
 * ports (AC2 mirror): ids remap to stable
 * `"<fragment>/<original>"` forms, internal links follow,
 * each connection rewires one target input to one named
 * source port, and both sources stay retained in the
 * manifest. With `schemas`, requirements are re-derived
 * over the composed prompt; without, fragment manifests
 * merge under composed ids. Unknown ports and duplicate
 * targets throw with Rust-stable codes.
 */
export function composeBlueprints(
  leftName: string,
  left: ComfyBlueprint,
  rightName: string,
  right: ComfyBlueprint,
  connections: readonly ComfyBlueprintConnection[] = [],
  schemas?: ComfySchemaSet,
): ComfyComposedBlueprint {
  const diagnostics: BpDiagnostic[] = [];
  for (const name of [leftName, rightName]) {
    if (!validFragmentName(name)) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_connection_invalid",
        "error",
        `fragment name ${JSON.stringify(name)} must be 1..64 visible characters without '/'`,
        undefined,
        "fragment",
      );
    }
  }
  if (leftName === rightName) {
    pushDiag(
      diagnostics,
      "comfy_blueprint_connection_invalid",
      "error",
      "the two fragment names must differ",
      undefined,
      "fragment",
    );
  }
  throwIfErrors(diagnostics);
  const fragments: [string, ComfyBlueprint][] = [
    [leftName, left],
    [rightName, right],
  ];
  const findFragment = (name: string): ComfyBlueprint | undefined =>
    fragments.find(([entryName]) => entryName === name)?.[1];
  const idMap: ComfyComposedBlueprint["id_map"] = [];
  const prompt: PromptMap = {};
  for (const [name, blueprint] of fragments) {
    const source = promptOf(blueprint);
    if (!isRecord(source)) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_invalid_source",
        "error",
        `fragment "${name}" prompt is not a node object`,
        undefined,
        "prompt",
      );
      continue;
    }
    const remap = new Map<string, string>();
    for (const originalId of Object.keys(source).sort()) {
      const composedId = `${name}/${originalId}`;
      remap.set(originalId, composedId);
      idMap.push({ fragment: name, original_id: originalId, composed_id: composedId });
    }
    for (const [originalId, node] of Object.entries(source)) {
      const cloned = deepClone(node) as PromptNode;
      const inputs = isRecord(cloned.inputs) ? cloned.inputs : {};
      for (const [inputName, value] of Object.entries(inputs)) {
        const link = asPromptLink(value);
        if (link !== undefined) {
          const target = remap.get(link[0]);
          if (target === undefined) {
            pushDiag(
              diagnostics,
              "comfy_blueprint_dangling_reference",
              "error",
              `fragment "${name}" node "${originalId}" input "${inputName}" links from "${link[0]}", which the remap does not contain`,
              originalId,
              inputName,
            );
          } else {
            inputs[inputName] = [target, link[1]];
          }
        }
      }
      prompt[remap.get(originalId) as string] = cloned;
    }
  }
  throwIfErrors(diagnostics);
  const targets = new Set<string>();
  for (const connection of connections) {
    const fromBlueprint = findFragment(connection.from_fragment);
    if (fromBlueprint === undefined) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_connection_invalid",
        "error",
        `connection from_fragment ${JSON.stringify(connection.from_fragment)} names neither "${leftName}" nor "${rightName}"`,
        undefined,
        "from_fragment",
      );
      continue;
    }
    const toBlueprint = findFragment(connection.to_fragment);
    if (toBlueprint === undefined) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_connection_invalid",
        "error",
        `connection to_fragment ${JSON.stringify(connection.to_fragment)} names neither "${leftName}" nor "${rightName}"`,
        undefined,
        "to_fragment",
      );
      continue;
    }
    const port = fromBlueprint.ports.find((entry) => entry.name === connection.from_port);
    if (port === undefined) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_port_unknown",
        "error",
        `fragment "${connection.from_fragment}" spells no port ${JSON.stringify(connection.from_port)}; available ports: ${fromBlueprint.ports.map((entry) => entry.name).join(", ")}`,
        connection.to_node_id,
        connection.to_input,
      );
      continue;
    }
    if (!(connection.to_node_id in promptOf(toBlueprint))) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_connection_invalid",
        "error",
        `fragment "${connection.to_fragment}" has no node ${JSON.stringify(connection.to_node_id)} to rewire`,
        connection.to_node_id,
        connection.to_input,
      );
      continue;
    }
    const targetKey = `${connection.to_fragment}\0${connection.to_node_id}\0${connection.to_input}`;
    if (targets.has(targetKey)) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_connection_invalid",
        "error",
        `two connections rewire "${connection.to_node_id}.${connection.to_input}" of fragment "${connection.to_fragment}"; the second would silently overwrite the first`,
        connection.to_node_id,
        connection.to_input,
      );
      continue;
    }
    targets.add(targetKey);
    if (port.port_type === "unknown" && schemas === undefined) {
      pushDiag(
        diagnostics,
        "comfy_blueprint_unknown_field",
        "unknown",
        `connection from port "${connection.from_port}" of fragment "${connection.from_fragment}" has unknown type; it is wired by name and stays unresolved until a catalog snapshot types it`,
        connection.to_node_id,
        connection.to_input,
      );
    }
    const composedTo = prompt[`${connection.to_fragment}/${connection.to_node_id}`] as PromptNode;
    composedTo.inputs[connection.to_input] = [
      `${connection.from_fragment}/${port.node_id}`,
      port.output_index,
    ];
  }
  throwIfErrors(diagnostics);
  let requirements: ComfyGraphRequirements;
  if (schemas !== undefined) {
    requirements = requirementsForPrompt(prompt, schemas);
  } else {
    const mergedNodes: ComfyGraphRequirements["nodes"] = [];
    const packages = new Set<string>();
    const models: ComfyGraphRequirements["models"] = [];
    const unresolved = new Set<string>();
    for (const [name, blueprint] of fragments) {
      for (const node of blueprint.requirements.nodes) {
        mergedNodes.push({ ...node, node_id: `${name}/${node.node_id}` });
      }
      for (const pkg of blueprint.requirements.node_packages ?? []) packages.add(pkg);
      for (const model of blueprint.requirements.models ?? []) {
        if (!models.some((entry) => JSON.stringify(entry) === JSON.stringify(model))) {
          models.push(model);
        }
      }
      for (const entry of blueprint.requirements.unresolved ?? []) {
        unresolved.add(`fragment "${name}": ${entry}`);
      }
    }
    requirements = {
      schema: "saiakera.comfy-graph-requirements.v1",
      catalog_revision: "",
      nodes: mergedNodes,
      ...(packages.size > 0 ? { node_packages: [...packages].sort() } : {}),
      ...(models.length > 0 ? { models } : {}),
      ...(unresolved.size > 0 ? { unresolved: [...unresolved].slice(0, 64) } : {}),
    };
  }
  return {
    schema: "saiakera.comfy-blueprint-composition.v1",
    catalog_revision: schemas?.catalogRevision ?? "",
    prompt,
    workflow_digest: "",
    sources: fragments.map(([name, blueprint]) => ({
      name,
      source_kind: blueprint.source_kind,
      source_digest: blueprint.source_digest,
      prompt_digest: blueprint.workflow_digest,
      source: blueprint.source,
    })),
    id_map: idMap,
    connections: connections.map((connection) => ({ ...connection })),
    ports: derivePorts(prompt, schemas),
    requirements,
    ...(diagnostics.length > 0 ? { diagnostics } : {}),
  } as unknown as ComfyComposedBlueprint;
}

/** Exact JSON document of a compiled/composed prompt, ready
 * for `comfySubmitImage` (`workflowJson`) or a workflow file. */
export function blueprintPromptJson(
  blueprint: ComfyBlueprint | ComfyComposedBlueprint,
): string {
  return JSON.stringify(blueprint.prompt);
}

