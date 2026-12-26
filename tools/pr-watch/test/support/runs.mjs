// run-watch with its real files, the GitHub of hub.mjs, and an ono-worker that is made up below the network. What the real
// one does is tested in runs-delivery.test.mjs.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ask } from "../../src/ask.ts";
import { connect } from "../../src/ono.ts";
import { requestsIn } from "../../src/requests.ts";
import { runWatcher } from "../../src/runs.ts";
import { Hub, REPO } from "./hub.mjs";

export const AGENT = "mac:worker";

/**
 * Takes each request ID once for each agent, and looks for that before it looks whether the agent still runs. ono-worker does too, but before
 * both it refuses an agent that it no longer knows. For that see drive/bundles.mjs.
 */
export class Desk {
  live = new Set([AGENT]);
  reachable = true;
  /** The orchestrator of every project, or null. */
  holder = null;
  /** By request ID, the text. */
  taken = new Map();
  /** What agents got, in order. */
  prompts = [];
  /** The answer to a prompt with this in its request ID gets lost. */
  loses = null;
  /** A prompt with this in its request ID never comes. */
  drops = null;

  #run(name, args) {
    const refuse = (code, retry) => ({ isError: true, structuredContent: { error: { code, message: "no", retry } } });
    const take = structuredContent => ({ structuredContent });
    if (name === "hosts_list") return take({ hosts: [{ hostId: "linux" }, { hostId: "mac" }] });
    if (name === "projects_get") return take({ project: { orchestrator: this.holder === null ? "vacant" : { id: this.holder } } });
    if (name === "agents_get") {
      if (this.live.has(args.agentId)) return take({ agent: { status: "working" } });
      return args.agentId === AGENT ? take({ agent: { status: "unavailable" } }) : refuse("unknownAgent", "never");
    }
    const key = `${args.agentId} ${args.requestId}`;
    if (this.taken.has(key)) return this.taken.get(key) === args.text ? take({ duplicate: true }) : refuse("idempotencyConflict", "never");
    if (!this.live.has(args.agentId)) return refuse("agentUnavailable", "never");
    this.taken.set(key, args.text);
    this.prompts.push(args);
    return take({ duplicate: false });
  }

  /** Runs before each call. */
  before = () => {};
  post = async (_url, { body }) => {
    this.before();
    if (!this.reachable) throw new Error("no network");
    const { id, params: { name, arguments: args } } = JSON.parse(body);
    if (this.drops !== null && args.requestId?.includes(this.drops)) throw new Error("no network");
    const result = this.#run(name, args);
    if (this.loses !== null && args.requestId?.includes(this.loses)) throw new Error("the connection was closed");
    return { ok: true, status: 200, text: async () => JSON.stringify({ jsonrpc: "2.0", id, result }) };
  };
}

export function setup({ patience = 30, reads = 40, ono } = {}) {
  const directory = mkdtempSync(join(tmpdir(), "run-watch-"));
  const requests = requestsIn(join(directory, "runs"));
  const hub = new Hub();
  const desk = new Desk();
  const it = {
    directory, requests, hub, desk, log: [], said: [], fine: null, watcher: null,
    ono: ono ?? connect(new URL("https://worker.test/mcp"), "token", desk.post),
    gh: args => hub.gh(args),
    /** A new process on the same files. */
    restart() {
      it.watcher = runWatcher(requests, {
        gh: args => it.gh(args), ono: it.ono, now: () => hub.now, say: line => it.said.push(line), log: async entry => { it.log.push(entry); },
      }, { patience, reads });
    },
    /** A minute later. Returns the texts that agents got. */
    async look() {
      hub.now += 60_000;
      const before = desk.prompts.length;
      it.fine = await it.watcher.look();
      return desk.prompts.slice(before).map(({ text }) => text);
    },
    ask: (run, { until = "end", agentId = AGENT, repo = REPO, attempt } = {}) => ask({
      requests, gh: hub.gh, ono: it.ono, now: () => hub.now, newId: () => String(++ids).padStart(12, "0"), intervalSeconds: 60,
    }, { repo, run, until, agentId, ...(attempt === undefined ? {} : { attempt }) }),
    dispose: () => rmSync(directory, { recursive: true, force: true }),
  };
  let ids = 0;
  it.restart();
  return it;
}
