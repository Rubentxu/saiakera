// Typed discovery reports (SAI-147 AC1/AC3).
//
// These interfaces mirror the published discovery contracts —
// `saiakera.capabilities.v1`, `saiakera.discovery.topic.v1`,
// `saiakera.discovery.describe.v1` and `saiakera.version.v1` —
// emitted by the shared Rust registry (`src/discovery.rs`)
// behind `capabilities`, `capabilities --topic`,
// `capabilities --describe` and `version --json`. They are not
// schemas in the `schema` map, so scripts/check-contracts.mjs
// verifies them against the live binary on every check: key sets,
// the limits vocabulary, and the clock-range signature must match
// exactly or the check fails with the compatibility action.
//
// The limits object is the advertised budget surface: input and
// message byte caps, the shared operation budget, the clock-range
// frame bound, and every stable error code the engine publishes.
// The SDK never hard-codes a limit value for enforcement — Rust
// enforces; these fields only let callers read the same numbers.

/** The one limits and stable-error-code vocabulary. */
export interface Limits {
  max_input_bytes: number;
  max_document_bytes: number;
  max_message_bytes: number;
  operation_budget_frames: number;
  operation_parent_calls: number;
  operation_parent_variants: number;
  operation_parent_pixels: number;
  operation_parent_result_bytes: number;
  operation_parent_time_ms: number;
  clock_range_max_frames: number;
  cinematic_document_bytes: number;
  cinematic_max_placements: number;
  context_default_max_depth: number;
  context_default_max_nodes: number;
  continuity_max_scenes: number;
  continuity_max_actors_per_scene: number;
  proposal_max_bytes: number;
  proposal_max_diff_paths: number;
  message_too_large_code: string;
  input_too_large_code: string;
  operation_cancelled_code: string;
  operation_budget_exceeded_code: string;
  operation_deadline_exceeded_code: string;
  stale_context_code: string;
  ambiguous_reference_code: string;
  invalid_scope_code: string;
  traversal_bound_exceeded_code: string;
  articulation_max_bones: number;
  articulation_max_frames_per_second: number;
  invalid_rig_code: string;
  invalid_clip_code: string;
  invalid_bake_code: string;
  stale_proposal_code: string;
  invalid_proposal_code: string;
  invalid_timeline_code: string;
  vector_schema: string;
  vector_max_layers: number;
  vector_max_groups: number;
  vector_max_path_commands: number;
  vector_max_text_chars: number;
  vector_max_frames: number;
  invalid_vector_recipe_code: string;
  cyclic_group_code: string;
  incompatible_topology_code: string;
  subdivision_limit_code: string;
  missing_font_code: string;
  missing_glyph_code: string;
  device_unavailable_code: string;
  foreign_reference_code: string;
  no_retained_result_code: string;
  program_text_not_allowed_code: string;
  recipe_compare_compact_max_bytes: number;
  recipe_concept_compact_max_bytes: number;
  recipe_character2d_compact_max_bytes: number;
  recipe_evade_compact_max_bytes: number;
  recipe_finish_compact_max_bytes: number;
  finish_max_samples: number;
  recipe_drawing_holds_compact_max_bytes: number;
  recipe_parallax_compact_max_bytes: number;
  recipe_lesson_compact_max_bytes: number;
  recipe_toon_compact_max_bytes: number;
  recipe_detail_max_bytes: number;
  recipe_review_compact_max_bytes: number;
  recipe_text_fallback_max_bytes: number;
  result_too_large_code: string;
  unknown_recipe_code: string;
  // SAI-213: whether this compilation can rasterize a lesson
  // (vector-render feature), and the doctor operation key that
  // asks the ordered build/font/encoder readiness question.
  vector_render_feature_enabled: boolean;
  lesson_encode_operation: string;
  // SAI-231 media-recipe vocabulary (capability vs recipe).
  comfy_media_recipe_schema: string;
  comfy_recipe_plan_schema: string;
  comfy_recipe_stale_plan_code: string;
  comfy_recipe_paid_unauthorized_code: string;
  comfy_recipe_unknown_code: string;
  comfy_recipe_invalid_request_code: string;
  // SAI-267 media validation bounds, published by Rust from
  // the constants that enforce them; the SDK generates its
  // mirrored constants from these keys (see generated.ts).
  comfy_image_min_dimension_px: number;
  comfy_image_max_dimension_px: number;
  comfy_cfg_min: number;
  comfy_cfg_max: number;
  // SAI-247 media-provenance vocabulary (bounded summary).
  media_provenance_summary_schema: string;
  media_provenance_surface_max_bytes: number;
  provenance_foreign_reference_code: string;
  provenance_stale_reference_code: string;
  provenance_unavailable_code: string;
}

/** One dispatchable CLI command in the capabilities report. */
export interface CommandEntry {
  name: string;
  aliases: string[];
  summary: string;
  subcommands: { name: string; aliases: string[] }[];
}

/** One cinematic operation in the capabilities report. */
export interface CinematicOperationEntry {
  name: string;
  cli: string;
  summary: string;
  read_only: boolean;
  mcp_tool: string | null;
}

/** One MCP tool in the capabilities report (mcp-feature builds). */
export interface McpToolEntry {
  name: string;
  description: string;
  mirrors: string;
  read_only: boolean;
}

