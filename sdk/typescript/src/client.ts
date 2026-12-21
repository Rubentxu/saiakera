// The typed client (SAI-147): short programs over the installed
// engine, one domain call per method, one transport run per call.
//
// Every method maps to exactly one CLI invocation of the same
// contract the MCP and CLI surfaces publish:
//
// - `version()`        -> `version --json`
// - `capabilities()`   -> `capabilities --json`
// - `topic(query)`     -> `capabilities --topic QUERY`
// - `describe(name)`   -> `capabilities --describe NAME`
// - `schemas()`        -> `schema`
// - `clockRange(...)`  -> `clock-range FILM START END` (one call
//   for the whole bounded range; rows are located by Rust, never
//   measured or drawn per frame here)
// - `measureModules()` -> `modules SCENE [--seed=N] [--frame=N]`
//
// No clock arithmetic, range validation or measurement rule is
// re-implemented here: invalid frames, oversized ranges and
// invalid scenes are rejected by Rust and surface as
// SaiakeraInputError with Rust's stable code. The only exit-code
// interpretation is the published one: `modules` exiting 2 with a
// valid report is a measured negative observation and returns as
// a typed result, while exit 1 stays an input error (AC6).

import {
  BaseRevision,
  EffectiveRevision,
  FilmId,
  LocalFrame,
  MontageFrame,
  ShotId,
  TakeId,
  WorldFrame,
  baseRevision,
  effectiveRevision,
  filmId,
  frameNumber,
  localFrame,
  montageFrame,
  shotId,
  takeId,
  worldFrame,
} from "./brands.js";
import {
  CapabilitiesReport,
  DescribeCard,
  TopicReport,
  VersionReport,
} from "./discovery-types.js";
import { SaiakeraInputError, SaiakeraTransportError } from "./errors.js";
import {
  AuthoringPlan,
  DirectIntent,
  FilmBuilder,
  FilmIntent,
  SaiakeraPlanError,
  planDirect,
} from "./authoring.js";
import { Seed, protectBigIntegers, seedFromField, seedFromWire, seedToWire } from "./seed.js";
import type { Film as FilmDocument } from "./generated.js";
import {
  OrreryDirectIntent,
  OrreryPlan,
  OrreryRecipeBuilder,
  orreryRecipe,
  planOrreryDirect,
} from "./orrery.js";
import { CliTransport, Transport, TransportResponse } from "./transport.js";

/** Wire row of a clock-range reading, with the three clocks branded. */
export interface ClockRangeRowView {
  montage: MontageFrame;
  shot: ShotId;
  local: LocalFrame;
  world: WorldFrame;
}

/** A declared zero-rate pause intersecting the queried range. */
export interface ClockPauseView {
  shot: ShotId;
  /** First montage frame of the pause intersection (included). */
  start: MontageFrame;
  /** First montage frame after the pause intersection (excluded). */
  end: MontageFrame;
  /** The single world frame read throughout the pause. */
  world: WorldFrame;
}

/**
 * Result of one clock-range call. The transport envelope distinguishes
 * the base document revision from the effective selected-assembly
 * revision: the CLI resolves the film file itself (no take store), so
 * `selectedTakeId` is null and the effective revision equals the base;
 * a take-aware injected transport leaves `baseRevision` null instead
 * of inventing one.
 */
export interface ClockRangeResult {
  schema: "saiakera.film.clock-range.v1";
  film: FilmId;
  baseRevision: BaseRevision | null;
  effectiveRevision: EffectiveRevision;
  selectedTakeId: TakeId | null;
  start: MontageFrame;
  end: MontageFrame;
  rows: ClockRangeRowView[];
  pauses: ClockPauseView[];
}

/** Per-frame measurement inside a modules report (measured evidence). */
export interface ModulesMeasurement {
  subject: string;
  diagnostic: string;
  isolated_px: number;
  visible_px: number;
  occluded_px: number;
  clipped: boolean;
  occluded_by: string | null;
  depth_cm: number | null;
  passed: boolean;
}

/**
 * A modules measurement report. `appearance.semilla` is decimal
 * text (the exact-wire form shields it from JSON.parse rounding);
 * read it back with `reportSeed`. Extra engine fields are preserved
 * untyped rather than dropped.
 */
