// run-watch against the shipped ono-worker, in workerd on this machine, with a simulated onod.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { eventually, quiet, team, tokenOf } from "../../../packages/ono-worker/test/support/worker.mjs";
import { connect } from "../src/ono.ts";
import { REPO } from "./support/hub.mjs";
import { setup } from "./support/runs.mjs";

const TOKEN = tokenOf("vera", "mcp");
const MCP = new URL("https://worker.test/mcp");

/** A worker that has asked about run 7, which goes on. */
async function asking(t, options) {
  const all = await team(t);
  let lost = false;
  const ono = connect(MCP, TOKEN, async (url, { headers, method, body }) => {
    const answer = await all.worker.fetch(url.pathname, { headers, method, body });
    if (lost) throw new Error("the connection was closed");
    return answer;
  });
  const it = setup({ ono });
  t.after(it.dispose);
  it.hub.attempt(7);
  await it.look();
  const [me] = all.crew;
  await it.ask(7, { agentId: me.agentId, ...options });
  const results = () => it.log.map(({ result }) => result);
  return { ...all, it, me, ono, results, lose: value => { lost = value; } };
}

test("the agent that asked gets one prompt, and its orchestrator none", async t => {
  const { it, me, boss, results } = await asking(t);
  await it.look();
  it.hub.changeRun(7, { conclusion: "failure" });
  await it.look();
  await it.look();
  await eventually(() => me.texts.length === 1);
  await quiet();
  assert.deepEqual(me.texts, [`${REPO} run 7, attempt 1: ended: failure. You asked to be told. Notice from run-watch — verify with `
    + `\`gh run view 7 --attempt 1 --repo ${REPO}\` before acting.`]);
  assert.deepEqual(boss.texts, []);
  assert.deepEqual(results(), ["delivered"]);
});

test("an answer that got lost leads to no second prompt, also if the run has gone on since", async t => {
  const { it, me, results, lose } = await asking(t, { until: "failure" });
  it.hub.changeRun(7, { jobs: ["failure", null] });
  lose(true);
  await it.look();
  lose(false);
  it.restart();
  it.hub.changeRun(7, { conclusion: "failure" });
  await it.look();
  await eventually(() => me.texts.length === 1);
  await quiet();
  assert.equal(me.texts.length, 1);
  assert.deepEqual(results(), ["failed", "conflict"]);
  assert.deepEqual((await it.requests.list()).requests, []);
});

test("while its machine is offline, ono-worker takes the prompt and keeps it", async t => {
  const { it, me, worker, onod, results } = await asking(t);
  await worker.disconnect(onod);
  it.hub.changeRun(7, { conclusion: "success" });
  await it.look();
  assert.deepEqual(results(), ["delivered"]);
  await worker.connect(onod);
  await eventually(() => me.texts.length === 1);
});

for (const [what, mode] of [["has ended", null], ["was archived", "archive"], ["was erased", "erase"]]) {
  test(`a request of an agent that ${what} is dropped, and it cannot ask again`, async t => {
    const { it, me, ono, worker, results } = await asking(t);
    me.end();
    await eventually(async () => !await ono.isLive(me.agentId));
    if (mode !== null) await worker.tool("agents_delete", { agentId: me.agentId, mode });
    it.hub.changeRun(7, { conclusion: "success" });
    await it.look();
    assert.equal(it.fine, true);
    assert.deepEqual(results(), ["gone"]);
    assert.deepEqual((await it.requests.list()).requests, []);
    it.hub.attempt(8);
    await assert.rejects(it.ask(8, { agentId: me.agentId }), /no open agent/);
  });
}

