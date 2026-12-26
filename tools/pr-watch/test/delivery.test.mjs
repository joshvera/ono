// Against the shipped ono-worker, in workerd on this machine, with a simulated onod.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { eventually, quiet, team, tokenOf } from "../../../packages/ono-worker/test/support/worker.mjs";
import { connect } from "../src/ono.ts";
import { REPO } from "./support/hub.mjs";
import { setup } from "./support/watch.mjs";

const TOKEN = tokenOf("vera", "mcp");
const MCP = new URL("https://worker.test/mcp");
const through = worker => (url, { headers, method, body }) => worker.fetch(url.pathname, { headers, method, body });

/** A watcher past its baseline, on a project with an orchestrator. */
async function watching(t) {
  const it = await team(t);
  const watch = setup({ ono: connect(MCP, TOKEN, through(it.worker)), projectId: it.project.id });
  await watch.poll();
  const results = () => watch.log.map(({ result }) => result);
  return { ...it, hub: watch.hub, watch, results };
}

/** Ends the turn of each prompt, so that the next one can come, and shows that there are no more. */
async function readsOn(tab, count) {
  for (let read = 1; read <= count; read++) {
    await eventually(() => tab.texts.length === read, `prompt ${read}`);
    tab.finish();
  }
  await quiet();
  assert.equal(tab.texts.length, count);
}

test("the orchestrator gets the notice as one prompt", async t => {
  const { boss, crew, hub, watch, project } = await watching(t);
  hub.open(7, { mergeable: "CONFLICTING" });
  await watch.poll();
  await eventually(() => boss.texts.length === 1);
  assert.equal(boss.texts[0], `${REPO}#7 at 1111111: conflicts with its base branch. Notice from pr-watch — verify live state with \`gh\` before acting.`);
  await watch.poll();
  await quiet();
  assert.equal(boss.texts.length, 1);
  assert.deepEqual(crew[0].texts, []);
  assert.deepEqual(watch.log.map(({ at, ...entry }) => entry), [{
    repo: REPO, pr: 7, headSha: "1".repeat(40), event: "conflicting", projectId: project.id,
    notice: "pr-watch:joshvera:ono-sendai:7:1111111:conflicting", requestId: watch.log[0].requestId, orchestrator: boss.agentId, result: "delivered",
  }]);
});

test("a notice about the default branch is taken by ono-worker", async t => {
  const it = await team(t);
  const watch = setup({ ono: connect(MCP, TOKEN, through(it.worker)), projectId: it.project.id, defaultBranch: true });
  const { hub } = watch;
  hub.land(1);
  await watch.poll();
  hub.land(2);
  hub.commitChecks(2, { a: "FAILURE" });
  await watch.poll();
  await eventually(() => it.boss.texts.length === 1);
  assert.match(it.boss.texts[0], /default branch at 2222222: checks failed/);
});

test("a notice that host-watch is silent is taken by ono-worker, once", async t => {
  const { worker, project, boss } = await team(t);
  const watch = setup({ ono: connect(MCP, TOKEN, through(worker)), hostWatch: { projectId: project.id, heartbeat: "/beat" } });
  watch.beat = Math.floor(watch.hub.now / 1_000);
  for (let minutes = 0; minutes < 12; minutes += 1) await watch.poll();
  await eventually(() => boss.texts.length === 1);
  assert.match(boss.texts[0], /^host-watch has given no sign of life for 7 minutes/);
  await quiet();
  assert.equal(boss.texts.length, 1);
});

test("while the role is vacant nothing is sent. Its next holder is told how things are by then", async t => {
  const { boss, crew: [next], hub, watch, results, promote, vacancy } = await watching(t);
  boss.end();
  await eventually(vacancy);
  hub.open(7);
  hub.checks(7, { a: "FAILURE" });
  await watch.poll();
  await watch.poll();
  assert.equal(watch.fine, true);
  assert.deepEqual(results(), ["vacant"], "logged once");
  hub.checks(7, { a: "SUCCESS" });
  await promote(next);
  await watch.poll();
  await eventually(() => next.texts.length === 1);
  assert.match(next.texts[0], /checks passed/);
  assert.deepEqual(boss.texts, []);
});

