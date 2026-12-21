// Editable eight-panel storyboard (SAI-177, Orbe v2.1):
// the SAI-153 decisive events arranged as a printable
// board.
//
// `sai.board(film, options)` evaluates an installed
// orrery plan in exactly one transport run over Rust's
// storyboard manifest (`storyboard -`): Rust reuses the
// review selection, encodes zero images, and enriches each
// panel with its declared camera, action, exact duration,
// optional caller-declared dialogue and source revision.
// The manifest is retained on the client, and caption
// edits mirror Rust's order and codes as pure local reads
// over that retained board (`stale_board_revision`,
// `invalid_caption`, `unknown_panel`, `nothing_to_undo`) —
// text edits draw nothing and approve no take. Materializing
// stills and exporting the printable page stay host-side
// (Rust session and CLI); no payload ever travels here.
//
// Planning is pure (zero host calls): the limit, look and
// cursor policies and the dialogue shape are judged locally
// first, with the same stable codes Rust enforces
// authoritatively.

import { SaiakeraPlanError } from "./authoring.js";
import type { OrreryPlanWireView } from "./compare.js";
import { SaiakeraInputError, SaiakeraTransportError } from "./errors.js";
import type { OrreryPlan } from "./orrery.js";
import { Seed, seedFromField } from "./seed.js";

/** Schema identifier of a Rust board manifest (`STORYBOARD_SCHEMA`). */
export const STORYBOARD_SCHEMA = "saiakera.storyboard.v1";
/** Maximum panels one board page returns (Rust policy). */
export const MAX_BOARD_PANELS = 8;
/** Maximum characters one caption may carry (Rust policy). */
export const MAX_CAPTION_CHARS = 200;
/** Permitted look words, in declaration order (Rust `LOOK_WORDS`). */
export const BOARD_LOOK_WORDS: readonly string[] = ["neutral", "blue-night"];

/** Options of one board request; omitted fields read the defaults. */
export interface StoryboardOptionsInput {
  readonly limit?: number;
  readonly look?: string;
  readonly cursor?: number;
  /** Caller-declared dialogue keyed by stable event id. */
  readonly dialogue?: Readonly<Record<string, string>>;
}

/** One planned board request: exactly what Rust consumes. */
export interface StoryboardRequestWire {
  readonly orrery_plan: OrreryPlanWireView;
  readonly limit: number;
  readonly look: string;
  readonly cursor?: number;
  readonly dialogue?: Readonly<Record<string, string>>;
  readonly operation: "manifest";
}

function planWireOf(film: OrreryPlan): OrreryPlanWireView {
  return {
    version: film.version,
    recipe: film.recipe,
    root: film.root,
    subject: film.subject,
    seed: film.seed,
    style: film.style,
    anchor: film.anchor,
    camera: film.camera,
    goals: [...film.goals],
    freeze: { from: film.freeze.from, until: film.freeze.until },
    frames: film.frames,
    fps: film.fps,
    parameters: film.parameters.map((param) => ({
      name: param.name,
      value: param.value,
      unit: param.unit,
    })),
  };
}

/**
 * Plan one board over an installed orrery plan. Pure local
 * composition — zero host calls; the planned wire document
 * is what one `storyboard -` run carries to Rust. Rust
 * re-judges every field authoritatively.
 */
