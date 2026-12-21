interface AbortSignal {
  readonly aborted: boolean;
  addEventListener(
    type: "abort",
    listener: () => void,
    options?: { once?: boolean },
  ): void;
  removeEventListener(type: "abort", listener: () => void): void;
}

// Minimal ambient declarations for the slice of Node.js this SDK
// uses (child-process spawning). The package intentionally carries
// no dependency on @types/node: the transport needs only spawn,
// kill, and the exit/error events, and consumers typecheck the
// public surface (dist/index.d.ts) without Node types leaking in.

declare module "node:buffer" {
  export const Buffer: {
    concat(chunks: Uint8Array[]): {
      toString(encoding: "utf8"): string;
    };
  };
}

declare module "node:child_process" {
  export interface SpawnOptions {
    shell?: false;
    stdio?: ["pipe", "pipe", "pipe"];
  }

  export interface ChildProcess {
    readonly pid: number | undefined;
    stdin: { end(data?: string, encoding?: string): void } | null;
    stdout: {
      on(event: "data", listener: (chunk: Uint8Array) => void): void;
    } | null;
    stderr: {
      on(event: "data", listener: (chunk: Uint8Array) => void): void;
    } | null;
    on(event: "error", listener: (error: Error) => void): void;
    on(
      event: "close",
      listener: (code: number | null, signal: string | null) => void,
    ): void;
    kill(signal?: string): boolean;
  }

  export function spawn(
    command: string,
    args: string[],
    options: SpawnOptions,
  ): ChildProcess;
}
