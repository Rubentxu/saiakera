// Injectable local transport (SAI-147 AC3).
//
// Every domain operation is exactly one transport run: a clock
// range of any admitted size (at most 256 rows) is one call, never
// a hidden per-frame subprocess loop. The default transport spawns
// the installed `saiakera` binary directly (no shell, argument
// array only), collects bounded stdout/stderr text, and maps the
// exit code back without interpreting it — the client owns the
// exit-code semantics (0 success, 2 measured negative for
// `modules`, 1 structured input error).
//
// Tests and embedders inject their own Transport to drive the
// same client without a binary; the result and error model is
// identical either way.

import { Buffer } from "node:buffer";
import { spawn } from "node:child_process";
import { SaiakeraCancelledError, SaiakeraTransportError } from "./errors.js";

/** One transport invocation: the full argument vector, no shell. */
export interface TransportRequest {
  /** Arguments after the binary name, already split. */
  args: string[];
  /** Optional request document written to the child's stdin. */
  stdin?: string;
  /** Caller cancellation; aborting kills the child and rejects. */
  signal?: AbortSignal;
}

/** Raw outcome of one transport run, uninterpreted. */
export interface TransportResponse {
  exitCode: number;
  stdout: string;
  stderr: string;
}

/** The seam between the typed client and any local engine host. */
export interface Transport {
  run(request: TransportRequest): Promise<TransportResponse>;
}

/**
 * Transport that spawns a local saiakera binary. `binaryPath` is
 * the installed executable (no Rust checkout, GPU, sandbox or API
 * key is needed at use time — only this binary and the document
 * paths the caller chooses to read).
 */
export class CliTransport implements Transport {
  readonly binaryPath: string;

  constructor(binaryPath: string) {
    if (typeof binaryPath !== "string" || binaryPath.length === 0) {
      throw new SaiakeraTransportError(
        "CliTransport needs the path of the installed saiakera binary",
      );
    }
    this.binaryPath = binaryPath;
  }

  run(request: TransportRequest): Promise<TransportResponse> {
    const { args, stdin, signal } = request;
    if (signal?.aborted) {
      return Promise.reject(new SaiakeraCancelledError());
    }
    return new Promise<TransportResponse>((resolve, reject) => {
      let child;
      try {
        child = spawn(this.binaryPath, args, {
          shell: false,
          stdio: ["pipe", "pipe", "pipe"],
        });
        if (stdin !== undefined) {
          child.stdin?.end(stdin, "utf8");
        } else {
          child.stdin?.end();
        }
      } catch (error) {
        reject(
          new SaiakeraTransportError(
            `could not start ${this.binaryPath}: ${describe(error)}`,
          ),
        );
        return;
      }
      const stdoutChunks: Uint8Array[] = [];
      const stderrChunks: Uint8Array[] = [];
      let settled = false;
      const onAbort = () => {
        if (!settled) {
          settled = true;
          child.kill("SIGTERM");
          reject(new SaiakeraCancelledError());
        }
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      child.stdout?.on("data", (chunk) => stdoutChunks.push(chunk));
      child.stderr?.on("data", (chunk) => stderrChunks.push(chunk));
      child.on("error", (error) => {
        signal?.removeEventListener("abort", onAbort);
        if (!settled) {
          settled = true;
          reject(
            new SaiakeraTransportError(
              `could not run ${this.binaryPath} (${args.join(" ")}): ${describe(error)}; build saiakera or pass its installed path as binaryPath`,
            ),
          );
        }
      });
      child.on("close", (code, diedSignal) => {
        signal?.removeEventListener("abort", onAbort);
        if (settled) {
          return;
        }
        settled = true;
        if (code === null) {
          reject(
            new SaiakeraTransportError(
              `${this.binaryPath} died on signal ${diedSignal ?? "unknown"} without publishing a result`,
            ),
          );
          return;
        }
        resolve({
          exitCode: code,
          stdout: Buffer.concat(stdoutChunks).toString("utf8"),
          stderr: Buffer.concat(stderrChunks).toString("utf8"),
        });
      });
    });
  }
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
