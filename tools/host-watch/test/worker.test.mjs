// host-watch against the shipped ono-worker, in workerd on this machine, with a simulated onod. The machine that is watched
// is made up: examples/made_up.rs.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { eventually, quiet, team, tokenOf } from "../../../packages/ono-worker/test/support/worker.mjs";

const TOKEN = tokenOf("vera", "mcp");
const root = resolve(import.meta.dirname, "../../..");
const cargo = (...args) => execFileSync("cargo", args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
cargo("build", "-q", "--locked", "-p", "host-watch", "--example", "made_up");
const { target_directory: target } = JSON.parse(cargo("metadata", "--no-deps", "--format-version", "1"));
const program = join(target, "debug/examples/made_up");

/** A project with an orchestrator, and a way to run host-watch for it. */
async function watched(t) {
  // Before team's own, and after hooks run in that order: everything that calls the worker stops before it is disposed.
  let stop = async () => {};
  t.after(() => stop());
  const it = await team(t);
  const folder = await mkdtemp(join(tmpdir(), "host-watch-"));
  await mkdir(join(folder, "state"));
  let losesAnswers = false;
  async function forward(request, response) {
    let body = "";
    try {
      for await (const chunk of request) body += chunk;
    } catch (error) {
      // host-watch was killed while it sent, so there is nobody to answer.
      if (request.complete) throw error;
      return;
    }
    const { authorization } = request.headers;
    const answer = await it.worker.fetch(request.url, { method: request.method, headers: { authorization }, body });
    const text = await answer.text();
    if (losesAnswers && body.includes("agents_prompt")) return response.destroy();
    response.writeHead(answer.status).end(text);
  }
  const forwarding = new Set();
  const server = createServer((request, response) => {
    const done = forward(request, response);
    forwarding.add(done);
    done.finally(() => forwarding.delete(done));
  });
  await new Promise(done => server.listen(0, "127.0.0.1", done));
  await writeFile(join(folder, "tokens.json"), JSON.stringify({ mcp: TOKEN }));
  await writeFile(join(folder, "config.json"), JSON.stringify({
    workerUrl: `http://127.0.0.1:${server.address().port}`, projectId: it.project.id, mcpTokenFile: join(folder, "tokens.json"),
  }));
  /** Each host-watch that still runs, and when it is gone. */
  const running = new Map();
  function start(...machine) {
    const child = spawn(program, [join(folder, "config.json"), join(folder, "state"), ...machine], { stdio: ["pipe", "ignore", "ignore"] });
    const gone = new Promise(done => child.once("exit", done));
    running.set(child, gone);
    return {
      set: line => child.stdin.write(`${line}\n`),
      async kill() {
        running.delete(child);
        child.kill("SIGKILL");
        await gone;
      },
    };
  }
  stop = async () => {
    for (const child of running.keys()) child.kill("SIGKILL");
    await Promise.all(running.values());
    server.close();
    server.closeAllConnections();
    await Promise.all(forwarding);
    await rm(folder, { recursive: true, force: true, maxRetries: 5 });
  };
  const record = () => readFile(join(folder, "state/record.jsonl"), "utf8").catch(() => "");
  return { ...it, start, record, loseAnswers: does => { losesAnswers = does; } };
}

/** The disk is read every ten seconds. */
const later = isSo => eventually(isSo, String(isSo), 40_000);

test("the orchestrator gets one prompt when little space is left, and one when it is over", async t => {
  const { boss, crew, start, record } = await watched(t);
  const machine = start("free 58");
  await later(() => boss.texts.length === 1);
  assert.equal(boss.texts[0], "host-watch: disk space is low, 58.0 GiB free (told under 60.0 GiB). "
    + "Notice from host-watch. Look at the live state before acting.");
  boss.finish();
  machine.set("free 100");
  await later(() => boss.texts.length === 2);
  assert.match(boss.texts[1], /^host-watch: disk space is no longer low, 100\.0 GiB free\. It lasted \d+ s\. /);
  await later(async () => (await record()).split('"receipt":"delivered"').length === 3);
  await quiet();
  assert.equal(boss.texts.length, 2);
  assert.deepEqual(crew[0].texts, []);
});

test("an answer that is lost, and a crash after it, lead to no second prompt", async t => {
  const { boss, start, record, loseAnswers } = await watched(t);
  loseAnswers(true);
  const machine = start("free 58");
  await later(() => boss.texts.length === 1);
  await later(async () => (await record()).includes("ono-worker cannot be reached"));
  await machine.kill();
  loseAnswers(false);
  // The words are others by now, and ono-worker still knows it.
  start("free 50");
  await later(async () => (await record()).includes('"receipt":"conflict"'));
  await quiet();
  assert.equal(boss.texts.length, 1);
});

test("while the role is vacant the news waits, and its next holder is told how things are by then", async t => {
  const { boss, crew: [next], start, record, promote, vacancy } = await watched(t);
  boss.end();
  await eventually(vacancy);
  const machine = start("free 58");
  await later(async () => (await record()).includes("the project has no orchestrator"));
  machine.set("free 100");
  await later(async () => (await record()).includes('"event":"ended","rule":"disk-low"'));
  await promote(next);
  await later(() => next.texts.length === 1);
  assert.match(next.texts[0], /no longer low/);
  await quiet();
  assert.equal(next.texts.length, 1);
  assert.deepEqual(boss.texts, []);
});
