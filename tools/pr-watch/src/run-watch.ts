#!/usr/bin/env node
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import process from "node:process";
import { parseArgs } from "node:util";
import { ask, ownAgent, ownSession } from "#pr-watch/ask";
import type { Wish } from "#pr-watch/ask";
import { expand, parseConfig, readToken } from "#pr-watch/config";
import { gh } from "#pr-watch/github";
import { connect } from "#pr-watch/ono";
import { json } from "#pr-watch/parse";
import { agentIdOf, ID, repoOf, requestsIn } from "#pr-watch/requests";
import type { Request } from "#pr-watch/requests";

const USAGE = `usage: run-watch.ts add RUN [--first-failure] [--agent ID]
       run-watch.ts list
       run-watch.ts cancel REQUEST
       run-watch.ts whoami

Asks pr-watch to prompt an agent, once, when a GitHub Actions run has ended. Then end your turn instead of watching it.

  RUN              the run's URL, or its number with --repo OWNER/REPO. Its latest attempt, unless the URL names one
  --first-failure  as soon as a job has failed, or when the run ends if none does
  --agent ID       whom to prompt, as <host>:<session>. Default: the agent that runs this
  --config FILE    of pr-watch. Default: ~/.config/ono-pr-watch/config.json`;

const RUN_URL = /^https:\/\/github\.com\/([^/]+\/[^/]+)\/actions\/runs\/(\d+)(?:\/attempts\/(\d+))?(?:[/?#].*)?$/;

function runOf(given: string, repo: string | undefined): Pick<Wish, "repo" | "run" | "attempt"> {
  const [, inUrl, number = given, attempt] = RUN_URL.exec(given) ?? [];
  if (![number, attempt ?? "1"].every(one => /^[1-9]\d{0,14}$/.test(one))) throw new Error("RUN must be the URL of a run, or its number");
  const run = { repo: repoOf(inUrl ?? repo, inUrl === undefined ? "--repo" : "the repository in the URL"), run: Number(number) };
  return attempt === undefined ? run : { ...run, attempt: Number(attempt) };
}

const onoLs = (): Promise<string> => new Promise((resolve, reject) => {
  execFile("ono", ["ls", "--json"], { maxBuffer: 16 * 1024 * 1024, timeout: 10_000 }, (error, stdout) => {
    if (error === null) return resolve(stdout);
    reject(new Error("`ono ls` failed, so it is not known which agent you are. Pass --agent with your ID"));
  });
});

const waitsFor = ({ repo, run, attempt, until }: Request): string =>
  `${repo} run ${run}, attempt ${attempt}, ${until === "end" ? "to end" : "to fail or end"}`;

async function main(): Promise<void> {
  const { values, positionals: [command, given, ...more] } = parseArgs({ allowPositionals: true, options: {
    config: { type: "string" }, repo: { type: "string" }, agent: { type: "string" }, "first-failure": { type: "boolean" }, help: { type: "boolean" },
  } });
  if (values.help) return console.log(USAGE);
  const takesOne = command === "add" || command === "cancel";
  if ((!takesOne && command !== "list" && command !== "whoami") || takesOne !== (given !== undefined) || more.length > 0) throw new Error(USAGE);
  const path = expand(values.config ?? "~/.config/ono-pr-watch/config.json");
  const requests = requestsIn(join(dirname(path), "runs"));

  if (command === "list") {
    const { requests: all, broken } = await requests.list();
    const looks = await requests.looks();
    console.log(looks === null ? "pr-watch has never looked." : `pr-watch last looked at ${new Date(looks.lookedAt).toISOString()}.`);
    for (const one of all) {
      const misses = looks?.misses.get(one.id) ?? 0;
      console.log(`${one.id}  ${one.agentId} waits for ${waitsFor(one)}${misses > 0 ? ` (could not be read ${misses} times in a row)` : ""}`);
    }
    for (const name of broken) console.log(`${name} is no request. Nobody is told about it.`);
    return;
  }
  if (command === "cancel") {
    const id = given ?? "";
    if (!ID.test(id) || !await requests.remove(id)) throw new Error("there is no such request. It was told, cancelled, or never there");
    return console.log("Cancelled. A notice that is on its way at this moment still arrives.");
  }

  const config = parseConfig(json(await readFile(path, "utf8"), path));
  const ono = connect(config.workerUrl, await readToken(config.token));
  if (command === "whoami") return console.log(await ownAgent(ono, ownSession(await onoLs(), process.env)));
  const run = runOf(given ?? "", values.repo);
  const agentId = values.agent === undefined ? await ownAgent(ono, ownSession(await onoLs(), process.env)) : agentIdOf(values.agent, "--agent");
  const until = values["first-failure"] ? "failure" : "end";
  const newId = () => randomUUID().replaceAll("-", "").slice(0, 12);
  const asked = await ask({ requests, gh, ono, now: Date.now, newId, intervalSeconds: config.intervalSeconds }, { ...run, until, agentId });
  if ("request" in asked) {
    console.log(`${asked.request.id}: ${agentId} gets one prompt. It waits for ${waitsFor(asked.request)}.\nEnd your turn, and do not watch the run.`);
  } else {
    console.log(`Nothing to wait for, and no prompt will come: ${run.repo} run ${run.run}, attempt ${asked.attempt}: ${asked.facts}`);
  }
}

try {
  await main();
} catch (error) {
  const message = error instanceof Error ? error.message : "unknown error";
  console.error(message === USAGE ? USAGE : `run-watch: ${message}`);
  process.exitCode = 1;
}
