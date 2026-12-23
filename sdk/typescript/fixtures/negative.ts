// Negative compile fixtures (SAI-147 AC2): every misuse below
// must be a compile error. Each line carries @ts-expect-error, so
// `tsc -p tsconfig.check.json` passing proves every misuse is
// still rejected — if a brand ever stops distinguishing, the
// corresponding directive becomes unused and the check fails.
import {
  CodeModeInspectView,
  ComfyGraph,
  ComfyGraphBuilder,
  ComfyImageSubmitRequest,
  CodeModeOverlayArgs,
  Degree,
  DescribeCard,
  EffectiveRevision,
  MontageFrame,
  Radian,
  SaiakeraClient,
  Seed,
  baseRevision,
  circle,
  degrees,
  effectiveRevision,
  filmId,
  geometry,
  localFrame,
  meters,
  montageFrame,
  radians,
  shotId,
  worldFrame,
} from "../src/index.js";

declare const client: SaiakeraClient;
declare const effective: EffectiveRevision;

// Wrong frame kind: a local frame is not a montage bound.
async function wrongFrameKind(): Promise<void> {
  // @ts-expect-error LocalFrame is not a MontageFrame
  await client.clockRange({ start: localFrame(41), end: montageFrame(56) });
  // @ts-expect-error LocalFrame is not a MontageFrame
  await client.clockRange({ start: montageFrame(41), end: localFrame(56) });
  const start: MontageFrame = montageFrame(41);
  // @ts-expect-error a bare number is not a branded frame
  const bare: MontageFrame = 41;
  void start;
  void bare;
}

// Wrong angular unit: degrees are not radians, either way round.
function wrongAngularUnit(): void {
  // @ts-expect-error Degree is not a Radian
  const asRadian: Radian = degrees(30);
  // @ts-expect-error Radian is not a Degree
  const asDegree: Degree = radians(1);
  void asRadian;
  void asDegree;
}

// Incompatible revision handles: base is not effective.
function wrongRevisionHandle(): void {
  // @ts-expect-error BaseRevision is not an EffectiveRevision
  const wrongWay: EffectiveRevision = baseRevision("a".repeat(64));
  // @ts-expect-error EffectiveRevision is not a BaseRevision
  const otherWay: ReturnType<typeof baseRevision> = effective;
  void wrongWay;
  void otherWay;
}

// Incompatible identifier handles.
function wrongIdHandle(): void {
  // @ts-expect-error FilmId is not a ShotId
  const shot: ReturnType<typeof shotId> = filmId("walk-two-shot");
  void shot;
}

// Seeds are bigints: a JSON number literal is not a Seed, so the
// rounding of 9007199254740993 through a double cannot compile.
function wrongSeed(): void {
  // @ts-expect-error a number is not a Seed
  const seed: Seed = 9007199254740993;
  void seed;
}

// Authoring (AC7/AC8): wrong-clock frames in intents and scenes
// fail compilation before any evaluation.
async function wrongAuthoringClock(): Promise<void> {
  const descriptor = null as unknown as DescribeCard;
  // @ts-expect-error a LocalFrame is not a clock-range start
  await client.direct({ operation: "clock-range", start: localFrame(41), end: montageFrame(56), effectiveRevision: effectiveRevision("a".repeat(64)) }, descriptor);
  client
    .film({ filmId: filmId("walk-two-shot") })
    // @ts-expect-error a WorldFrame is not a montage scene start
    .scene({ shotId: shotId("B"), start: worldFrame(36), end: montageFrame(60), worldOrigin: worldFrame(36), cameraEndCm: 400 });
}

