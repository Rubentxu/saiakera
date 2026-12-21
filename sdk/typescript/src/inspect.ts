// Read-only geometry inspection views (SAI-162).
//
// These interfaces mirror the wire shape of the Rust reports in
// `geometry::inspect` / `procedural::resolve::AssetInspection`
// (snake_case field names, exactly as serde publishes them). The
// views carry no mesh buffers in either form: the compact view
// links to the precise report by `detail_ref`, and
// `explainPartInspection` renders the distinction a consumer
// needs — measured, approximated, skipped and unsupported
// evidence are never collapsed into one number, and missing
// evidence is never a zero.

/** Evidence kind of one reported value. */
export type EvidenceKind = "measured" | "approximated" | "skipped" | "unsupported";

/** Coverage of one value: kind plus the named reason, if any. */
export interface CoverageView {
  kind: EvidenceKind;
  reason: string | null;
}

/** Axis-aligned bounds in meters (min, max, size), unrounded. */
export interface BoundsView {
  min: [number, number, number];
  max: [number, number, number];
  size: [number, number, number];
}

/** One concretely located edge, in local mesh coordinates. */
export interface LocatedEdgeView {
  a: [number, number, number];
  b: [number, number, number];
  triangles: number[];
}

/** One located defect with its repair hint. */
export interface FindingView {
  code: string;
  message: string;
  repair_hint: string;
  example_edge: LocatedEdgeView | null;
  triangle: number | null;
}

/** Full inspection of one part (precise diagnostic). */
export interface PartInspectionView {
  part_id: string;
  mesh_id: string;
  source: string;
  expectation: "closed_solid" | "open_surface";
  units: string;
  local_bounds: BoundsView | null;
  local_bounds_coverage: CoverageView;
  world_bounds: BoundsView | null;
  world_bounds_coverage: CoverageView;
  vertex_count: number;
  triangle_count: number;
  open_edges: number | null;
  non_manifold_edges: number | null;
  inconsistent_winding_edges: number | null;
  degenerate_triangles: number | null;
  connected_components: number | null;
  component_triangles: number[];
  topology_coverage: CoverageView;
  volume_m3: number | null;
  volume_unit: string;
  volume_coverage: CoverageView;
  admissible: boolean;
  findings: FindingView[];
  example_open_edge: LocatedEdgeView | null;
  detail_ref: string;
}

/** Compact inspection: counts, coverage and codes only. */
export interface CompactPartInspectionView {
  part_id: string;
  mesh_id: string;
  source: string;
  expectation: "closed_solid" | "open_surface";
  units: string;
  admissible: boolean;
  vertex_count: number;
  triangle_count: number;
  open_edges: number | null;
  non_manifold_edges: number | null;
  inconsistent_winding_edges: number | null;
  degenerate_triangles: number | null;
  connected_components: number | null;
  volume_m3: number | null;
  volume_unit: string;
  volume_coverage: CoverageView;
  topology_coverage: CoverageView;
  finding_codes: string[];
  detail_ref: string;
}

/** Clearance between two parts (bounds gap, threshold on raw). */
export interface PairClearanceView {
  part_a: string;
  part_b: string;
  gap_m: number | null;
  coverage: CoverageView;
  threshold_m: number | null;
  meets_threshold: boolean | null;
}

function boundsText(bounds: BoundsView | null, coverage: CoverageView, units: string): string {
  if (bounds !== null && coverage.kind === "measured") {
    return `bounds (${units}): min=${JSON.stringify(bounds.min)} max=${JSON.stringify(bounds.max)} size=${JSON.stringify(bounds.size)} (measured)`;
  }
  const reason = coverage.reason ?? "no reason given";
  return `bounds (${units}): unavailable (${coverage.kind}: ${reason})`;
}

function coverageText(what: string, value: number | null, coverage: CoverageView, unit: string): string {
  if (value !== null && coverage.kind === "measured") {
    return `${what}: ${value} ${unit} (measured)`;
  }
  const reason = coverage.reason ?? "no reason given";
  return `${what}: unavailable (${coverage.kind}: ${reason})`;
}

/**
 * Explain one full part inspection for a human or agent reader:
 * admissibility first, then each located finding with its
 * repair hint, and the volume/bounds lines with their evidence
 * kind spelled out (measured, approximated, skipped or
 * unsupported — never a silent zero).
 */
export function explainPartInspection(report: PartInspectionView): string[] {
  const lines: string[] = [
    report.admissible
      ? `part ${report.part_id} is admissible as a ${report.expectation}`
      : `part ${report.part_id} is NOT admissible as a ${report.expectation}`,
    boundsText(report.local_bounds, report.local_bounds_coverage, report.units),
    coverageText("volume", report.volume_m3, report.volume_coverage, report.volume_unit),
    `topology (${report.topology_coverage.kind}): open=${report.open_edges ?? "skipped"} non_manifold=${report.non_manifold_edges ?? "skipped"} components=${report.connected_components ?? "skipped"} detail=${report.detail_ref}`,
  ];
  for (const finding of report.findings) {
    const edge =
      finding.example_edge === null
        ? ""
        : ` at edge ${JSON.stringify(finding.example_edge.a)}-${JSON.stringify(finding.example_edge.b)} (triangles ${finding.example_edge.triangles.join(",")})`;
    lines.push(`${finding.code}: ${finding.message}${edge}; repair: ${finding.repair_hint}`);
  }
  return lines;
}
