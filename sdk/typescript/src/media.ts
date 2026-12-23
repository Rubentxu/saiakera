// Bounded ComfyUI catalog discovery call options (SAI-227).
//
// The report types (`ComfyCatalogSearchReport`,
// `ComfyCatalogDescribeReport` and their nested entry, input,
// output, flags and diagnostic shapes) derive from the
// published JSON Schemas in `./generated.js`
// (`saiakera.comfy-catalog-search.v1` /
// `saiakera.comfy-catalog-describe.v1`, refresh with
// `node scripts/generate-types.mjs`) — Rust remains the only
// authority. Presence axes stay separate by design: declared
// is not observed, installed is not verified, and presence is
// never authorization. Unknown custom node/input/output
// types travel verbatim in the raw `type` strings.

/** Shared catalog call options (requirements and authorization). */
export interface ComfyCatalogOptions {
  /** Catalog revision from an earlier search; a mismatch throws `comfy_catalog_stale`. */
  expectedRevision?: string;
  /** Model filenames required to be installed. */
  requiredModels?: string[];
  /** Node class types required to be installed. */
  requiredNodes?: string[];
  /** Node packages (`python_module` prefixes) required to be declared. */
  requiredNodePackages?: string[];
  /** Resource ids the caller authorizes. */
  authorized?: string[];
  /** Loopback endpoint override (CLI adoption stays the default). */
  endpoint?: string;
  signal?: AbortSignal;
}

/** Options for `comfyCatalogSearch`. */
export interface ComfyCatalogSearchOptions extends ComfyCatalogOptions {
  /** Case-insensitive substring; empty matches all, paginated. */
  query?: string;
  kind?: "node" | "model";
  /** Page size; 0/absent means 20, clamped to 50 by Rust. */
  limit?: number;
  offset?: number;
}
