// What a repository can ask for: not to hear of some news, and not to hear of a pass before the required checks are in.
import assert from "node:assert/strict";
import { test } from "node:test";
import { MINUTE, REPO } from "./support/hub.mjs";
import { setup } from "./support/watch.mjs";

const kinds = news => news.map(one => one.replace(/-[0-9a-f]{8}$/, ""));
const NOTE = "Notice from pr-watch — verify live state with `gh` before acting.";

/** Past its baseline, with one open pull request. */
async function watching(options) {
  const it = setup(options);
  await it.poll();
  it.hub.open(7);
  assert.deepEqual(await it.poll(), []);
  return it;
}
const waiting = options => watching({ passWhenRequired: true, ...options });
/** Calls about branches, as their paths. */
const asked = hub => hub.calls.filter(([command, path]) => command === "api" && path !== "graphql").map(([, path]) => path);

test("without the keys nothing is asked about a branch, and the state has what it had", async () => {
  const it = await watching();
  it.hub.require("main", { rules: ["required"] });
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), ["7 checks-pass"], "as before: what is required does not matter");
  assert.deepEqual(asked(it.hub), []);
  assert.equal(it.hub.calls.some(args => args.join().includes("baseRefName")), false);
  assert.deepEqual(Object.keys(JSON.parse(it.saved).repos[REPO].prs[7]).sort(),
    ["announced", "checksState", "headSha", "mergeable", "outsiders", "reviewState", "state", "trusted"]);
});

for (const source of ["protection", "rules"]) {
  test(`a pass waits until every check that the ${source} of the base requires has passed`, async () => {
    const it = await waiting();
    it.hub.require("main", { [source]: ["required", "lint"] });
    it.hub.checks(7, { a: "SUCCESS", lint: "SUCCESS" });
    assert.deepEqual(await it.poll(), [], "one has not started");
    it.hub.checks(7, { a: "SUCCESS", lint: "SUCCESS", required: null });
    assert.deepEqual(await it.poll(), [], "it runs");
    it.hub.checks(7, { a: "SUCCESS", lint: "SUCCESS", required: "SKIPPED" });
    assert.deepEqual(await it.poll(), ["7 checks-pass"], "skipped counts, as for GitHub");
    assert.equal(it.ono.prompts[0].text, `${REPO}#7 at 1111111: checks passed (2/2 passed). Mergeable: yes. ${NOTE}`);
    it.hub.push(7, 2);
    it.hub.checks(7, { a: "SUCCESS" });
    assert.deepEqual(await it.poll(), [], "for each head");
  });
}

test("both sources count together, a commit status too, and checks that are not required still have to end", async () => {
  const it = await waiting();
  it.hub.require("main", { protection: ["deploy"], rules: ["required"] });
  it.hub.checks(7, { required: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  const [run] = it.hub.prs.get(7).statusCheckRollup;
  const status = { __typename: "StatusContext", context: "deploy", state: "SUCCESS", startedAt: run.completedAt };
  const slow = { ...run, name: "slow", status: "IN_PROGRESS", conclusion: "" };
  it.hub.change(7, { statusCheckRollup: [run, status, slow] });
  assert.deepEqual(await it.poll(), []);
  it.hub.change(7, { statusCheckRollup: [run, status] });
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
});

test("a base without requirements passes as before, and each pull request goes by its own base", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: ["required"] });
  it.hub.open(8, { baseRefName: "stack/one #2" });
  await it.poll();
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.checks(8, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), ["8 checks-pass"]);
  assert.ok(asked(it.hub).includes(`repos/${REPO}/branches/stack%2Fone%20%232`), "a name goes into the path as one part");
});

test("a branch is asked about once a look, and only while something on it passes", async () => {
  const it = await waiting();
  it.hub.open(8);
  await it.poll();
  it.hub.checks(7, { a: "FAILURE" });
  it.hub.checks(8, { a: null });
  await it.poll();
  assert.deepEqual(asked(it.hub), []);
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.checks(8, { a: "SUCCESS" });
  await it.poll();
  assert.equal(asked(it.hub).length, 2);
});

test("rules beyond the first hundred count", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: Array.from({ length: 150 }, (_, n) => `job${n}`) });
  const all = Object.fromEntries(Array.from({ length: 150 }, (_, n) => [`job${n}`, "SUCCESS"]));
  const { job149, ...most } = all;
  it.hub.checks(7, most);
  assert.deepEqual(await it.poll(), []);
  it.hub.checks(7, all);
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
});

