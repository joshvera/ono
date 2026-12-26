#!/usr/bin/env node
import { randomUUID } from "node:crypto";
import { appendFile, readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import process from "node:process";
import { parseArgs } from "node:util";
import { expand, parseConfig, readToken } from "#pr-watch/config";
import type { Entry } from "#pr-watch/deliver";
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
    console.log(`${requestId}\n  ${text.replaceAll("\n", "\n  ")}`);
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
    ...deps, heartbeat: readHeartbeat, newId: randomUUID, save: async state => { if (!isDry) await saveState(statePath, state); },
  });
  const files = requestsIn(join(dirname(path), "runs"));
  const requests: Requests = isDry ? { ...files, remove: async () => true, saveLooks: async () => {} } : files;
  // At 60 seconds, 2400 calls of gh an hour at most. At least 12, so that a run with a thousand jobs can be read.
  const { look } = runWatcher(requests, deps, { reads: Math.max(12, Math.floor(config.intervalSeconds * 2 / 3)) });
  if (isDry || values.once) {
    const isFine = await poll();
    if (!await look() || !isFine) process.exitCode = 1;
    return;
  }
  const forever = async (once: () => Promise<boolean>) => {
    while (true) {
      await once();
      await new Promise<void>(resolve => { setTimeout(resolve, config.intervalSeconds * 1_000); });
    }
  };
  // They share no state. Each has its own pace, so that neither waits while the other one hangs.
  await Promise.all([forever(poll), forever(look)]);
}

try {
  await main();
} catch (error) {
  console.error(`pr-watch: ${error instanceof Error ? error.message : "unknown error"}`);
  // Also if the other of the two still works. launchd starts both again.
  process.exit(1);
}
