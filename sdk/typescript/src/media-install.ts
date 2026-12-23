// Private headless ComfyUI installation (SAI-232).
//
// Planning and diagnostics over the pinned install
// route: `media install plan` observes the pinned
// comfy-cli (version plus install help) and uv and
// digests the approved minimal profile, budgets and
// target store; `media install status` reports the
// retained generations read-only. Applying a plan or
// rolling back is maintenance and stays on the CLI
// (`media install apply|rollback --maintenance-grant`);
// nothing here can trigger it. The report types derive
// from the published schemas in `./generated.js`
// (`saiakera.comfy-install-plan.v1` /
// `saiakera.comfy-install-status.v1`); client methods
// (`comfyInstallPlan`, `comfyInstallStatus`) live in
// client.ts and map one-to-one to the CLI subcommands;
// the MCP surface publishes the same reports read-only
// through `saiakera_discover`.

import type { CallOptions } from "./client.js";
import type {
  ComfyInstallPlan,
  ComfyInstallReceipt,
  ComfyInstallStatus,
} from "./generated.js";

export type { ComfyInstallPlan, ComfyInstallReceipt, ComfyInstallStatus };

/** Pinned comfy-cli version the installer drives. */
export const PINNED_COMFY_CLI_VERSION = "1.33.0";

/** Options for `comfyInstallPlan` (`media install plan`). */
export interface ComfyInstallPlanOptions extends CallOptions {
  /** Private store root the plan binds (`--cache`). */
  cachePath?: string;
  /** Named comfy-cli binary (`--comfy-cli`). */
  comfyCliPath?: string;
  /** Named uv binary (`--uv`). */
  uvPath?: string;
  /** Download budget override in bytes (`--download-budget`). */
  downloadBudgetBytes?: number;
  /** Expanded-disk budget override in bytes (`--disk-budget`). */
  diskBudgetBytes?: number;
  /** Tool-probe timeout in milliseconds (`--timeout-ms`). */
  timeoutMs?: number;
}

/** Options for `comfyInstallStatus` (`media install status`). */
export interface ComfyInstallStatusOptions extends CallOptions {
  /** Private store root to inspect (`--cache`). */
  cachePath?: string;
}