export function planBoard(
  film: OrreryPlan,
  options: StoryboardOptionsInput = {},
): StoryboardRequestWire {
  if (film === null || typeof film !== "object" || (film as { kind?: unknown }).kind !== "orrery") {
    throw new SaiakeraPlanError(
      "board needs an installed orrery plan (sai.direct({ scene: \"orrery\", ... }) or sai.recipe(\"orrery\", ...).plan())",
    );
  }
  const limit = options.limit ?? MAX_BOARD_PANELS;
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > MAX_BOARD_PANELS) {
    throw new SaiakeraPlanError(
      `invalid_limit: limit ${String(limit)} is outside the admitted 1..=${MAX_BOARD_PANELS} policy`,
    );
  }
  const look = options.look ?? "neutral";
  if (!BOARD_LOOK_WORDS.includes(look)) {
    throw new SaiakeraPlanError(
      `invalid_look: unknown look "${look}"; permitted choices: ${BOARD_LOOK_WORDS.join(", ")}`,
    );
  }
  if (
    options.cursor !== undefined &&
    (!Number.isSafeInteger(options.cursor) || options.cursor < 0)
  ) {
    throw new SaiakeraPlanError(
      `invalid_cursor: cursor ${String(options.cursor)} is not a non-negative offset`,
    );
  }
  let dialogue: Readonly<Record<string, string>> | undefined;
  if (options.dialogue !== undefined) {
    dialogue = {};
    for (const [eventId, text] of Object.entries(options.dialogue)) {
      if (typeof text !== "string") {
        throw new SaiakeraPlanError(
          `invalid_dialogue: dialogue for event "${eventId}" is not a string`,
        );
      }
      (dialogue as Record<string, string>)[eventId] = text;
    }
  }
  return {
    orrery_plan: planWireOf(film),
    limit,
    look,
    ...(options.cursor === undefined ? {} : { cursor: options.cursor }),
    ...(dialogue === undefined ? {} : { dialogue }),
    operation: "manifest",
  };
}

/** Declared camera of a panel's shot, verbatim from Rust. */
export interface BoardCameraView {
  readonly shot: string;
  readonly mode: string;
  readonly eye: readonly [number, number, number];
  readonly target: readonly [number, number, number];
  readonly fovDeg: number;
}

/** Exact shot duration: frames plus the reduced seconds fraction. */
export interface BoardDurationView {
  readonly frames: number;
  readonly secondsNumerator: number;
  readonly secondsDenominator: number;
  readonly seconds: number;
}

/** One board panel: a selected event with its editable caption. */
export interface BoardPanelView {
  readonly index: number;
  readonly shot: string;
  readonly subject: string;
  readonly eventId: string;
  readonly reason: string;
  readonly montage: number;
  readonly local: number;
  readonly world: number;
  readonly shotRange: readonly [number, number];
  readonly camera: BoardCameraView;
  readonly cameraDigest: string;
  readonly action: string;
  readonly duration: BoardDurationView;
  readonly dialogue: string | null;
  readonly caption: string;
  readonly captionEdited: boolean;
  readonly sourceRevision: string;
  readonly evidenceRef: string;
  readonly stillRef: string;
  readonly poseDigest: string;
}

/** Exact coverage claim: named frames only, never complete. */
export interface BoardCoverageView {
  readonly kind: string;
  readonly coversAllFrames: boolean;
  readonly completeIntervalCheck: boolean;
  readonly checkedFrames: number;
  readonly totalFrames: number;
}

/** Per-call accounting of the manifest build; encodings stay 0. */
export interface BoardCountersView {
  readonly preparations: number;
  readonly worldsResolved: number;
  readonly projections: number;
  readonly encodings: number;
  readonly encodedBytes: number;
  readonly bytesAttached: number;
  readonly rasterizations: number;
}

/** Bounded board manifest: the eight-panel arrangement, image-free. */
export interface BoardManifestView {
  readonly schema: typeof STORYBOARD_SCHEMA;
  readonly sourceRevision: string;
  readonly boardRevision: string;
  readonly subject: string;
  /** Exact invocation seed (the client shields it from rounding). */
  readonly seed: Seed;
  readonly mode: string;
  readonly look: string;
  readonly coverage: BoardCoverageView;
  readonly panels: readonly BoardPanelView[];
  readonly omitted: readonly { eventId: string; montage: number; reason: string }[];
  readonly continuation: string | null;
  readonly counters: BoardCountersView;
  readonly approvesTake: boolean;
}