export interface ModulesReport {
  schema: string;
  name: string;
  version: number;
  measurement: ModulesMeasurement;
  appearance: {
    vista: string;
    /** Exact decimal seed text; see `reportSeed`. */
    semilla: string;
    instante: number;
    niebla: number;
    ambar: [number, number, number];
    agua_simple: boolean;
    legibilidad_marcada: boolean;
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

/** The exact seed a modules report was rendered with, if present. */
export function reportSeed(report: ModulesReport): Seed | undefined {
  return seedFromField(report.appearance?.semilla);
}

/** Options shared by every client call. */
export interface CallOptions {
  signal?: AbortSignal;
}

/** Options for `clockRange`. */
export interface ClockRangeOptions extends CallOptions {
  /** Film document to read; overrides the client default. */
  filmPath?: string;
}

/** Options for `measureModules`. */
export interface MeasureModulesOptions extends CallOptions {
  /** Exact u64 seed, sent as decimal text in `--seed=N`. */
  seed?: Seed;
  /** Sampled world frame (`--frame=N`, world clock). */
  frame?: WorldFrame;
}

function parseJsonExact(text: string, what: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(protectBigIntegers(text)) as unknown;
  } catch (error) {
    throw new SaiakeraTransportError(
      `${what} did not publish JSON (${error instanceof Error ? error.message : String(error)}): ${excerpt(text)}`,
    );
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new SaiakeraTransportError(`${what} published non-object JSON: ${excerpt(text)}`);
  }
  return parsed as Record<string, unknown>;
}

function excerpt(text: string): string {
  const trimmed = text.trim();
  return trimmed.length <= 240 ? trimmed : `${trimmed.slice(0, 240)}…`;
}

/** Map the CLI's structured stderr error to a typed input error. */
function inputErrorFrom(response: TransportResponse): SaiakeraInputError | undefined {
  try {
    const parsed = JSON.parse(response.stderr) as {
      error?: { code?: unknown; message?: unknown; path?: unknown };
    };
    const error = parsed.error;
    if (error && typeof error.code === "string" && typeof error.message === "string") {
      return new SaiakeraInputError(
        error.code,
        error.message,
        typeof error.path === "string" ? error.path : undefined,
      );
    }
  } catch {
    return undefined;
  }
  return undefined;
}

function stringField(record: Record<string, unknown>, key: string, what: string): string {
  const value = record[key];
  if (typeof value !== "string") {
    throw new SaiakeraTransportError(`${what} is missing string field "${key}"`);
  }
  return value;
}

function numberField(record: Record<string, unknown>, key: string, what: string): number {
  const value = record[key];
  if (typeof value !== "number") {
    throw new SaiakeraTransportError(`${what} is missing numeric field "${key}"`);
  }
  return value;
}

/** Client construction options. */
export interface SaiakeraClientOptions {
  /** Installed binary path for the default CLI transport. */
  binaryPath?: string;
  /** Injected transport; takes precedence over `binaryPath`. */
  transport?: Transport;
  /** Default film document for `clockRange` calls. */
  filmPath?: string;
}

/**
 * Typed client over one injectable transport. Construct with
 * `binaryPath` for the installed binary or with `transport` for an
 * embedded host; both drive the identical result and error model.
 */
export class SaiakeraClient {
  readonly #transport: Transport;
  readonly #filmPath?: string;

  constructor(options: SaiakeraClientOptions = {}) {
    if (options.transport !== undefined) {
      this.#transport = options.transport;
    } else if (options.binaryPath !== undefined) {
      this.#transport = new CliTransport(options.binaryPath);
    } else {
      throw new SaiakeraTransportError(
        "createSaiakeraClient needs a binaryPath (installed saiakera binary) or an injected transport",
      );
    }
    this.#filmPath = options.filmPath;
  }

  /** The transport this client runs over (one run per domain call). */
  get transport(): Transport {
    return this.#transport;
  }

  async #run(args: string[], signal?: AbortSignal): Promise<TransportResponse> {
    return this.#transport.run(signal === undefined ? { args } : { args, signal });
  }