test("a required check that never reports is told after half an hour, once, and a later pass is still news", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: ["secret name", "b"] });
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  it.hub.now += 26 * MINUTE;
  assert.deepEqual(await it.poll(), [], "29 minutes after it ended");
  assert.deepEqual(await it.poll(), ["7 checks-missing"]);
  assert.equal(it.ono.prompts[0].text,
    `${REPO}#7 at 1111111: checks are not complete: 2 of 2 required checks have not reported, 30 minutes after the others ended (1 passed). ` +
    `Mergeable: yes. ${NOTE}`);
  it.restart();
  assert.deepEqual(await it.poll(), []);
  it.hub.checks(7, { a: "SUCCESS", "secret name": "SUCCESS", b: "SUCCESS" });
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
});

test("after a failure, the pass waits for the required checks too", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: ["required"] });
  it.hub.checks(7, { a: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-fail"], "a failure waits for nothing");
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  it.hub.checks(7, { a: "SUCCESS", required: "SUCCESS" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-pass-after"]);
});

test("a pass that was told is not followed by a missing check, also when the key is added later", async () => {
  const it = await watching();
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
  it.hub.require("main", { rules: ["required"] });
  it.passWhenRequired = true;
  it.restart();
  it.hub.now += 60 * MINUTE;
  assert.deepEqual(await it.poll(), []);
});

test("while the requirements cannot be read, that is told after half an hour, and it is no pass", async () => {
  const it = await waiting();
  it.hub.branchError = "gh failed (1): gh: Resource not accessible (HTTP 403)";
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  assert.equal(it.fine, false);
  assert.deepEqual(await it.poll(), []);
  assert.equal(it.said.filter(line => line.includes("HTTP 403")).length, 1, "said once");
  it.hub.now += 30 * MINUTE;
  assert.deepEqual(await it.poll(), ["7 checks-unverified"]);
  assert.equal(it.ono.prompts[0].text,
    `${REPO}#7 at 1111111: what its base branch requires could not be read, so a required check may be missing. ` +
    `Those that reported have ended (1 passed, none failed). Mergeable: yes. ${NOTE}`);
  it.restart();
  assert.deepEqual(await it.poll(), [], "told once");
  it.hub.branchError = null;
  assert.deepEqual(await it.poll(), ["7 checks-pass"], "nothing is required after all");
});

test("a failed reading after half an hour does not use up the pass", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: ["required"] });
  it.hub.checks(7, { a: "SUCCESS" });
  await it.poll();
  it.hub.now += 30 * MINUTE;
  assert.deepEqual(await it.poll(), ["7 checks-missing"]);
  it.hub.branchError = "gh failed (1): no network";
  const doubtful = await it.poll();
  it.hub.branchError = null;
  assert.deepEqual(await it.poll(), [], "still missing, and told");
  it.hub.checks(7, { a: "SUCCESS", required: "SUCCESS" });
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
  assert.deepEqual(doubtful, ["7 checks-unverified"]);
});

test("a failed reading at the first look after half an hour does not use up the pass", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: ["required"] });
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.now += 30 * MINUTE;
  it.hub.branchError = "gh failed (1): no network";
  await it.poll();
  it.hub.branchError = null;
  assert.deepEqual(await it.poll(), ["7 checks-missing"]);
  it.hub.checks(7, { a: "SUCCESS", required: "SUCCESS" });
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
});

test("a failed reading at the baseline is trouble, and does not use up the pass", async () => {
  const it = setup({ passWhenRequired: true });
  it.hub.require("main", { rules: ["required"] });
  it.hub.open(7);
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.now += 60 * MINUTE;
  it.hub.branchError = "gh failed (1): no network";
  assert.deepEqual(await it.poll(), []);
  assert.equal(it.fine, false, "--once exits with 1");
  it.hub.branchError = null;
  await it.poll();
  it.hub.checks(7, { a: "SUCCESS", required: "SUCCESS" });
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
});

test("a baseline that can read what is required is fine", async () => {
  const it = setup({ passWhenRequired: true });
  it.hub.open(7);
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  assert.equal(it.fine, true);
});

test("the same trouble with the requirements is printed again after it was over", async () => {
  const it = await waiting();
  const printed = () => it.said.filter(line => line.includes("no network")).length;
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.branchError = "gh failed (1): no network";
  await it.poll();
  await it.poll();
  assert.equal(printed(), 1);
  it.hub.branchError = null;
  await it.poll();
  it.hub.push(7, 2);
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.branchError = "gh failed (1): no network";
  await it.poll();
  assert.equal(printed(), 2);
});