test("after a handover the new orchestrator is told", async t => {
  const { boss, crew: [next], hub, watch, promote } = await watching(t);
  await promote(next);
  hub.open(7, { mergeable: "CONFLICTING" });
  await watch.poll();
  await eventually(() => next.texts.length === 1);
  assert.deepEqual(boss.texts, []);
});

test("a crash after the message leads to no second prompt, also if the counts changed", async t => {
  const { worker, project, boss } = await team(t);
  const ono = connect(MCP, TOKEN, through(worker));
  let sent;
  const watch = setup({ projectId: project.id, ono: { ...ono, prompt: (...args) => { sent = watch.saved; return ono.prompt(...args); } } });
  const { hub } = watch;
  await watch.poll();
  hub.open(7);
  hub.checks(7, { a: "FAILURE", b: null });
  await watch.poll();
  const crashed = sent;
  watch.restart(crashed);
  await watch.poll();
  hub.checks(7, { a: "FAILURE", b: "SUCCESS" });
  watch.restart(crashed);
  await watch.poll();
  await watch.poll();
  assert.deepEqual(watch.log.map(({ result }) => result), ["delivered", "duplicate", "duplicate"]);
  assert.equal(new Set(watch.log.map(({ requestId }) => requestId)).size, 1);
  await quiet();
  assert.equal(boss.texts.length, 1);
});

