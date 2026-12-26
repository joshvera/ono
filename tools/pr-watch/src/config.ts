import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import { KINDS } from "#pr-watch/diff";
import type { Kind } from "#pr-watch/diff";
import { fields, integer, json, list, Malformed, map, matching, oneOf, text } from "#pr-watch/parse";

export type Repo = {
  projectId: string;
  trustedActors: ReadonlySet<string>;
  /** Whether a failure on the default branch is news too. */
  defaultBranch: boolean;
  /** News that is not told. It is written down as if it had been. */
  mute: ReadonlySet<Kind>;
  /** Whether checks pass only once all that the base branch requires have. */
  passWhenRequired: boolean;
};
/** The program that watches this machine, and whose orchestrator to tell when it has gone silent. */
export type HostWatch = { projectId: string; heartbeat: string };
export type Config = {
  workerUrl: URL;
  token: { env: string } | { file: string };
  intervalSeconds: number;
  maxWakesPerHour: number;
  repos: ReadonlyMap<string, Repo>;
  /** Null if it is not looked at. */
  hostWatch: HostWatch | null;
};

const KEYS = ["workerUrl", "mcpTokenEnv", "mcpTokenFile", "intervalSeconds", "maxWakesPerHour", "repos", "hostWatch"];
export const REPO = /^[A-Za-z0-9-]+\/[A-Za-z0-9_.-]+$/;
/** A request ID has at most 128 characters, and up to 50 of them are not the repository. */
const LONGEST_REPO = 78;

export const expand = (path: string): string => path.startsWith("~/") ? join(homedir(), path.slice(2)) : path;

function workerUrl(value: unknown): URL {
  const given = text(value, "workerUrl");
  if (!URL.canParse(given)) throw new Malformed("workerUrl must be a URL");
  const url = new URL(given);
  const isLocal = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
  // The token goes there.
  if (url.protocol !== "https:" && !(url.protocol === "http:" && isLocal)) {
    throw new Malformed("workerUrl must be https, or http on this machine");
  }
  return new URL("/mcp", url);
}

const projectIdOf = matching(/^[A-Za-z0-9_.:-]{1,128}$/);

function hostWatch(value: unknown): HostWatch {
  const { projectId, heartbeat = "~/.local/state/host-watch/heartbeat", ...rest } = fields(value, "hostWatch");
  const unknown = Object.keys(rest)[0];
  if (unknown !== undefined) throw new Malformed(`hostWatch.${unknown} is not known`);
  return { projectId: projectIdOf(projectId, "hostWatch.projectId"), heartbeat: expand(text(heartbeat, "hostWatch.heartbeat")) };
}

function repo(value: unknown, at: string): Repo {
  const { projectId, trustedActors = [], defaultBranch = false, mute = [], passWhen, ...rest } = fields(value, at);
  const unknown = Object.keys(rest)[0];
  if (unknown !== undefined) throw new Malformed(`${at}.${unknown} is not known`);
  if (typeof defaultBranch !== "boolean") throw new Malformed(`${at}.defaultBranch must be true or false`);
  return {
    defaultBranch,
    mute: new Set(list(oneOf(...KINDS))(mute, `${at}.mute`)),
    passWhenRequired: passWhen !== undefined && oneOf("required")(passWhen, `${at}.passWhen`) === "required",
    projectId: projectIdOf(projectId, `${at}.projectId`),
    // GitHub does not tell logins apart by case.
    trustedActors: new Set(list(text)(trustedActors, `${at}.trustedActors`).map(login => login.toLowerCase())),
  };
}

/** Throws Malformed. */
export function parseConfig(value: unknown): Config {
  const given = fields(value, "config");
  const unknown = Object.keys(given).find(key => !KEYS.includes(key));
  if (unknown !== undefined) throw new Malformed(`${unknown} is not known`);
  const repos = map(repo)(given.repos, "repos");
  for (const name of repos.keys()) {
    if (!REPO.test(name) || name.length > LONGEST_REPO) {
      throw new Malformed(`repos.${name} must be named owner/repo, with at most ${LONGEST_REPO} characters`);
    }
  }
  return {
    workerUrl: workerUrl(given.workerUrl),
    token: given.mcpTokenEnv === undefined
      ? { file: expand(text(given.mcpTokenFile ?? "~/.config/ono/tokens.json", "mcpTokenFile")) }
      : { env: text(given.mcpTokenEnv, "mcpTokenEnv") },
    intervalSeconds: integer(10, 86_400)(given.intervalSeconds ?? 60, "intervalSeconds"),
    maxWakesPerHour: integer(1, 1_000)(given.maxWakesPerHour ?? 30, "maxWakesPerHour"),
    repos,
    hostWatch: given.hostWatch === undefined ? null : hostWatch(given.hostWatch),
  };
}

/** Neither the token nor what was found in its place goes into an error. */
export async function readToken(source: Config["token"]): Promise<string> {
  const [found, at] = "env" in source
    ? [process.env[source.env], `the environment variable ${source.env}`]
    : [fields(json(await readFile(source.file, "utf8"), source.file), source.file).mcp, `mcp in ${source.file}`];
  return matching(/^[\x21-\x7e]+$/)(found, at);
}
