// What agents asked run-watch to tell them. Each request is a file of its own, so that asking and cancelling need no
// lock and no answer from pr-watch, and a restart loses nothing. pr-watch writes only looks.json, and whoever asks or
// cancels never touches that one.
import { mkdir, readdir, readFile, unlink } from "node:fs/promises";
import { join } from "node:path";
import { fields, integer, json, map, Malformed, matching, oneOf } from "#pr-watch/parse";
import { isMissing, writeWhole } from "#pr-watch/state";

/** What a request waits for: the end of the run, or its first failed job if that comes before. */
export type Until = "end" | "failure";
export type Request = {
  id: string;
  repo: string; run: number;
  /** The one that was the latest when it was asked about. A later one is another matter. */
  attempt: number;
  until: Until;
  /** As ono-worker has it, `<host>:<session>`. */
  agentId: string;
  /** Milliseconds since 1970. */
  askedAt: number;
};
export type Looks = {
  /** When pr-watch last looked, in milliseconds since 1970. */
  lookedAt: number;
  /** By request, how many looks in a row could not read its run. */
  misses: ReadonlyMap<string, number>;
};

export type Requests = {
  /** The oldest first. `broken` has the names of files that are no requests. */
  list(): Promise<{ requests: Request[]; broken: string[] }>;
  add(request: Request): Promise<void>;
  has(id: string): Promise<boolean>;
  /** False if there was none. */
  remove(id: string): Promise<boolean>;
  /** Null if pr-watch has never looked. */
  looks(): Promise<Looks | null>;
  saveLooks(looks: Looks): Promise<void>;
};

export const ID = /^[0-9a-f]{12}$/;
export const agentIdOf = matching(/^[A-Za-z0-9_.-]{1,64}:[A-Za-z0-9_.:-]{1,128}$/);
export const repoOf = matching(/^[A-Za-z0-9-]{1,39}\/(?!\.{1,2}$)[A-Za-z0-9_.-]{1,100}$/);

export function parseRequest(source: string, id: string): Request {
  const one = fields(json(source, id), id);
  return {
    id,
    repo: repoOf(one.repo, `${id}.repo`),
    run: integer(1)(one.run, `${id}.run`),
    attempt: integer(1)(one.attempt, `${id}.attempt`),
    until: oneOf("end", "failure")(one.until, `${id}.until`),
    agentId: agentIdOf(one.agentId, `${id}.agentId`),
    askedAt: integer(0)(one.askedAt, `${id}.askedAt`),
  };
}

/** In a directory that only this user can read. It is made when it is first needed. */
export function requestsIn(directory: string): Requests {
  const pathOf = (id: string) => join(directory, `${id}.json`);
  const looksPath = join(directory, "looks.json");
  const write = async (path: string, value: unknown) => {
    await mkdir(directory, { recursive: true, mode: 0o700 });
    await writeWhole(path, `${JSON.stringify(value)}\n`);
  };
  /** Null if there is no such file. */
  const read = async (path: string): Promise<string | null> => {
    try {
      return await readFile(path, "utf8");
    } catch (error) {
      if (isMissing(error)) return null;
      throw error;
    }
  };

  return {
    async list() {
      let names: string[];
      try {
        names = await readdir(directory);
      } catch (error) {
        if (!isMissing(error)) throw error;
        names = [];
      }
      const requests: Request[] = [];
      const broken: string[] = [];
      for (const name of names) {
        const id = name.replace(/\.json$/, "");
        if (!name.endsWith(".json") || !ID.test(id)) continue;
        const source = await read(pathOf(id));
        // It was cancelled just now.
        if (source === null) continue;
        try {
          requests.push(parseRequest(source, id));
        } catch (error) {
          if (!(error instanceof Malformed)) throw error;
          broken.push(name);
        }
      }
      return { requests: requests.sort((a, b) => a.askedAt - b.askedAt || (a.id < b.id ? -1 : 1)), broken };
    },
    add: ({ id, ...request }) => write(pathOf(id), request),
    has: async id => await read(pathOf(id)) !== null,
    async remove(id) {
      try {
        await unlink(pathOf(id));
        return true;
      } catch (error) {
        if (isMissing(error)) return false;
        throw error;
      }
    },
    async looks() {
      const source = await read(looksPath);
      if (source === null) return null;
      try {
        const one = fields(json(source, looksPath), looksPath);
        return { lookedAt: integer(0)(one.lookedAt, "lookedAt"), misses: map(integer(0))(one.misses, "misses") };
      } catch (error) {
        // The next look writes it anew. What it had only delays word of a run that cannot be read.
        if (error instanceof Malformed) return null;
        throw error;
      }
    },
    saveLooks: ({ lookedAt, misses }) => write(looksPath, { lookedAt, misses: Object.fromEntries(misses) }),
  };
}
