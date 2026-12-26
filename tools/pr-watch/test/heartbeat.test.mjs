import assert from "node:assert/strict";
import { mkdtemp, rm, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { parseConfig } from "../src/config.ts";
import { readHeartbeat } from "../src/heartbeat.ts";
import { parseState } from "../src/state.ts";
import { setup } from "./support/watch.mjs";

const hostWatch = { projectId: "p2", heartbeat: "/beat" };
const seconds = ms => Math.floor(ms / 1_000);

/** A watcher of a host-watch that beats, and the notices about it. */
async function watching(options = {}) {
  const watch = setup({ hostWatch, ...options });
  const polls = async (count, beats = false) => {
    for (let one = 0; one < count; one += 1) {
      if (beats) watch.beat = seconds(watch.hub.now + 60_000);
      await watch.poll();
    }
    return watch.ono.prompts.length;
  };
  assert.equal(await polls(3, true), 0);
  return { watch, polls };
}

test("a heartbeat that is older than five minutes is told once, to its own project", async () => {
  const { watch, polls } = await watching();
  assert.equal(await polls(5), 0, "five minutes are not more than five");
  assert.equal(await polls(1), 0, "the first look at which it is too old");
  assert.equal(await polls(1), 1);
  const [{ text }] = watch.ono.prompts;
  assert.equal(watch.log[0].notice, `pr-watch:host-watch:${watch.beat}:silent`);
  assert.equal(text, "host-watch has given no sign of life for 7 minutes. Until it runs again, nobody is told when this machine runs out of "
    + "memory or disk. Notice from pr-watch — look at its launchd job and its log before acting.");
  assert.deepEqual([watch.log[0].repo, watch.log[0].projectId, watch.log[0].result], ["host-watch", "p2", "delivered"]);
  assert.equal(await polls(20), 1);
  watch.restart();
  assert.equal(await polls(5), 1, "also not after a restart");
  watch.beat = null;
  assert.equal(await polls(10), 1, "and not when the file is removed as well");
});

test("after it has run again, the next silence is news", async () => {
  const { polls } = await watching();
  assert.equal(await polls(7), 1);
  assert.equal(await polls(2, true), 1);
  assert.equal(await polls(7), 2);
});

test("one look right after the machine slept says nothing", async () => {
  const { watch, polls } = await watching();
  for (let nights = 0; nights < 3; nights += 1) {
    watch.hub.now += 8 * 3_600_000;
    assert.equal(await polls(1), 0);
    assert.equal(await polls(2, true), 0);
  }
  watch.restart();
  watch.hub.now += 8 * 3_600_000;
  assert.equal(await polls(1), 0, "also if it is the first look");
  assert.equal(await polls(1), 1, "but at the second look it is still too old");
});

test("a file that is not there is told after five minutes, and again if it disappears a second time", async () => {
  const watch = setup({ hostWatch });
  const polls = async count => { for (let one = 0; one < count; one += 1) await watch.poll(); return watch.ono.prompts.length; };
  assert.equal(await polls(7), 0);
  assert.equal(await polls(1), 1);
  assert.match(watch.ono.prompts[0].text, /^host-watch has no heartbeat file, for 7 minutes/);
  assert.equal(await polls(10), 1);
  watch.beat = seconds(watch.hub.now + 60_000);
  await polls(1);
  watch.beat = null;
  assert.equal(await polls(9), 2);
  const [first, second] = watch.log.map(({ notice }) => notice);
  assert.notEqual(first, second);
});

test("a crash right after the prompt about a missing file repeats it with the same ID", async () => {
  const watch = setup({ hostWatch });
  const polls = async count => { for (let one = 0; one < count; one += 1) await watch.poll(); return watch.ono.prompts.length; };
  assert.equal(await polls(7), 0);
  let before;
  const { prompt } = watch.ono;
  watch.ono.prompt = (...args) => { before ??= watch.saved; return prompt(...args); };
  assert.equal(await polls(1), 1);
  watch.restart(before);
  assert.equal(await polls(10), 2);
  const [first, second] = watch.ono.prompts.map(({ requestId }) => requestId);
  assert.equal(first, second);
});

test("a trouble that comes back after a notice went out is said again", async () => {
  const { watch, polls } = await watching();
  const { prompt } = watch.ono;
  const fails = async () => { throw new Error("no answer"); };
  watch.ono.prompt = fails;
  await polls(9);
  watch.ono.prompt = prompt;
  assert.equal(await polls(1), 1);
  // It ran again for a moment, and nobody looked meanwhile.
  watch.beat += 60;
  watch.ono.prompt = fails;
  await polls(9);
  assert.equal(watch.said.filter(line => line === "project p2: no answer").length, 2);
});

test("it is told while GitHub fails, and waits for an orchestrator", async () => {
  const { watch, polls } = await watching();
  watch.hub.gh = async () => { throw new Error("no network"); };
  watch.restart();
  const { orchestrator } = watch.ono;
  watch.ono.orchestrator = async () => null;
  assert.equal(await polls(9), 0);
  watch.ono.orchestrator = orchestrator;
  assert.equal(await polls(1), 1);
  assert.match(watch.ono.prompts[0].text, /for 10 minutes/);
});

test("without hostWatch nobody looks", async () => {
  const watch = setup();
  for (let one = 0; one < 10; one += 1) await watch.poll();
  assert.deepEqual(watch.ono.prompts, []);
});

test("the file's time is read, and one that is not there is no error", async t => {
  const directory = await mkdtemp(join(tmpdir(), "pr-watch-"));
  t.after(() => rm(directory, { recursive: true }));
  const file = join(directory, "heartbeat");
  assert.equal(await readHeartbeat(file), null);
  await writeFile(file, "");
  await utimes(file, 1_700_000_000, 1_700_000_000);
  assert.equal(await readHeartbeat(file), 1_700_000_000);
  await assert.rejects(readHeartbeat(join(file, "below")));
});

test("the configuration, and a state from before there was host-watch", () => {
  const config = hostWatch => ({ workerUrl: "https://worker.test", repos: {}, hostWatch });
  assert.match(parseConfig(config({ projectId: "p" })).hostWatch.heartbeat, /^\/.*\/\.local\/state\/host-watch\/heartbeat$/);
  assert.equal(parseConfig({ workerUrl: "https://worker.test", repos: {} }).hostWatch, null);
  assert.throws(() => parseConfig(config({})), /hostWatch\.projectId/);
  assert.throws(() => parseConfig(config({ projectId: "p", minutes: 3 })), /hostWatch\.minutes is not known/);
  assert.equal(parseState('{"version":1,"repos":{},"wakes":{}}', "state").silence, null);
});
