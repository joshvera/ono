// The parts of Node that are used here. @types/node would add its globals to every package of the root typecheck.
declare module "node:child_process" {
  type Failure = Error & { code?: string | number | null };
  export function execFile(
    file: string, args: readonly string[], options: { maxBuffer: number; timeout: number },
    done: (error: Failure | null, stdout: string, stderr: string) => void,
  ): void;
}
declare module "node:crypto" {
  type Hash = { update(text: string): Hash; digest(encoding: "hex"): string };
  export function createHash(algorithm: "sha256"): Hash;
  export function randomUUID(): string;
}
declare module "node:fs/promises" {
  export function readFile(path: string, encoding: "utf8"): Promise<string>;
  export function writeFile(path: string, text: string, options: { mode: number }): Promise<void>;
  export function appendFile(path: string, text: string, options: { mode: number }): Promise<void>;
  export function rename(from: string, to: string): Promise<void>;
  export function mkdir(path: string, options: { recursive: true; mode: number }): Promise<string | undefined>;
  export function readdir(path: string): Promise<string[]>;
  export function unlink(path: string): Promise<void>;
  export function stat(path: string): Promise<{ mtimeMs: number }>;
}
declare module "node:os" {
  export function homedir(): string;
}
declare module "node:path" {
  export function dirname(path: string): string;
  export function join(...parts: string[]): string;
}
declare module "node:process" {
  const process: { env: Record<string, string | undefined>; exitCode: number | undefined; exit(code: number): never };
  export default process;
}
declare module "node:util" {
  type Option = { type: "boolean" } | { type: "string" };
  type Values<O extends Record<string, Option>> = { [K in keyof O]?: O[K] extends { type: "string" } ? string : boolean };
  export function parseArgs<const O extends Record<string, Option>>(config: { options: O; allowPositionals?: boolean }): { values: Values<O>; positionals: string[] };
}