/** What one artifact family checks, and what its verdict evidences. */
export interface ScopeEntry {
  artifact: string;
  checks: string;
  does_not_check: string;
  evidence: string;
}

/** The `discovery` block: cache key, schema fingerprint, budgets. */
export interface DiscoveryBlock {
  cache_key: string;
  schema_fingerprint: string;
  topic_max_results: number;
  topic_max_bytes: number;
  operations: string[];
}

/** `capabilities --json` (`saiakera.capabilities.v1`). */
export interface CapabilitiesReport {
  schema: "saiakera.capabilities.v1";
  name: string;
  version: string;
  build_revision: string;
  commands: CommandEntry[];
  cinematic: { operations: CinematicOperationEntry[] };
  articulation: {
    scene_fields: string[];
    pose_sources: string[];
    surfaces: Record<string, string>;
    not_run: { surface: string; reason: string }[];
  };
  scope_by_artifact: Record<string, ScopeEntry>;
  discovery: DiscoveryBlock;
  limits: Limits;
  mcp: { feature: string; available: boolean; tools: McpToolEntry[] };
  [key: string]: unknown;
}

/** One shortlisted operation in a topic answer. */
export interface TopicResult {
  name: string;
  available: boolean;
  scope: string;
  revision: string;
  next_actions: string[];
  unavailable_reason?: string;
  missing_capabilities?: string[];
  /** `"recipe"` when this shortlist entry is a reviewed recipe door. */
  kind?: string;
  /** Canonical recipe id this entry names or binds (SAI-202). */
  recipe_id?: string;
  /** Operation a recipe entry invokes, when published. */
  operation?: string;
  /** Installed descriptor a recipe entry binds to, when published. */
  descriptor?: string;
  /**
   * Effective selected film revision this session's film
   * operations bind to (SAI-201): published on film entries
   * when the serving session fixed a film, so one compact
   * topic answer hands a clock-range call its `base_revision`
   * without the full discovery sweep. Absent on CLI answers.
   */
  film_revision?: string;
  /** Take ruling in the fixed store, or `null` when the original rules. */
  selected_take_id?: string | null;
}

/** `capabilities --topic QUERY` (`saiakera.discovery.topic.v1`). */
export interface TopicReport {
  schema: "saiakera.discovery.topic.v1";
  query: string;
  cache_key: string;
  build_revision: string;
  results: TopicResult[];
  example?: string;
  repair_hint?: string;
}

/** One typed input of a described operation, with unit and limits. */
export interface OperationInput {
  name: string;
  type: string;
  required: boolean;
  unit?: string;
  limits?: string;
}

/** `capabilities --describe NAME` (`saiakera.discovery.describe.v1`). */
export interface DescribeCard {
  schema: "saiakera.discovery.describe.v1";
  name: string;
  aliases: string[];
  summary: string;
  scope: string;
  surface: string;
  available: boolean;
  callable: boolean;
  revision: string;
  cache_key: string;
  inputs: OperationInput[];
  outputs: string[];
  effects: string;
  errors: string[];
  limits: Limits;
  example: string;
  unavailable_reason?: string;
  missing_capabilities?: string[];
  missing_capability_code?: string;
  requires_feature?: string | null;
  /**
   * Effective selected film revision when this card's
   * operation reads the session film (SAI-201), with the
   * ruling take: the exact binding a clock-range call must
   * present. Absent on CLI cards and non-film operations.
   */
  film_revision?: string;
  /** Take ruling in the fixed store, or `null` when the original rules. */
  selected_take_id?: string | null;
}

/**
 * `capabilities --route BRIEF` (`saiakera.discovery.route.v1`,
 * SAI-154): one short creative brief routed to its single
 * authoring lens, the one descriptor to load next and one
 * bounded next action. `lens`/`operation`/`descriptor` are
 * `null` only when no lens matched and a decision is asked;
 * unavailable operations are reported, never executable,
 * and carry `native_route` when the lens offers one.
 */
export interface LensRouteReport {
  schema: "saiakera.discovery.route.v1";
  brief: string;
  build_revision: string;
  cache_key: string;
  topic_max_results: number;
  topic_max_bytes: number;
  /** `direct`, or `isolated-composition` for a new rule under a matching grant. */
  path: string;
  lens: string | null;
  operation: string | null;
  /** The single descriptor to load next (same name as `operation`). */
  descriptor: string | null;
  available: boolean;
  callable: boolean;
  decision_required: boolean;
  decision_question?: string;
  next_action: string;
  unavailable_reason?: string;
  missing_capabilities?: string[];
  missing_capability_code?: string;
  limitation?: string;
  native_route?: string;
  composition_limitation?: string;
  /**
   * Reviewed recipe door this brief names (SAI-202): set when the
   * routed operation binds a recipe, and when the brief names a
   * deliverable recipe directly (`operation`/`descriptor` then
   * name the recipe's own operation and installed descriptor).
   */
  recipe_id?: string;
}

/** `version --json` (`saiakera.version.v1`). */
export interface VersionReport {
  schema: "saiakera.version.v1";
  name: string;
  version: string;
  build_revision: string;
}