// Sweep planning (SAI-165): lengths are branded meters —
// bare numbers, degrees and plain triples do not compile.
function wrongSweepUnits(): void {
  // @ts-expect-error a bare number is not a Meter radius
  circle(0.04);
  // @ts-expect-error degrees are not meters
  circle(degrees(4));
  const profile = circle(meters(0.04));
  // @ts-expect-error path points are Meter triples, not bare number triples
  geometry.sweep({ profile, path: [[0, 0, 0], [1, 0, 0]] });
  // @ts-expect-error support pitch is a Meter, not a bare number
  geometry.sweep({ profile, path: [] }).supports({ every: 1.5 });
}

void wrongSweepUnits;
void wrongAuthoringClock;
void wrongFrameKind;
void wrongAngularUnit;
void wrongRevisionHandle;
void wrongIdHandle;
void wrongSeed;

// Code Mode overlay surface (SAI-205): images stay literal
// 0, positions stay string ids, and overlay coverage is
// only readable after narrowing the inspect candidate.
declare const codemodeInspectView: CodeModeInspectView;

function wrongOverlaySurface(): void {
  // @ts-expect-error overlay args admit only literal images: 0
  const wrongImages: CodeModeOverlayArgs = { positions: ["p"], images: 1 };
  // @ts-expect-error overlay positions are string ids, not numbers
  const wrongPositions: CodeModeOverlayArgs = { positions: [42], images: 0 };
  void wrongImages;
  void wrongPositions;
}

function wrongInspectCoverage(): number {
  const cand = codemodeInspectView.candidate;
  // @ts-expect-error compare facts have no covered_subject_px; narrow with `in` first
  return cand.covered_subject_px;
}

void wrongOverlaySurface;
void wrongInspectCoverage;

// Comfy ports (SAI-228): raw port types are distinct at
// compile time, seeds are exact bigints, choice inputs admit
// only observed literals, and built graphs are frozen.
declare const comfyGraphFrozen: ComfyGraph;

function wrongComfyPorts(): void {
  const b1 = ComfyGraphBuilder.fromBindings().addNode("4", "CheckpointLoaderSimple", {
    ckpt_name: "pinned.safetensors",
  });
  const loader = b1.node<"CheckpointLoaderSimple">("4");
  // @ts-expect-error a MODEL port is not a CLIP port
  b1.addNode("6", "CLIPTextEncode", { text: "x", clip: loader.output("model") });
  // @ts-expect-error a bare string is not a CLIP port
  b1.addNode("6", "CLIPTextEncode", { text: "x", clip: "4" });
  // @ts-expect-error choice inputs admit only observed literals
  ComfyGraphBuilder.fromBindings().addNode("4", "CheckpointLoaderSimple", { ckpt_name: "not-cataloged.safetensors" });
  // @ts-expect-error built graph inputs are readonly
  comfyGraphFrozen.prompt["4"].inputs = {};
  // @ts-expect-error the submit seed is an exact bigint, not a number
  const badSeed: ComfyImageSubmitRequest["seed"] = 42;
  void badSeed;
}

function wrongComfySeed(): void {
  const b1 = ComfyGraphBuilder.fromBindings().addNode("4", "CheckpointLoaderSimple", {
    ckpt_name: "pinned.safetensors",
  });
  const loader = b1.node<"CheckpointLoaderSimple">("4");
  const b2 = b1.addNode("5", "EmptyLatentImage", { width: 64, height: 64, batch_size: 1 });
  const b3 = b2.addNode("6", "CLIPTextEncode", { text: "x", clip: loader.output("clip") });
  const good = {
    seed: 42n,
    steps: 4,
    cfg: 7.0,
    sampler_name: "euler" as const,
    scheduler: "normal" as const,
    denoise: 1.0,
    model: loader.output("model"),
    positive: b3.node<"CLIPTextEncode">("6").port(0),
    negative: b3.node<"CLIPTextEncode">("6").port(0),
    latent_image: b2.node<"EmptyLatentImage">("5").port(0),
  };
  // @ts-expect-error a seed is an exact bigint (Seed), not a bare number
  b3.addNode("3", "KSampler", { ...good, seed: 42 });
}

void wrongComfyPorts;
void wrongComfySeed;