test("a pass that is held back after another failure is not held back without a word", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: ["required"] });
  const wait = async () => { it.hub.now += 30 * MINUTE; return kinds(await it.poll()); };
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await wait(), ["7 checks-missing"]);
  it.hub.checks(7, { a: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-fail"]);
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await wait(), ["7 checks-missing"], "the failure is not the last word");
  it.hub.checks(7, { b: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-fail"]);
  it.hub.branchError = "gh failed (1): HTTP 403";
  it.hub.checks(7, { b: "SUCCESS" });
  assert.deepEqual(await wait(), ["7 checks-unverified"]);
  assert.deepEqual(await wait(), []);
  it.hub.checks(7, { c: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-fail"]);
  it.hub.checks(7, { c: "SUCCESS" });
  assert.deepEqual(await wait(), ["7 checks-unverified"], "nor the doubt");
  it.hub.branchError = null;
  it.hub.checks(7, { b: "SUCCESS", required: "SUCCESS" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-pass-after"]);
});

test("without any check that passed there is no pass to hold back, so nothing is told, as without the key", async () => {
  for (const results of [{}, { a: "SKIPPED" }]) {
    const it = await waiting();
    it.hub.require("main", { rules: ["required"] });
    it.hub.checks(7, results);
    it.hub.now += 60 * MINUTE;
    assert.deepEqual(await it.poll(), []);
  }
});

test("one failed reading does not tell a pass early, and failures and merges do not wait for any", async () => {
  const it = await waiting();
  it.hub.require("main", { rules: ["required"] });
  it.hub.open(8);
  await it.poll();
  it.hub.branchError = "gh failed (1): no network";
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.checks(8, { a: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["8 checks-fail"]);
  it.hub.branchError = null;
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  assert.equal(it.fine, true);
  it.hub.change(7, { state: "MERGED" });
  assert.deepEqual(await it.poll(), ["7 merged"]);
});

test("an answer that does not have what is required is not taken for nothing required", async () => {
  const it = await waiting();
  const { gh } = it.hub;
  it.hub.gh = async args => args[1]?.includes("/branches/") && !args[1].includes("/rules/") ? '{"protected":true}' : gh(args);
  it.restart();
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  assert.match(it.said.join(), /protection must be an object/);
});

const MUTED = [
  ["merged", it => it.hub.change(7, { state: "MERGED" })],
  ["closed", it => it.hub.change(7, { state: "CLOSED" })],
  ["checks-pass", it => it.hub.checks(7, { a: "SUCCESS" })],
  ["checks-fail", it => it.hub.checks(7, { a: "FAILURE" })],
  ["conflicting", it => it.hub.change(7, { mergeable: "CONFLICTING" })],
  ["activity", it => it.hub.comment(7, "stranger")],
];
for (const [kind, happen] of MUTED) {
  test(`muted ${kind} is written down, so unmuting tells nothing old`, async () => {
    const it = await watching({ mute: [kind] });
    happen(it);
    assert.deepEqual(await it.poll(), []);
    assert.deepEqual([it.ono.prompts, it.log], [[], []]);
    it.mute = [];
    it.restart();
    assert.deepEqual(await it.poll(), []);
  });
}

test("muting passes leaves the pass after a failure, and the failure before it can be muted", async () => {
  const it = await watching({ mute: ["checks-fail", "checks-pass"] });
  it.hub.checks(7, { a: "FAILURE" });
  assert.deepEqual(await it.poll(), []);
  it.hub.checks(7, { a: "SUCCESS" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-pass-after"]);
});

test("muted pass after a failure and muted missing check are written down too", async () => {
  const it = await waiting({ mute: ["checks-pass-after", "checks-missing"] });
  it.hub.require("main", { rules: ["required"] });
  it.hub.checks(7, { a: "SUCCESS" });
  await it.poll();
  it.hub.now += 30 * MINUTE;
  assert.deepEqual(await it.poll(), []);
  it.hub.checks(7, { a: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["7 checks-fail"]);
  it.hub.checks(7, { a: "SUCCESS", required: "SUCCESS" });
  assert.deepEqual(await it.poll(), []);
  it.mute = [];
  it.restart();
  it.hub.now += 30 * MINUTE;
  assert.deepEqual(await it.poll(), []);
});

test("a muted doubt is written down too, and leaves the pass", async () => {
  const it = await waiting({ mute: ["checks-unverified"] });
  it.hub.branchError = "gh failed (1): HTTP 403";
  it.hub.checks(7, { a: "SUCCESS" });
  it.hub.now += 30 * MINUTE;
  assert.deepEqual(await it.poll(), []);
  it.mute = [];
  it.restart();
  assert.deepEqual(await it.poll(), []);
  it.hub.branchError = null;
  assert.deepEqual(await it.poll(), ["7 checks-pass"]);
});

test("muted news needs no orchestrator and no room in the hour, and the rest of that look is told", async () => {
  const it = await watching({ mute: ["merged"], maxWakesPerHour: 1 });
  it.hub.open(8);
  await it.poll();
  it.hub.change(7, { state: "MERGED" });
  it.hub.checks(8, { a: "FAILURE" });
  assert.deepEqual(kinds(await it.poll()), ["8 checks-fail"]);
  assert.deepEqual(it.log.map(({ event }) => event.replace(/-[0-9a-f]{8}$/, "")), ["checks-fail"]);
});