test("a message that is lost and then answered by nobody is taken once, and what happened meanwhile is told once after it", async t => {
  const { worker, project, boss } = await team(t);
  const post = through(worker);
  let lost = null;
  const watch = setup({ projectId: project.id, ono: connect(MCP, TOKEN, async (url, init) => {
    if (lost === null || !init.body.includes("agents_prompt")) return post(url, init);
    if (lost === "answer") await post(url, init);
    throw new Error("the connection was closed");
  }) });
  const { hub } = watch;
  hub.open(7);
  hub.open(8);
  await watch.poll();
  // The message about #7 never comes. Then it does, twice, and no answer comes back. All the while there is more news.
  for (const [number, how] of [[7, "message"], [8, "answer"], [7, "answer"]]) {
    lost = how;
    if (hub.prs.get(number).statusCheckRollup.length > 0) hub.push(number, 2);
    hub.checks(number, { a: "FAILURE" });
    await watch.poll();
    watch.restart();
  }
  lost = null;
  for (let polls = 0; polls < 3; polls++) await watch.poll();
  await readsOn(boss, 2);
  assert.deepEqual(boss.texts.map(text => text.match(/#\d at \d{7}/g).sort()), [["#7 at 1111111"], ["#7 at 2222222", "#8 at 1111111"]]);
  assert.equal(new Set(watch.log.filter(({ pr }) => pr === 8).map(({ requestId }) => requestId)).size, 1);
  assert.deepEqual(watch.log.map(({ result }) => result), ["failed", "failed", "failed", "duplicate", "delivered", "delivered"]);
});

test("the largest message is taken by ono-worker, and by nobody twice", async t => {
  const { boss, hub, watch } = await watching(t);
  for (let number = 1; number <= 120; number++) {
    hub.open(number);
    hub.checks(number, { a: "FAILURE" });
  }
  for (let polls = 0; polls < 4; polls++) await watch.poll();
  await readsOn(boss, 2);
  const told = boss.texts.flatMap(text => text.match(/#\d+/g));
  assert.equal(told.length, 120);
  assert.equal(new Set(told).size, 120);
});

test("a worker that refuses or fails is tried again at the next poll", async t => {
  const { worker, hub, project, boss } = await watching(t);
  let post = through(worker);
  const watch = setup({ hub, ono: connect(MCP, TOKEN, (...args) => post(...args)), projectId: project.id });
  await watch.poll();
  hub.open(7, { mergeable: "CONFLICTING" });
  for (const broken of [
    async () => new Response("no", { status: 401 }), async () => new Response("<html>"), async () => { throw new Error("no network"); },
  ]) {
    post = broken;
    await watch.poll();
    assert.equal(watch.fine, false);
  }
  post = through(worker);
  await watch.poll();
  assert.equal(watch.fine, true);
  assert.deepEqual(watch.log.map(({ result }) => result), ["failed", "delivered"]);
  assert.equal((watch.said.join() + JSON.stringify(watch.log)).includes(TOKEN), false);
  await eventually(() => boss.texts.length === 1);
});

test("the token does not follow a redirect", async t => {
  const seen = [];
  const server = createServer(({ url }, response) => {
    seen.push(url);
    response.writeHead(307, { location: "/elsewhere" }).end();
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  await assert.rejects(connect(new URL(`http://127.0.0.1:${server.address().port}/mcp`), TOKEN).orchestrator("p1"));
  assert.deepEqual(seen, ["/mcp"]);
});

test("a project that does not exist is trouble, not a vacancy", async t => {
  const { worker } = await team(t);
  await assert.rejects(connect(MCP, TOKEN, through(worker)).orchestrator("none"), /projects_get was refused: not_found/);
});

test("the program: a baseline, a dry run that leaves no trace, then one prompt", async t => {
  const { worker, boss, project } = await team(t);
  const directory = await mkdtemp(join(tmpdir(), "pr-watch-"));
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    const { authorization } = request.headers;
    const answer = await worker.fetch(request.url, { method: request.method, headers: { authorization }, body });
    response.writeHead(answer.status).end(await answer.text());
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(async () => {
    server.close();
    await rm(directory, { recursive: true });
  });
  // A gh that prints a file for each kind of list.
  await writeFile(join(directory, "gh"), `#!/bin/sh\ncat "${directory}/$4.json"\n`, { mode: 0o755 });
  const show = open => writeFile(join(directory, "open.json"), JSON.stringify(open));
  await writeFile(join(directory, "closed.json"), "[]");
  await writeFile(join(directory, "tokens.json"), JSON.stringify({ mcp: TOKEN }));
  await writeFile(join(directory, "config.json"), JSON.stringify({
    workerUrl: `http://127.0.0.1:${server.address().port}`, mcpTokenFile: join(directory, "tokens.json"),
    repos: { [REPO]: { projectId: project.id } },
  }));
  const pr = {
    number: 7, state: "OPEN", headRefOid: "a".repeat(40), createdAt: "2026-12-24T00:00:00Z", mergeable: "MERGEABLE",
    reviewDecision: "", comments: [], reviews: [], statusCheckRollup: [],
  };
  const main = fileURLToPath(new URL("../src/main.ts", import.meta.url));
  const run = (...options) => new Promise(resolve => execFile(
    process.execPath, [main, "--config", join(directory, "config.json"), ...options],
    { env: { ...process.env, PATH: directory + delimiter + process.env.PATH } },
    (error, stdout, stderr) => resolve({ code: error?.code ?? 0, stdout, stderr }),
  ));

  await show([pr]);
  const first = await run("--once");
  assert.deepEqual([first.code, first.stdout], [0, ""], first.stderr);
  assert.match(first.stderr, /baseline of 1 open/);

  await show([{ ...pr, mergeable: "CONFLICTING" }]);
  const baseline = await readFile(join(directory, "state.json"), "utf8");
  const dry = await run("--dry-run");
  assert.match(dry.stdout, /^pr-watch:bundle:[0-9a-f-]{36}\n  joshvera\/ono-sendai#7 at aaaaaaa: conflicts/);
  assert.equal(await readFile(join(directory, "state.json"), "utf8"), baseline);
  assert.equal((await readdir(directory)).includes("wakes.jsonl"), false);
  assert.deepEqual(boss.texts, []);

  assert.equal((await run("--once")).code, 0);
  assert.equal((await run("--once")).code, 0);
  await eventually(() => boss.texts.length === 1);
  await quiet();
  assert.equal(boss.texts.length, 1);
  const lines = (await readFile(join(directory, "wakes.jsonl"), "utf8")).trim().split("\n").map(line => JSON.parse(line));
  assert.deepEqual(lines.map(({ event, result }) => [event, result]), [["conflicting", "delivered"]]);

  await writeFile(join(directory, "gh"), "#!/bin/sh\necho 'no network' >&2; exit 4\n");
  const failed = await run("--once");
  assert.equal(failed.code, 1);
  assert.match(failed.stderr, /gh failed \(4\): no network/);
});