  /** Run expecting exit 0; map a structured exit 1 authoritatively. */
  async #runOk(args: string[], what: string, signal?: AbortSignal): Promise<Record<string, unknown>> {
    const response = await this.#run(args, signal);
    if (response.exitCode === 0) {
      return parseJsonExact(response.stdout, what);
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `${what} failed with exit ${response.exitCode} and no structured error: ${excerpt(response.stderr || response.stdout)}`,
    );
  }

  /** `version --json` for the installed binary. */
  async version(options: CallOptions = {}): Promise<VersionReport> {
    const value = await this.#runOk(["version", "--json"], "version", options.signal);
    return value as unknown as VersionReport;
  }

  /** Full capabilities report, including advertised limits and scope. */
  async capabilities(options: CallOptions = {}): Promise<CapabilitiesReport> {
    const value = await this.#runOk(["capabilities", "--json"], "capabilities", options.signal);
    return value as unknown as CapabilitiesReport;
  }

  /** Compact topic shortlist (at most five operations, 2048 bytes). */
  async topic(query: string, options: CallOptions = {}): Promise<TopicReport> {
    const value = await this.#runOk(
      ["capabilities", "--topic", query],
      "capabilities --topic",
      options.signal,
    );
    return value as unknown as TopicReport;
  }

  /**
   * One operation's signature card: canonical name, typed inputs
   * with units and limits, outputs, effects, stable errors and
   * availability under the current grant. Legacy aliases resolve
   * to the canonical card, exactly as the CLI publishes it.
   */
  async describe(name: string, options: CallOptions = {}): Promise<DescribeCard> {
    const value = await this.#runOk(
      ["capabilities", "--describe", name],
      "capabilities --describe",
      options.signal,
    );
    return value as unknown as DescribeCard;
  }

  /** Load one operation descriptor (its describe card) for planning. */
  async descriptor(name: string, options: CallOptions = {}): Promise<DescribeCard> {
    return this.describe(name, options);
  }

  /**
   * Plan an installed-preset intent against its loaded descriptor
   * (SAI-147 AC7). Pure: starts zero host calls; the returned plan
   * is immutable and carries effective args, provenance and the
   * recipe version. Submit it with `submitPlan`.
   */
  async direct(intent: DirectIntent, descriptor: DescribeCard): Promise<AuthoringPlan>;
  /**
   * Plan the orrery preset (SAI-150 AC8): the short form
   * `sai.direct({ scene: "orrery", seed: 7n })` expands from
   * the installed descriptor to the same plan as the explicit
   * `sai.recipe("orrery", ...)` form. Pure local composition —
   * zero host calls; the expanded native document stays
   * Rust's to produce and validate.
   */
  async direct(intent: OrreryDirectIntent): Promise<OrreryPlan>;
  async direct(
    intent: DirectIntent | OrreryDirectIntent,
    descriptor?: DescribeCard,
  ): Promise<AuthoringPlan | OrreryPlan> {
    if ("scene" in intent) {
      return planOrreryDirect(intent);
    }
    return planDirect(intent, descriptor as DescribeCard);
  }

  /**
   * Start an installed typed recipe (SAI-150): currently the
   * orrery preset. Unknown recipe names fail at planning,
   * offering the permitted choice. Pure until submission.
   */
  recipe(name: string, params?: { seed?: Seed }): OrreryRecipeBuilder {
    if (name !== "orrery") {
      throw new SaiakeraPlanError(
        `unknown recipe "${name}"; permitted choices: orrery`,
      );
    }
    return orreryRecipe(params);
  }

  /**
   * Start the explicit film composition (SAI-147 AC8): chain
   * `.scene(...)` calls on the returned immutable builder, then
   * `.plan()` or `.toFilmDocument()`. Pure until submission.
   */
  film(intent: FilmIntent, descriptor?: DescribeCard): FilmBuilder {
    return new FilmBuilder(
      intent,
      [],
      descriptor?.revision ?? "unbound",
      descriptor?.cache_key ?? null,
    );
  }

  /**
   * Submit an authored plan to the engine (Rust stays
   * authoritative). Clock-range and rehearsal plans run through
   * the existing typed calls; film plans compile to a Film
   * document for the caller to persist and submit through the
   * CLI/MCP film surfaces, where Rust validates it.
   */
  async submitPlan(
    plan: AuthoringPlan,
    options: CallOptions = {},
  ): Promise<ClockRangeResult | ModulesReport | FilmDocument> {
    if (plan.root.kind === "film") {
      const builder = new FilmBuilder(
        plan.root.film,
        [...plan.root.scenes],
        plan.recipeVersion,
        plan.descriptorCacheKey,
      );
      return builder.toFilmDocument();
    }
    if (plan.operation === "clock-range") {
      return this.clockRange(
        {
          start: montageFrame(Number(plan.args["start"])),
          end: montageFrame(Number(plan.args["end"])),
        },
        options,
      );
    }
    if (plan.operation === "rehearsal") {
      const seedRaw = plan.args["seed"];
      const frameRaw = plan.args["frame"];
      return this.measureModules(String(plan.args["scene"]), {
        ...options,
        ...(seedRaw === undefined ? {} : { seed: seedFromWire(String(seedRaw)) }),
        ...(frameRaw === undefined ? {} : { frame: worldFrame(Number(frameRaw)) }),
      });
    }
    throw new SaiakeraPlanError(
      `no installed submission path for operation "${plan.operation}"; planning is supported, submission is not yet wired for it`,
    );
  }

  /** The published JSON Schema map (`schema`), keyed by contract name. */
  async schemas(options: CallOptions = {}): Promise<Record<string, unknown>> {
    return this.#runOk(["schema"], "schema", options.signal);
  }

  /**
   * Read a bounded montage range of a film's clock in one domain
   * call: ordered montage/local/world rows plus declared pauses,
   * drawing nothing. Bounds and emptiness are Rust's call; an
   * invalid range throws SaiakeraInputError with Rust's code.
   */
  async clockRange(
    range: { start: MontageFrame; end: MontageFrame },
    options: ClockRangeOptions = {},
  ): Promise<ClockRangeResult> {
    const filmPath = options.filmPath ?? this.#filmPath;
    if (filmPath === undefined) {
      throw new SaiakeraTransportError(
        "clockRange needs a film document path (per-call filmPath or client default)",
      );
    }
    const value = await this.#runOk(
      ["clock-range", filmPath, String(frameNumber(range.start)), String(frameNumber(range.end))],
      "clock-range",
      options.signal,
    );
    const selectedRaw = value["selected_take_id"];
    const selectedTakeId: TakeId | null =
      selectedRaw === null || selectedRaw === undefined ? null : takeId(String(selectedRaw));
    const wireRevision = stringField(value, "revision", "clock-range envelope");
    const rowsRaw = value["rows"];
    const pausesRaw = value["pauses"];
    if (!Array.isArray(rowsRaw) || !Array.isArray(pausesRaw)) {
      throw new SaiakeraTransportError("clock-range envelope is missing rows/pauses arrays");
    }
    const rows: ClockRangeRowView[] = rowsRaw.map((row) => {
      const record = row as Record<string, unknown>;
      return {
        montage: montageFrame(numberField(record, "montage", "clock-range row")),
        shot: shotId(stringField(record, "shot", "clock-range row")),
        local: localFrame(numberField(record, "local", "clock-range row")),
        world: worldFrame(numberField(record, "world", "clock-range row")),
      };
    });
    const pauses: ClockPauseView[] = pausesRaw.map((pause) => {
      const record = pause as Record<string, unknown>;
      return {
        shot: shotId(stringField(record, "shot", "clock pause")),
        start: montageFrame(numberField(record, "start", "clock pause")),
        end: montageFrame(numberField(record, "end", "clock pause")),
        world: worldFrame(numberField(record, "world", "clock pause")),
      };
    });
    return {
      schema: "saiakera.film.clock-range.v1",
      film: filmId(stringField(value, "film", "clock-range envelope")),
      // The CLI resolves the file's own assembly: no take is
      // selected, so effective and base revision coincide. A
      // take-aware transport names an effective revision whose
      // base it does not publish; say so with null.
      baseRevision: selectedTakeId === null ? baseRevision(wireRevision) : null,
      effectiveRevision: effectiveRevision(wireRevision),
      selectedTakeId,
      start: montageFrame(numberField(value, "start", "clock-range envelope")),
      end: montageFrame(numberField(value, "end", "clock-range envelope")),
      rows,
      pauses,
    };
  }

  /**
   * Measure a modules Assembly scene. Exit 0 (passed) and exit 2
   * (valid negative observation) both return the typed report;
   * exit 1 throws SaiakeraInputError. A measured failure is never
   * retried as a transport failure.
   */
  async measureModules(
    scenePath: string,
    options: MeasureModulesOptions = {},
  ): Promise<ModulesReport> {
    const args = ["modules", scenePath];
    if (options.seed !== undefined) {
      args.push(`--seed=${seedToWire(options.seed)}`);
    }
    if (options.frame !== undefined) {
      args.push(`--frame=${frameNumber(options.frame)}`);
    }
    const response = await this.#run(args, options.signal);
    if (response.exitCode === 0 || response.exitCode === 2) {
      return parseJsonExact(response.stdout, "modules") as unknown as ModulesReport;
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `modules failed with exit ${response.exitCode} and no structured error: ${excerpt(response.stderr || response.stdout)}`,
    );
  }
}

/** Create a client over the installed binary or an injected transport. */
export function createSaiakeraClient(options: SaiakeraClientOptions): SaiakeraClient {
  return new SaiakeraClient(options);
}