/** Live editable board state after caption edits. */
export interface BoardViewView {
  readonly schema: typeof STORYBOARD_SCHEMA;
  readonly sourceRevision: string;
  readonly boardRevision: string;
  readonly editCount: number;
  readonly approvesTake: boolean;
  readonly panels: readonly BoardPanelView[];
  readonly invalidatedPanels: readonly number[];
  readonly rasterizations: number;
}

function asRecord(value: unknown, what: string): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new SaiakeraTransportError(`${what} is not an object`);
  }
  return value as Record<string, unknown>;
}

function reqString(record: Record<string, unknown>, key: string, what: string): string {
  const value = record[key];
  if (typeof value !== "string") {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a string`);
  }
  return value;
}

function reqNumber(record: Record<string, unknown>, key: string, what: string): number {
  const value = record[key];
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a finite number`);
  }
  return value;
}

function reqArray(record: Record<string, unknown>, key: string, what: string): unknown[] {
  const value = record[key];
  if (!Array.isArray(value)) {
    throw new SaiakeraTransportError(`${what} field "${key}" is not an array`);
  }
  return value;
}

function optString(record: Record<string, unknown>, key: string, what: string): string | null {
  const value = record[key];
  if (value === null || value === undefined) {
    return null;
  }
  if (typeof value !== "string") {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a string or null`);
  }
  return value;
}

function reqTriple(record: Record<string, unknown>, key: string, what: string): readonly [number, number, number] {
  const values = reqArray(record, key, what);
  const nums = values.map((value) => {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new SaiakeraTransportError(`${what} field "${key}" is not a number triple`);
    }
    return value;
  });
  if (nums.length !== 3) {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a number triple`);
  }
  return [nums[0] as number, nums[1] as number, nums[2] as number] as const;
}

function parsePanel(entry: unknown, index: number): BoardPanelView {
  const what = `board panel ${index}`;
  const panel = asRecord(entry, what);
  const cameraRaw = asRecord(panel["camera"], `${what} camera`);
  const durationRaw = asRecord(panel["duration"], `${what} duration`);
  const range = reqArray(panel, "shot_range", what);
  const from = range[0];
  const until = range[1];
  if (typeof from !== "number" || typeof until !== "number") {
    throw new SaiakeraTransportError(`${what} shot_range is not a frame pair`);
  }
  return {
    index: reqNumber(panel, "index", what),
    shot: reqString(panel, "shot", what),
    subject: reqString(panel, "subject", what),
    eventId: reqString(panel, "event_id", what),
    reason: reqString(panel, "reason", what),
    montage: reqNumber(panel, "montage", what),
    local: reqNumber(panel, "local", what),
    world: reqNumber(panel, "world", what),
    shotRange: [from, until] as const,
    camera: {
      shot: reqString(cameraRaw, "shot", `${what} camera`),
      mode: reqString(cameraRaw, "mode", `${what} camera`),
      eye: reqTriple(cameraRaw, "eye", `${what} camera`),
      target: reqTriple(cameraRaw, "target", `${what} camera`),
      fovDeg: reqNumber(cameraRaw, "fov_deg", `${what} camera`),
    },
    cameraDigest: reqString(panel, "camera_digest", what),
    action: reqString(panel, "action", what),
    duration: {
      frames: reqNumber(durationRaw, "frames", `${what} duration`),
      secondsNumerator: reqNumber(durationRaw, "seconds_numerator", `${what} duration`),
      secondsDenominator: reqNumber(durationRaw, "seconds_denominator", `${what} duration`),
      seconds: reqNumber(durationRaw, "seconds", `${what} duration`),
    },
    dialogue: optString(panel, "dialogue", what),
    caption: reqString(panel, "caption", what),
    captionEdited: panel["caption_edited"] === true,
    sourceRevision: reqString(panel, "source_revision", what),
    evidenceRef: reqString(panel, "evidence_ref", what),
    stillRef: reqString(panel, "still_ref", what),
    poseDigest: reqString(panel, "pose_digest", what),
  };
}

function parsePanels(record: Record<string, unknown>, what: string): BoardPanelView[] {
  return reqArray(record, "panels", what).map((entry, index) => parsePanel(entry, index));
}

