#!/usr/bin/env node
import { appendFile, readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import process from "node:process";
import { parseArgs } from "node:util";
import { expand, parseConfig, readToken } from "#pr-watch/config";
import { gh } from "#pr-watch/github";
import { readHeartbeat } from "#pr-watch/heartbeat";
import { connect } from "#pr-watch/ono";
import type { Ono } from "#pr-watch/ono";
import { json } from "#pr-watch/parse";
import { requestsIn } from "#pr-watch/requests";
import type { Requests } from "#pr-watch/requests";
import { runWatcher } from "#pr-watch/runs";
import type { RunEntry } from "#pr-watch/runs";
import { loadState, saveState } from "#pr-watch/state";
import { watcher } from "#pr-watch/watch";
import type { Entry } from "#pr-watch/watch";

const USAGE = `usage: node tools/pr-watch/src/main.ts [--config FILE] [--once] [--dry-run]

Wakes a project's orchestrator when a pull request of its repositories has news, or, where asked, when the default
branch has a failed check. Also tells agents about the workflow runs that they asked about with run-watch.ts.

  --config FILE  default: ~/.config/ono-pr-watch/config.json. state.json, wakes.jsonl and runs/ are beside it
  --once         look once, then exit. Exits with 1 if anything went wrong
  --dry-run      look once and print what would be sent. Sends and writes nothing`;

/** Stands in for ono-worker, and shows what would be sent. */
const printer: Ono = {
  orchestrator: async () => "nobody",
  async prompt(_agentId, requestId, text) {
    console.log(`${requestId}\n  ${text}`);
    return "delivered";
  },
};

async function main(): Promise<void> {
  const { values } = parseArgs({ options: {
    config: { type: "string" }, once: { type: "boolean" }, "dry-run": { type: "boolean" }, help: { type: "boolean" },
  } });
  if (values.help) return console.log(USAGE);
  const isDry = values["dry-run"] === true;
  const path = expand(values.config ?? "~/.config/ono-pr-watch/config.json");
  const config = parseConfig(json(await readFile(path, "utf8"), path));
  const statePath = join(dirname(path), "state.json");
  const logPath = join(dirname(path), "wakes.jsonl");
  const deps = {
    gh, now: Date.now, say: (line: string) => console.error(line),
    ono: isDry ? printer : connect(config.workerUrl, await readToken(config.token)),
    log: async (entry: Entry | RunEntry) => { if (!isDry) await appendFile(logPath, `${JSON.stringify(entry)}\n`, { mode: 0o600 }); },
  };
  const { poll } = watcher(config, await loadState(statePath), {
    ...deps, heartbeat: readHeartbeat, save: async state => { if (!isDry) await saveState(statePath, state); },
  });
  const files = requestsIn(join(dirname(path), "runs"));
  const requests: Requests = isDry ? { ...files, remove: async () => true, saveLooks: async () => {} } : files;
  // At most 2400 calls of gh an hour. GitHub allows 5000, for everything that this user does.
  const { look } = runWatcher(requests, deps, { reads: Math.max(4, Math.floor(config.intervalSeconds * 2 / 3)) });
  // The runs first: each look at them is cut short after a while, and somebody waits for each.
  const once = async () => {
    const isFine = await look();
    return await poll() && isFine;
  };
  if (isDry || values.once) {
    if (!await once()) process.exitCode = 1;
    return;
  }
  while (true) {
    await once();
    await new Promise<void>(resolve => { setTimeout(resolve, config.intervalSeconds * 1_000); });
  }
}

try {
  await main();
} catch (error) {
  console.error(`pr-watch: ${error instanceof Error ? error.message : "unknown error"}`);
  process.exitCode = 1;
}
