// One typed error model for every surface (SAI-147 AC3).
//
// Rust stays the authority: an exit-1 failure arrives as the
// structured JSON error the CLI already emits on stderr
// (`{"error": {"code", "message", "path"}}`) and is re-raised here
// as SaiakeraInputError with the stable code preserved verbatim.
// Transport problems (the binary cannot be spawned, its output is
// not JSON, it dies on a signal) are SaiakeraTransportError, and a
// caller cancellation through AbortSignal is SaiakeraCancelledError
// carrying the published `operation_cancelled` code.
//
// A measured negative observation is never an error in this model:
// the `modules` command exits 2 with a valid report whose
// measurement did not pass, and the client returns that report as
// a typed result (AC6). Retrying it as if it were a transport
// failure would falsify the measurement, so nothing here retries.

/** Base class for every error this SDK raises. */
export class SaiakeraError extends Error {
  /** Stable machine-readable code, as published by Rust. */
  readonly code: string;
  /** Optional datum path named by Rust (for example `instances[2].size[1]`). */
  readonly path?: string;

  constructor(code: string, message: string, path?: string) {
    super(message);
    this.name = new.target.name;
    this.code = code;
    if (path !== undefined) {
      this.path = path;
    }
  }
}

/**
 * The installed engine rejected the request and said why (exit 1
 * with a structured error). The code is Rust's stable code —
 * `invalid_dimension`, `invalid_argument`, `frame_out_of_range`,
 * `unknown_operation`, `stale_revision`, and so on — never a
 * client-side invention. Fix the input; do not retry unchanged.
 */
export class SaiakeraInputError extends SaiakeraError {}

/** The local binary could not be reached or understood. */
export class SaiakeraTransportError extends SaiakeraError {
  constructor(message: string) {
    super("transport_error", message);
  }
}

/** The caller cancelled through its AbortSignal. Nothing was published. */
export class SaiakeraCancelledError extends SaiakeraError {
  constructor(message = "the operation was cancelled; no result is published or certified") {
    super("operation_cancelled", message);
  }
}

/** Whether a thrown value is any SaiakeraError. */
export function isSaiakeraError(error: unknown): error is SaiakeraError {
  return error instanceof SaiakeraError;
}