/** Parse a Rust board manifest into the typed view. */
export function parseBoardManifest(raw: unknown): BoardManifestView {
  const record = asRecord(raw, "board manifest");
  const schema = reqString(record, "schema", "board manifest");
  if (schema !== STORYBOARD_SCHEMA) {
    throw new SaiakeraTransportError(
      `board manifest schema "${schema}" is not "${STORYBOARD_SCHEMA}"`,
    );
  }
  const coverageRaw = asRecord(record["coverage"], "board coverage");
  const countersRaw = asRecord(record["counters"], "board counters");
  return {
    schema: STORYBOARD_SCHEMA,
    sourceRevision: reqString(record, "source_revision", "board manifest"),
    boardRevision: reqString(record, "board_revision", "board manifest"),
    subject: reqString(record, "subject", "board manifest"),
    seed: seedFromField(record["seed"]) ?? (() => {
      throw new SaiakeraTransportError("board manifest field \"seed\" is not an exact seed");
    })(),
    mode: reqString(record, "mode", "board manifest"),
    look: reqString(record, "look", "board manifest"),
    coverage: {
      kind: reqString(coverageRaw, "kind", "board coverage"),
      coversAllFrames: coverageRaw["covers_all_frames"] === true,
      completeIntervalCheck: coverageRaw["complete_interval_check"] === true,
      checkedFrames: reqNumber(coverageRaw, "checked_frames", "board coverage"),
      totalFrames: reqNumber(coverageRaw, "total_frames", "board coverage"),
    },
    panels: parsePanels(record, "board manifest"),
    omitted: reqArray(record, "omitted", "board manifest").map((entry, index) => {
      const omitted = asRecord(entry, `board omitted ${index}`);
      return {
        eventId: reqString(omitted, "event_id", `board omitted ${index}`),
        montage: reqNumber(omitted, "montage", `board omitted ${index}`),
        reason: reqString(omitted, "reason", `board omitted ${index}`),
      };
    }),
    continuation: optString(record, "continuation", "board manifest"),
    counters: {
      preparations: reqNumber(countersRaw, "preparations", "board counters"),
      worldsResolved: reqNumber(countersRaw, "worlds_resolved", "board counters"),
      projections: reqNumber(countersRaw, "projections", "board counters"),
      encodings: reqNumber(countersRaw, "encodings", "board counters"),
      encodedBytes: reqNumber(countersRaw, "encoded_bytes", "board counters"),
      bytesAttached: reqNumber(countersRaw, "bytes_attached", "board counters"),
      rasterizations: reqNumber(countersRaw, "rasterizations", "board counters"),
    },
    approvesTake: record["approves_take"] === true,
  };
}

/** Parse a Rust board view (post-edit state) into the typed view. */
export function parseBoardView(raw: unknown): BoardViewView {
  const record = asRecord(raw, "board view");
  const schema = reqString(record, "schema", "board view");
  if (schema !== STORYBOARD_SCHEMA) {
    throw new SaiakeraTransportError(`board view schema "${schema}" is not "${STORYBOARD_SCHEMA}"`);
  }
  return {
    schema: STORYBOARD_SCHEMA,
    sourceRevision: reqString(record, "source_revision", "board view"),
    boardRevision: reqString(record, "board_revision", "board view"),
    editCount: reqNumber(record, "edit_count", "board view"),
    approvesTake: record["approves_take"] === true,
    panels: parsePanels(record, "board view"),
    invalidatedPanels: reqArray(record, "invalidated_panels", "board view").map((entry) => {
      if (typeof entry !== "number" || !Number.isFinite(entry)) {
        throw new SaiakeraTransportError("board view invalidated_panels holds a non-number");
      }
      return entry;
    }),
    rasterizations: reqNumber(record, "rasterizations", "board view"),
  };
}

/** One reversible caption edit kept for undo (local mirror). */
export interface BoardCaptionHistory {
  readonly panel: number;
  readonly previousCaption: string;
  readonly previousEdited: boolean;
  readonly previousEditCount: number;
}

