// Media provenance inspection (SAI-239 over the granted
// surfaces, SAI-247).
//
// One read-only inspection of an existing artifact: the
// bounded attributed summary (`provenance --summary`)
// over the artifact bytes plus the independent receipts
// the caller supplies beside them. Measured fields are
// recomputed in the inspection, declared fields are taken
// verbatim from the artifact or receipt, historical lock
// observations stay `observed_historical`, and absent
// fields stay explicit `unknown` — never approval, and
// never a bitwise-determinism claim. The summary type
// derives from the published schema in `./generated.js`
// (`saiakera.media-provenance-summary.v1`); the client
// method (`mediaProvenance`) lives in client.ts and maps
// one-to-one to the CLI subcommand. The MCP discovery
// door and the Code Mode broker function publish the
// same summary over a host-fixed artifact (SAI-247).

import type { CallOptions } from "./client.js";
import type { ProvenanceSurfaceSummary } from "./generated.js";

export type { ProvenanceSurfaceSummary };

/** Options for `mediaProvenance` (`provenance --summary`). */
export interface MediaProvenanceOptions extends CallOptions {
  /** Independent generation receipt sidecar (`--receipt`). */
  receiptPath?: string;
  /** Observed runtime lock file (`--runtime-lock`). */
  runtimeLockPath?: string;
  /** Provisioning receipt file (`--provision-receipt`). */
  provisionReceiptPath?: string;
  /** Caller-declared model digest, `unknown` allowed (`--model-digest`). */
  modelDigest?: string;
  /** Installed model file measured fresh (`--installed-model`). */
  installedModelPath?: string;
  /** Visual-evaluation status word (`--visual`). */
  visualStatus?: "not_evaluated" | "incomplete" | "evaluated";
  /** Free-text visual-evaluation detail (`--visual-detail`). */
  visualDetail?: string;
  /** Who evaluated (`--visual-evaluator`). */
  visualEvaluator?: string;
}