test("the programs: whoami, add, list, a dry run that leaves no trace, one prompt, cancel", async t => {
  const { worker, crew: [me] } = await team(t);
  const directory = await mkdtemp(join(tmpdir(), "run-watch-"));
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    const answer = await worker.fetch(request.url, { method: request.method, headers: { authorization: request.headers.authorization }, body });
    response.writeHead(answer.status).end(await answer.text());
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(async () => {
    server.close();
    await rm(directory, { recursive: true });
  });
  const session = me.agentId.slice(me.agentId.indexOf(":") + 1);
  // A gh that knows one run, and an ono that knows one session.
  await writeFile(join(directory, "gh"), `#!/bin/sh\ncase "$2" in */runs/7|*/runs/7/attempts/1) cat "${directory}/run.json";; */jobs*) echo '{"jobs":[]}';; *) echo "gh: Not Found (HTTP 404)" >&2; exit 1;; esac\n`, { mode: 0o755 });
  await writeFile(join(directory, "ono"), `#!/bin/sh\ncat "${directory}/sessions.json"\n`, { mode: 0o755 });
  await writeFile(join(directory, "sessions.json"), `${JSON.stringify({ id: session, conversation: "c1", tab: "session:s/block:b", ended: false })}\n`);
  const show = (status, conclusion) => writeFile(join(directory, "run.json"), JSON.stringify({ run_attempt: 1, status, conclusion }));
  await writeFile(join(directory, "tokens.json"), JSON.stringify({ mcp: TOKEN }));
  await writeFile(join(directory, "config.json"), JSON.stringify({
    workerUrl: `http://127.0.0.1:${server.address().port}`, mcpTokenFile: join(directory, "tokens.json"), repos: {},
  }));
  const run = (program, ...args) => new Promise(resolve => execFile(
    process.execPath, [fileURLToPath(new URL(`../src/${program}.ts`, import.meta.url)), "--config", join(directory, "config.json"), ...args],
    { env: { ...process.env, PATH: directory + delimiter + process.env.PATH, CLAUDE_CODE_SESSION_ID: "c1", CODEX_THREAD_ID: "" } },
    (error, stdout, stderr) => resolve({ code: error?.code ?? 0, stdout, stderr }),
  ));
  const files = async () => (await readdir(join(directory, "runs"))).filter(name => name !== "looks.json");
  await show("in_progress", null);

  assert.deepEqual(await run("run-watch", "whoami"), { code: 0, stdout: `${me.agentId}\n`, stderr: "" });
  const url = `https://github.com/${REPO}/actions/runs/7`;
  const early = await run("run-watch", "add", url);
  assert.deepEqual([early.code, early.stdout], [1, ""]);
  assert.match(early.stderr, /^run-watch: pr-watch does not run/);

  assert.equal((await run("main", "--once")).code, 0);
  const added = await run("run-watch", "add", `${url}/job/3?pr=1`);
  assert.equal(added.code, 0, added.stderr);
  const [, id] = /^([0-9a-f]{12}): .* gets one prompt\. It waits for joshvera\/ono-sendai run 7, attempt 1, to end\.\nEnd your turn/.exec(added.stdout);
  const listed = await run("run-watch", "list");
  assert.match(listed.stdout, new RegExp(`${id}  ${me.agentId} waits for ${REPO} run 7, attempt 1, to end\n$`));
  assert.match((await run("run-watch", "add", "8", "--repo", REPO)).stderr, /HTTP 404/);

  await show("completed", "success");
  const dry = await run("main", "--dry-run");
  assert.match(dry.stdout, new RegExp(`^run-watch:${id}\n  ${REPO} run 7, attempt 1: ended: success\\.`));
  assert.deepEqual(await files(), [`${id}.json`]);
  assert.deepEqual(me.texts, []);
  assert.equal((await run("main", "--once")).code, 0);
  assert.equal((await run("main", "--once")).code, 0);
  await eventually(() => me.texts.length === 1);
  await quiet();
  assert.equal(me.texts.length, 1);
  assert.deepEqual(await files(), []);
  assert.match(await readFile(join(directory, "wakes.jsonl"), "utf8"), /"event":"run-ended".*"result":"delivered"/);
  assert.match((await run("run-watch", "add", url)).stdout, /^Nothing to wait for, and no prompt will come: .* ended: success\.\n$/);

  await show("queued", null);
  const again = await run("run-watch", "add", "7", "--repo", REPO, "--first-failure", "--agent", me.agentId);
  assert.match(again.stdout, /attempt 1, to fail or end/);
  assert.equal((await run("run-watch", "cancel", again.stdout.slice(0, 12))).code, 0);
  assert.deepEqual(await files(), []);
  await show("completed", "success");
  assert.match((await run("run-watch", "add", `${url}/attempts/1`)).stdout, /attempt 1: ended: success/);
  assert.match((await run("run-watch", "add", `${url}/attempts/2`)).stderr, /HTTP 404/, "not the latest instead");
  const twice = await run("run-watch", "cancel", again.stdout.slice(0, 12));
  assert.deepEqual([twice.code, twice.stdout], [1, ""]);
  for (const wrong of [[], ["add"], ["add", "7"], ["add", "https://example.test/7"], ["cancel", "../config"], ["list", "x"], ["add", url, "--agent", "me"]]) {
    assert.equal((await run("run-watch", ...wrong)).code, 1, wrong.join(" "));
  }
});