/**
 * Retained editable state over one manifest: the live view
 * plus the undo history Rust keeps host-side. Caption text
 * is declared data, so edits here are pure local reads in
 * Rust's order (`stale_board_revision`, then
 * `invalid_caption`, then `unknown_panel`); they draw
 * nothing and approve no take. Materialization and sheet
 * export remain host operations.
 */
export interface BoardEditState {
  readonly board: BoardViewView;
  readonly history: readonly BoardCaptionHistory[];
}

/** Initial editable state over one fresh manifest (edit 0). */
export function boardEditState(manifest: BoardManifestView): BoardEditState {
  return {
    board: {
      schema: STORYBOARD_SCHEMA,
      sourceRevision: manifest.sourceRevision,
      boardRevision: manifest.boardRevision,
      editCount: 0,
      approvesTake: false,
      panels: manifest.panels,
      invalidatedPanels: [],
      rasterizations: manifest.counters.rasterizations,
    },
    history: [],
  };
}

function checkBoardRevision(state: BoardEditState, expected: string): void {
  if (expected !== state.board.boardRevision) {
    throw new SaiakeraInputError(
      "stale_board_revision",
      `the edit binds board revision ${expected}, but the board is at ${state.board.boardRevision}`,
      "expected_board_revision",
    );
  }
}

/** Edit one caption in the retained state (pure; returns new state). */
export function editBoardCaption(
  state: BoardEditState,
  panel: number,
  caption: string,
  expectedBoardRevision: string,
): BoardEditState {
  checkBoardRevision(state, expectedBoardRevision);
  if ([...caption].length > MAX_CAPTION_CHARS) {
    throw new SaiakeraInputError(
      "invalid_caption",
      `caption carries ${[...caption].length} characters over the ${MAX_CAPTION_CHARS} cap`,
      "caption",
    );
  }
  const target = state.board.panels.find((candidate) => candidate.index === panel);
  if (target === undefined) {
    throw new SaiakeraInputError(
      "unknown_panel",
      `panel ${panel} is outside the board's ${state.board.panels.length} panel(s)`,
      "panel",
    );
  }
  const editCount = state.board.editCount + 1;
  const invalidated = [...new Set([...state.board.invalidatedPanels, panel])].sort(
    (a, b) => a - b,
  );
  return {
    board: {
      ...state.board,
      boardRevision: `${state.board.sourceRevision}#e${editCount}`,
      editCount,
      panels: state.board.panels.map((candidate) =>
        candidate.index === panel
          ? { ...candidate, caption, captionEdited: true }
          : candidate,
      ),
      invalidatedPanels: invalidated,
    },
    history: [
      ...state.history,
      {
        panel,
        previousCaption: target.caption,
        previousEdited: target.captionEdited,
        previousEditCount: state.board.editCount,
      },
    ],
  };
}

/** Undo the last caption edit in the retained state (pure). */
export function undoBoardCaption(
  state: BoardEditState,
  expectedBoardRevision: string,
): BoardEditState {
  checkBoardRevision(state, expectedBoardRevision);
  const last = state.history[state.history.length - 1];
  if (last === undefined) {
    throw new SaiakeraInputError(
      "nothing_to_undo",
      "no caption edit stands to undo",
      "undo",
    );
  }
  const invalidated = [...new Set([...state.board.invalidatedPanels, last.panel])].sort(
    (a, b) => a - b,
  );
  return {
    board: {
      ...state.board,
      boardRevision: `${state.board.sourceRevision}#e${last.previousEditCount}`,
      editCount: last.previousEditCount,
      panels: state.board.panels.map((candidate) =>
        candidate.index === last.panel
          ? {
              ...candidate,
              caption: last.previousCaption,
              captionEdited: last.previousEdited,
            }
          : candidate,
      ),
      invalidatedPanels: invalidated,
    },
    history: state.history.slice(0, -1),
  };
}
