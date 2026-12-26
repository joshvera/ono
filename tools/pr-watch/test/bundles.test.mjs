// One message for all that is pending, and what happens to it if something goes wrong.
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseState, writeState } from "../src/state.ts";
import { MINUTE, REPO, sha } from "./support/hub.mjs";
import { setup } from "./support/watch.mjs";

const NOTE = "Notice from pr-watch — verify live state with `gh` before acting.";
const kinds = news => news.map(one => one.replace(/-[0-9a-f]{8}$/, ""));

/** Past its baseline, with a green default branch and open pull requests without checks. */
async function watching(options, numbers = [7, 8]) {
  const it = setup({ defaultBranch: true, ...options });
  it.hub.land(1);
  it.hub.commitChecks(1, { a: "SUCCESS" });
  for (const number of numbers) it.hub.open(number);
  assert.deepEqual(await it.poll(), []);
  return it;
}

test("all that is pending is one message: the default branch, what failed, what passed, and the rest", async () => {
  const it = await watching({}, [3, 4, 5, 6]);
  it.hub.change(3, { state: "MERGED" });
  it.hub.checks(4, { a: "SUCCESS" });
  it.hub.checks(5, { a: "FAILURE" });
  it.hub.change(6, { mergeable: "CONFLICTING" });
  it.hub.land(2);
  it.hub.commitChecks(2, { a: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["default checks-fail", "5 checks-fail", "6 conflicting", "4 checks-pass", "3 merged"]);
  assert.deepEqual(it.ono.prompts.map(({ text }) => text), [[
    "pr-watch has 5 notices, the most urgent first:",
    `- ${REPO} default branch at 2222222: checks failed (1 failed, 0 passed).`,
    `- ${REPO}#5 at 1111111: checks failed (1 failed, 0 passed). Mergeable: yes.`,
    `- ${REPO}#6 at 1111111: conflicts with its base branch.`,
    `- ${REPO}#4 at 1111111: checks passed (1/1 passed). Mergeable: yes.`,
    `- ${REPO}#3 at 1111111: merged.`,
    NOTE,
  ].join("\n")]);
  assert.deepEqual(new Set(it.log.map(({ requestId }) => requestId)), new Set([it.ono.prompts[0].requestId]));
  assert.deepEqual(await it.poll(), []);
});

test("a message is one wake, however much is in it", async () => {
  const it = await watching({ maxWakesPerHour: 2 });
  for (const digit of [2, 3, 4]) {
    for (const number of [7, 8]) {
      it.hub.push(number, digit);
      it.hub.checks(number, { a: "FAILURE" });
    }
    assert.equal((await it.poll()).length, digit < 4 ? 2 : 0);
  }
  it.hub.land(2);
  it.hub.commitChecks(2, { a: "FAILURE" });
  assert.deepEqual(await it.poll(), []);
  it.hub.now += 60 * MINUTE;
  assert.deepEqual(kinds(await it.poll()), ["default checks-fail", "7 checks-fail", "8 checks-fail"]);
  assert.equal(it.ono.prompts.length, 3);
});

test("the repositories of a project share a message, and each project has its own", async () => {
  const it = await watching({ others: { "example/one": "p2", "example/two": "p1" }, defaultBranch: false }, [7]);
  it.hub.change(7, { mergeable: "CONFLICTING" });
  await it.poll();
  assert.deepEqual(it.ono.prompts.map(({ text }) => text.match(/[a-z]+\/[a-z-]+/g)), [[REPO, "example/two"], ["example/one"]]);
});

test("host-watch is in the message of its project, with what to look at", async () => {
  const it = await watching({ hostWatch: { projectId: "p1", heartbeat: "/beat" } }, [7]);
  it.beat = Math.floor(it.hub.now / 1_000);
  for (let minutes = 0; minutes < 6; minutes++) await it.poll();
  it.hub.checks(7, { a: "SUCCESS" });
  await it.poll();
  assert.equal(it.ono.prompts.length, 1);
  assert.match(it.ono.prompts[0].text, /:\n- host-watch has given no sign .* Notice from pr-watch — look at its launchd job and its log before acting\.\n- .*#7/);
});

test("what has no room is counted, and comes with the next message, and the most urgent never waits", async () => {
  const numbers = Array.from({ length: 200 }, (_, n) => n + 1);
  const it = await watching({}, numbers);
  for (const number of numbers) it.hub.checks(number, { a: number > 190 ? "FAILURE" : "SUCCESS" });
  const first = await it.poll();
  const [{ text }] = it.ono.prompts;
  assert.ok(text.length <= 10_000 && text.length > 9_000, `${text.length}`);
  assert.deepEqual(kinds(first).slice(0, 10), numbers.slice(190).map(number => `${number} checks-fail`));
  assert.ok(text.endsWith(`\n${200 - first.length} more had no room here. A later message has them, as they are by then.\n${NOTE}`));
  it.restart();
  const all = [...first];
  while (all.length < 200) {
    const more = await it.poll();
    assert.notEqual(more.length, 0);
    all.push(...more);
  }
  assert.equal(new Set(all).size, 200);
  assert.deepEqual(await it.poll(), []);
});

test("a message that may not have come goes out again as it was, under its ID. The next one says how things are by then", async () => {
  const it = await watching();
  const { prompt } = it.ono;
  const tried = [];
  it.ono.prompt = async (...args) => { tried.push(args); throw new Error("no network"); };
  it.hub.checks(7, { a: "FAILURE" });
  it.hub.checks(8, { a: "FAILURE" });
  await it.poll();
  it.restart();
  it.hub.push(7, 2);
  it.hub.checks(7, { a: "SUCCESS" });
  await it.poll();
  assert.deepEqual(tried[1], tried[0], "whatever has changed since");
  it.ono.prompt = prompt;
  assert.deepEqual(kinds(await it.poll()).sort(), ["7 checks-fail", "8 checks-fail"]);
  const [agentId, requestId, text] = tried[0];
  assert.deepEqual(it.ono.prompts, [{ agentId, requestId, text }]);
  assert.deepEqual(kinds(await it.poll()), ["7 checks-pass"]);
  assert.match(it.ono.prompts[1].text, /#7 at 2222222: checks passed/);
  assert.notEqual(it.ono.prompts[1].requestId, requestId, "once it is taken, the next is another message");
  assert.deepEqual(await it.poll(), []);
});

test("while a message is owed nothing else is sent, and the state file has that one message, however long it takes", async () => {
  const it = await watching();
  const tried = [];
  it.ono.prompt = async (...args) => { tried.push(args.join("\n")); throw new Error("no network"); };
  it.hub.checks(7, { a: "FAILURE" });
  await it.poll();
  const { sending } = JSON.parse(it.saved);
  for (let digit = 2; digit < 9; digit++) {
    it.hub.push(7, digit);
    it.hub.checks(7, { a: "FAILURE" });
    await it.poll();
    assert.equal(it.fine, false);
  }
  assert.deepEqual(JSON.parse(it.saved).sending, sending);
  assert.deepEqual([tried.length, new Set(tried).size], [8, 1]);
  assert.deepEqual(it.log.map(({ result }) => result), ["failed"], "logged once");
});

test("if ono-worker has other words under the ID, the message goes out under a new one", async () => {
  const it = await watching();
  const { prompt } = it.ono;
  const tried = [];
  it.ono.prompt = async (...args) => { tried.push(args); return "conflict"; };
  it.hub.checks(7, { a: "FAILURE" });
  await it.poll();
  assert.equal(it.fine, false);
  it.ono.prompt = prompt;
  assert.deepEqual(kinds(await it.poll()), ["7 checks-fail"]);
  const [{ requestId, text }] = it.ono.prompts;
  assert.equal(text, tried[0][2]);
  assert.notEqual(requestId, tried[0][1]);
  assert.deepEqual(JSON.parse(it.saved).sending, {});
});

test("a repository that cannot be read does not hold up the rest of the message", async () => {
  const it = await watching();
  const { gh } = it.hub;
  it.hub.gh = async args => { if (args[0] === "api") throw new Error("no answer"); return gh(args); };
  it.restart();
  it.hub.checks(7, { a: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-fail"]);
  assert.equal(it.fine, false);
});

test("a state file from before there were messages is read, and one with a message that is owed comes back whole", async () => {
  const old = JSON.stringify({ version: 1, repos: { [REPO]: { baselinedAt: 1, prs: { 7: {
    state: "OPEN", headSha: sha(1), checksState: "fail", mergeable: "CONFLICTING", reviewState: "NONE", trusted: 0, outsiders: 0, announced: [],
  } } } }, wakes: { p1: [5] }, told: { [REPO]: [sha(1)] }, silence: null, missingSince: null });
  assert.equal(parseState(old, "state").sending.size, 0);
  const it = await watching({ hostWatch: { projectId: "p1", heartbeat: "/beat" } });
  for (let minutes = 0; minutes < 6; minutes++) await it.poll();
  it.ono.prompt = async () => { throw new Error("no network"); };
  it.hub.checks(7, { a: "FAILURE" });
  it.hub.comment(7, "stranger");
  it.hub.change(8, { state: "CLOSED" });
  it.hub.land(2);
  it.hub.commitChecks(2, { a: "FAILURE" });
  await it.poll();
  await it.poll();
  const { text, notices } = JSON.parse(it.saved).sending.p1;
  assert.deepEqual([notices.length, text.split("\n").length], [5, 7], text);
  assert.deepEqual(JSON.parse(writeState(parseState(it.saved, "state"))), JSON.parse(it.saved));
  assert.throws(() => parseState(it.saved.replace('"about": "branch"', '"about": "obey"'), "state"), /sending\.p1\.notices\[\d\]\.about/);
});
