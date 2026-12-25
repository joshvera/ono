import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { parseConfig, readToken } from "../src/config.ts";
import { loadState, parseState } from "../src/state.ts";

const config = (fields = {}) => ({ workerUrl: "https://worker.test", repos: { "o/r": { projectId: "p1" } }, ...fields });

test("the defaults", () => {
  const { workerUrl, intervalSeconds, maxWakesPerHour, repos, token } = parseConfig(config());
  assert.deepEqual([workerUrl.href, intervalSeconds, maxWakesPerHour], ["https://worker.test/mcp", 60, 30]);
  assert.equal(repos.get("o/r").trustedActors.size, 0);
  assert.equal(repos.get("o/r").defaultBranch, false, "opt-in");
  assert.deepEqual([repos.get("o/r").mute.size, repos.get("o/r").passWhenRequired], [0, false]);
  const filtered = parseConfig(config({ repos: { "o/r": { projectId: "p1", mute: ["merged", "checks-unverified"], passWhen: "required" } } })).repos.get("o/r");
  assert.deepEqual([[...filtered.mute], filtered.passWhenRequired], [["merged", "checks-unverified"], true]);
  assert.match(token.file, /^\/.*\/\.config\/ono\/tokens\.json$/);
  assert.equal(parseConfig(config({ workerUrl: "http://127.0.0.1:47800" })).workerUrl.href, "http://127.0.0.1:47800/mcp");
});

test("a wrong configuration is refused, and the error names the place", () => {
  for (const [fields, message] of [
    [{ workerUrl: "http://worker.test" }, /workerUrl/], [{ workerUrl: "worker" }, /workerUrl/],
    [{ intervalSeconds: 1 }, /intervalSeconds/], [{ maxWakesPerHour: 0 }, /maxWakesPerHour/], [{ interval: 5 }, /interval is not known/],
    [{ repos: { "--web": { projectId: "p" } } }, /repos\.--web/], [{ repos: { ["o/" + "r".repeat(77)]: { projectId: "p" } } }, /at most 78/],
    [{ repos: { "o/r": {} } }, /repos\.o\/r\.projectId/], [{ repos: { "o/r": { projectId: "p", defaultBranch: "main" } } }, /defaultBranch/], [{ repos: { "o/r": { projectId: "p", trusted: [] } } }, /trusted is not known/],
    [{ repos: { "o/r": { projectId: "p", mute: ["merge"] } } }, /repos\.o\/r\.mute\[0\] must be one of checks-pass, /],
    [{ repos: { "o/r": { projectId: "p", mute: "merged" } } }, /mute must be a list/],
    [{ repos: { "o/r": { projectId: "p", mute: ["default-checks-fail"] } } }, /mute\[0\]/],
    [{ repos: { "o/r": { projectId: "p", passWhen: "all" } } }, /passWhen must be one of required/],
    [{ repos: { "o/r": { projectId: "p", passWhen: true } } }, /passWhen/],
  ]) assert.throws(() => parseConfig(config(fields)), message);
});

test("the token comes from ono's file or a variable, and never appears in an error", async t => {
  const directory = await mkdtemp(join(tmpdir(), "pr-watch-"));
  t.after(() => rm(directory, { recursive: true }));
  const file = join(directory, "tokens.json");
  await writeFile(file, '{"host":"h-secret","mcp":"m-secret"}');
  assert.equal(await readToken({ file }), "m-secret");
  process.env.PR_WATCH_TEST = "from-env";
  t.after(() => { delete process.env.PR_WATCH_TEST; });
  assert.equal(await readToken({ env: "PR_WATCH_TEST" }), "from-env");
  await assert.rejects(readToken({ env: "PR_WATCH_NONE" }), /PR_WATCH_NONE/);
  for (const broken of ['{"mcp":"two secret words"}', '{"mcp":"secret', '["secret"]']) {
    await writeFile(file, broken);
    await assert.rejects(readToken({ file }), error => !error.message.includes("secret"));
  }
});

test("no state is a new start, but a broken one is refused", async t => {
  const directory = await mkdtemp(join(tmpdir(), "pr-watch-"));
  t.after(() => rm(directory, { recursive: true }));
  const file = join(directory, "state.json");
  assert.equal((await loadState(file)).repos.size, 0);
  await writeFile(file, '{"version":1,"repos":');
  await assert.rejects(loadState(file), /state\.json is not JSON/);
  for (const broken of ["", "{}", '{"version":2,"repos":{},"wakes":{}}', '{"version":1,"repos":{"o/r":{"baselinedAt":1,"prs":{"7":{}}}},"wakes":{}}']) {
    assert.throws(() => parseState(broken, "state.json"), /state\.json/);
  }
});
