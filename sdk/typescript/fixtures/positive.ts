// Positive compile fixture (SAI-147 AC2): correct handle, frame
// and unit usage must typecheck. Run with:
//   tsc -p tsconfig.check.json
import {
  AuthoringPlan,
  BaseRevision,
  ClockRangeResult,
  CodeModeDiscoverView,
  CodeModeInspectView,
  CodeModeOverlayArgs,
  CodeModeOverlayView,
  DescribeCard,
  Degree,
  EffectiveRevision,
  Meter,
  MontageFrame,
  Radian,
  SaiakeraClient,
  SceneRoot,
  Seed,
  baseRevision,
  circle,
  createScene,
  degrees,
  effectiveRevision,
  filmId,
  geometry,
  localFrame,
  meters,
  montageFrame,
  point,
  radians,
  seedFromWire,
  shotId,
  takeId,
  toDegrees,
  toRadians,
  worldFrame,
} from "../src/index.js";

declare const client: SaiakeraClient;

// Frame domains stay distinct: a montage interval takes two
// montage frames, and row fields come back already branded.
async function readRange(): Promise<ClockRangeResult> {
  const start: MontageFrame = montageFrame(41);
  const end: MontageFrame = montageFrame(56);
  const result = await client.clockRange({ start, end });
  const firstLocal = result.rows[0]?.local;
  const firstWorld = result.rows[0]?.world;
  void localFrame(0);
  void worldFrame(0);
  void firstLocal;
  void firstWorld;
  return result;
}

// Angular units convert explicitly, never by assignment.
function cameraAngles(): { fov: Degree; twist: Radian } {
  const fov = degrees(38);
  const twist = toRadians(fov);
  const backAgain: Degree = toDegrees(radians(0.5));
  void backAgain;
  return { fov, twist };
}

// Base and effective revision handles flow to their own consumers.
function revisions(base: BaseRevision, effective: EffectiveRevision): EffectiveRevision {
  void baseRevision("a".repeat(64));
  const fromResult: EffectiveRevision = effective;
  return effectiveRevision(fromResult);
}

// Identifiers are distinct handles; seeds are bigints.
function handles(): void {
  void filmId("walk-two-shot");
  void shotId("B");
  void takeId("c".repeat(64));
  const seed: Seed = 9007199254740993n;
  void seedFromWire("9007199254740992");
}

// Authoring (AC7/AC8): direct intents and the film builder compile
// against the same plan root; derived plans stay independent.
async function authoring(descriptor: DescribeCard): Promise<AuthoringPlan> {
  const direct = await client.direct(
    {
      operation: "clock-range",
      start: montageFrame(41),
      end: montageFrame(56),
      effectiveRevision: effectiveRevision("a".repeat(64)),
    },
    descriptor,
  );
  void direct.withArgs({ end: 60 });
  const builder = client
    .film({ filmId: filmId("walk-two-shot"), fps: 30 })
    .scene({
      shotId: shotId("B"),
      start: montageFrame(36),
      end: montageFrame(60),
      durationFrames: 24,
      worldOrigin: worldFrame(36),
      cameraEndCm: 400,
    });
  void builder.toFilmDocument();
  return builder.plan();
}

// Sweep planning (SAI-165): the chained construction
// typechecks end to end — meters are branded, supports
// derive a new rail, and scene.add publishes a root.
function railPlan(): SceneRoot {
  const path = [
    point(meters(0), meters(1), meters(0)),
    point(meters(2), meters(1), meters(0)),
    point(meters(2), meters(1), meters(2)),
  ];
  const rail = geometry
    .sweep({ profile: circle(meters(0.04)), path })
    .supports({ every: meters(1.5) });
  const radius: Meter = rail.profile.radius;
  void radius;
  const root = createScene("perimeter").add(rail).root;
  void root.rails[0]?.supportIds;
  void rail.toRecipeDocument();
  return root;
}

void railPlan;
void authoring;
void readRange;
void cameraAngles;
void revisions;
void handles;

// Code Mode overlay correction (SAI-205): a consumer of the
// published SDK types only — no casts, no repository
// internals. Positions come from the discovered grant
// profile; overlay coverage is read by narrowing the
// inspect candidate with `in`, never by casting it.
declare const codemodeDiscover: () => Promise<CodeModeDiscoverView>;
declare const codemodeOverlay: (args: CodeModeOverlayArgs) => Promise<CodeModeOverlayView>;
declare const codemodeInspect: (ref: string) => Promise<CodeModeInspectView>;

async function overlayCorrectionConsumer(): Promise<number> {
  const disc = await codemodeDiscover();
  const declared = disc.overlay_profile?.positions ?? [];
  if (declared.length < 3) {
    return -1;
  }
  const primaries = declared.slice(0, 2);
  const reserve = declared[2] ?? "";
  const first = await codemodeOverlay({ positions: [...primaries], images: 0 });
  if (first.status !== "miss") {
    return -1;
  }
  const second = await codemodeOverlay({ positions: [reserve], images: 0 });
  const pick = second.picks[0];
  if (!pick) {
    return -1;
  }
  const insp = await codemodeInspect(pick.ref);
  const cand = insp.candidate;
  return "covered_subject_px" in cand ? cand.covered_subject_px : -1;
}

void overlayCorrectionConsumer;
