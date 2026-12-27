declare const process: {
  readonly env: Record<string, string | undefined>;
  readonly platform: string;
};

declare module "node:child_process" {
  export interface ExecFileSyncOptions {
    cwd?: string;
    stdio?: "inherit" | "ignore" | "pipe";
  }

  export function execFileSync(
    file: string,
    args?: readonly string[],
    options?: ExecFileSyncOptions,
  ): string | Uint8Array;
}

declare module "node:fs" {
  export function cpSync(
    src: string,
    dest: string,
    options?: { recursive?: boolean; force?: boolean },
  ): void;

  export function mkdirSync(
    path: string,
    options?: { recursive?: boolean },
  ): string | undefined;
}

declare module "node:path" {
  export function dirname(path: string): string;
  export function resolve(...paths: string[]): string;
}

declare module "node:url" {
  export function fileURLToPath(url: string | URL): string;
  export function pathToFileURL(path: string): URL;
}