/** pr-watch until it is stopped, with one request about a run whose reading takes for ever, or pull requests whose list does. */
async function running(t, { hangs, broken = false }) {
  const directory = await mkdtemp(join(tmpdir(), "run-watch-"));
  await mkdir(join(directory, "runs"));
  // A directory where the state is to be written.
  if (broken) await mkdir(join(directory, "state.json.new"));
  await writeFile(join(directory, "gh"), `#!/bin/sh
case "$1 $2" in ${hangs}) exec sleep 60;; "api rate_limit") echo '{"resources":{"core":{"remaining":5000}}}';; api*) touch "${directory}/read"; exit 1;; *) echo "[]";; esac\n`, { mode: 0o755 });
  await writeFile(join(directory, "runs", "0123456789ab.json"), JSON.stringify({ repo: REPO, run: 7, attempt: 1, until: "end", agentId: "mac:me", askedAt: 0 }));
  await writeFile(join(directory, "tokens.json"), JSON.stringify({ mcp: "none" }));
  await writeFile(join(directory, "config.json"), JSON.stringify({
    workerUrl: "http://127.0.0.1:9", mcpTokenFile: join(directory, "tokens.json"), repos: { [REPO]: { projectId: "p1" } },
  }));
  const main = fileURLToPath(new URL("../src/main.ts", import.meta.url));
  // A group of its own, so that the gh that hangs ends with it.
  const child = spawn(process.execPath, [main, "--config", join(directory, "config.json")], {
    detached: true, stdio: "ignore", env: { ...process.env, PATH: directory + delimiter + process.env.PATH },
  });
  const ended = once(child, "exit");
  t.after(async () => {
    try { process.kill(-child.pid, "SIGKILL"); } catch { /* all have ended */ }
    await ended;
    await rm(directory, { recursive: true, force: true });
  });
  return { ended, has: async name => (await readdir(directory)).includes(name) };
}

test("a run that takes for ever to read does not keep pr-watch from its pull requests", async t => {
  const { has } = await running(t, { hangs: '*/actions/runs/*' });
  await eventually(() => has("state.json"), "the baseline of the pull requests", 10_000);
});

test("pull requests that take for ever to read do not keep an agent waiting", async t => {
  const { has } = await running(t, { hangs: '"pr list"' });
  await eventually(() => has("read"), "a look at the run", 10_000);
});

test("trouble that ends pr-watch ends all of it, also while a run is read, so that launchd starts it again", async t => {
  const { ended } = await running(t, { hangs: '*/actions/runs/*', broken: true });
  const [code] = await Promise.race([ended, new Promise(resolve => setTimeout(resolve, 10_000, ["it still runs"]))]);
  assert.equal(code, 1);
});
