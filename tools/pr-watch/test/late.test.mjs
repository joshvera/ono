// A message whose answer is lost, or that never comes, and what changes before pr-watch knows that ono-worker has it.
import assert from "node:assert/strict";
import { test } from "node:test";
import { connect } from "../src/ono.ts";
import { REPO } from "./support/hub.mjs";
import { Desk } from "./support/runs.mjs";
import { setup } from "./support/watch.mjs";

const BUNDLE = "pr-watch:bundle:";
const OTHER = "example/other";

/** Past its baseline: a green default branch, two open pull requests, and a host-watch that beats. */
async function start(options) {
  const desk = new Desk();
  desk.holder = "mac:boss";
  desk.live.add(desk.holder);
  const it = setup({
    ono: connect(new URL("https://worker.test/mcp"), "token", desk.post), defaultBranch: true, hostWatch: { projectId: "p1", heartbeat: "/beat" }, ...options,
  });
  it.hub.land(1);
  it.hub.commitChecks(1, { a: "SUCCESS" });
  it.hub.open(7);
  it.hub.open(8);
  beats(it);
  await it.poll();
  assert.deepEqual(desk.prompts, []);
  return Object.assign(it, { desk });
}

/** From now on it runs, and nothing is said about it for a day. */
const beats = it => { it.beat = Math.floor(it.hub.now / 1_000) + 86_400; };
/** It last ran just now. */
const stops = it => { it.beat = Math.floor(it.hub.now / 1_000); };
const mutes = (...kinds) => it => { it.mute = kinds; it.restart(); };
const checks = (number, results) => ({ hub }) => hub.checks(number, results);
const change = (number, fields) => ({ hub }) => hub.change(number, fields);
const push = (number, digit) => ({ hub }) => hub.push(number, digit);
const comment = login => ({ hub }) => hub.comment(7, login);
const uncomment = ({ hub }) => hub.uncomment(7);
/** News that has nothing to do with the rest. */
const other = checks(8, { a: "FAILURE" });

/** What agents got, one short line for each notice, in the order in which they got it. */
const heard = ({ prompts }) => prompts.flatMap(({ text }) =>
  [...text.matchAll(/(?:#\d|default branch) at \d{7}: [\da-z ]+|host-watch has [a-z ]+/g)].map(([line]) => line.trim()));
/**
 * By what it is about, in the order in which it came. In which message a notice comes depends on when the answers do. Its place among those
 * about the same thing must not: a failure that is heard after the pass that followed it leaves the wrong last word.
 */
const bySubject = lines => Object.groupBy(lines, line => line.startsWith("host-watch") ? "host-watch" : line.slice(0, line.indexOf(" at ")));

const OTHERS = "#8 at 1111111: checks failed";
const FAILED = "#7 at 1111111: checks failed";
const PASSED = "#7 at 1111111: checks passed";
/**
 * Each step is what changes, and how often pr-watch then looks. After `lost`, a message goes wrong in the way of the run until the next step:
 * its answer does not come back, or it does not come at all. `told` is what the orchestrator gets, in that order for each thing, whatever the way.
 */
const lost = (...changes) => ({ changes, isLost: true, looks: 1 });
const soon = (...changes) => ({ changes, isLost: false, looks: 1 });
const then = (...changes) => ({ changes, isLost: false, looks: 3 });
const STORIES = {
  "a conflict is told for the next head too": {
    steps: [lost(change(7, { mergeable: "CONFLICTING" })), soon(push(7, 2), change(7, { mergeable: "MERGEABLE" }), other), then(change(7, { mergeable: "CONFLICTING" }))],
    told: ["#7 at 1111111: conflicts with its base branch", OTHERS, "#7 at 2222222: conflicts with its base branch"],
  },
  "a conflict that went away and came back on the same head is told once": {
    steps: [lost(change(7, { mergeable: "CONFLICTING" })), soon(change(7, { mergeable: "MERGEABLE" }), other), then(change(7, { mergeable: "CONFLICTING" }))],
    told: ["#7 at 1111111: conflicts with its base branch", OTHERS],
  },
  "a pull request that was closed, reopened and pushed to is told when it is closed again": {
    steps: [lost(change(7, { state: "CLOSED" })), soon(change(7, { state: "OPEN" }), push(7, 2), other), then(change(7, { state: "CLOSED" }))],
    told: ["#7 at 1111111: closed without a merge", OTHERS, "#7 at 2222222: closed without a merge"],
  },
  "a reopened pull request that is merged is told": {
    steps: [lost(change(7, { state: "CLOSED" })), soon(change(7, { state: "OPEN" }), other), then(change(7, { state: "MERGED" }))],
    told: ["#7 at 1111111: closed without a merge", OTHERS, "#7 at 1111111: merged"],
  },
  "a muted failure after a reopening is remembered, so that the pass after it is told": {
    options: { mute: ["checks-fail", "checks-pass"] },
    steps: [
      lost(change(7, { state: "CLOSED" })),
      soon(change(7, { state: "OPEN" }), push(7, 2), checks(7, { a: "FAILURE" }), change(8, { mergeable: "CONFLICTING" })),
      then(checks(7, { a: "SUCCESS" })),
    ],
    told: ["#7 at 1111111: closed without a merge", "#8 at 1111111: conflicts with its base branch", "#7 at 2222222: checks passed"],
  },
  "a comment that takes the place of a deleted one is told": {
    steps: [lost(comment("joshvera")), soon(uncomment, other), then(comment("stranger"))],
    told: ["#7 at 1111111: 1 new comment or review from trusted actors", OTHERS, "#7 at 1111111: 1 new comment or review from outsiders"],
  },
  "also if it came before anybody knew what was told": {
    steps: [lost(comment("joshvera"), comment("joshvera")), lost(uncomment), then(comment("stranger"))],
    told: ["#7 at 1111111: 2 new comments or reviews from trusted actors", "#7 at 1111111: 1 new comment or review from outsiders"],
  },
  "also if it can only be told in the same words": {
    steps: [lost(comment("joshvera")), lost(uncomment), then(comment("joshvera"))],
    told: ["#7 at 1111111: 1 new comment or review from trusted actors", "#7 at 1111111: 1 new comment or review from trusted actors"],
  },
  "a comment that was muted meanwhile stays muted": {
    steps: [lost(comment("joshvera")), soon(mutes("activity"), comment("joshvera"), other), then(mutes())],
    told: ["#7 at 1111111: 1 new comment or review from trusted actors", OTHERS],
  },
  "a pass that was muted after another failure stays muted": {
    steps: [
      lost(checks(7, { a: "FAILURE" })), lost(mutes("checks-fail", "checks-pass-after"), checks(7, { b: "FAILURE" })),
      lost(checks(7, { b: "SUCCESS" }), change(8, { mergeable: "CONFLICTING" })), then(mutes()),
    ],
    told: [FAILED, "#8 at 1111111: conflicts with its base branch"],
  },
  "a failure of the next head is told, and one of the same head once": {
    steps: [lost(checks(7, { a: "FAILURE" })), lost(checks(8, { a: "FAILURE" })), then(push(7, 2), checks(7, { a: "FAILURE" }))],
    told: [FAILED, OTHERS, "#7 at 2222222: checks failed"],
  },
  "that checks pass again is told, though nothing else is news": {
    steps: [then(checks(7, { a: "SUCCESS" })), lost(checks(7, { a: "FAILURE" })), then(checks(7, { a: "SUCCESS" }))],
    told: [PASSED, FAILED, PASSED],
  },
  "that checks pass after a failure is told, though a pass alone is muted": {
    options: { mute: ["checks-pass"] },
    steps: [lost(checks(7, { a: "FAILURE" })), then(checks(7, { a: "SUCCESS" }))],
    told: [FAILED, PASSED],
  },
  // The failure is heard late or not at all, and the checks have passed by the next look. Whoever then hears of the failure has to hear after
  // it that they pass: the last word is what counts.
  "that checks pass is the last word, though they failed once more before anybody could be told": {
    steps: [
      then(checks(7, { a: "SUCCESS" })), lost(checks(7, { a: "FAILURE" })), soon(checks(7, { a: "SUCCESS" })), soon(checks(7, { a: "FAILURE" })),
      then(checks(7, { a: "SUCCESS" })),
    ],
    told: [PASSED, FAILED, PASSED],
  },
  "also where only a pass after a failure is news": {
    options: { mute: ["checks-pass"] },
    steps: [lost(checks(7, { a: "FAILURE" })), soon(checks(7, { a: "SUCCESS" })), soon(checks(7, { a: "FAILURE" })), then(checks(7, { a: "SUCCESS" }))],
    told: [FAILED, PASSED],
  },
  "a host-watch that ran again and then lost its file is told": {
    steps: [{ ...lost(stops), looks: 8 }, soon(beats, other), { ...then(it => { it.beat = null; }), looks: 9 }],
    told: ["host-watch has given no sign of life for", OTHERS, "host-watch has no heartbeat file"],
  },
  "a second silence is told, though in the same words": {
    steps: [{ ...lost(stops), looks: 7 }, then(beats), { ...then(stops), looks: 9 }],
    told: ["host-watch has given no sign of life for", "host-watch has given no sign of life for"],
  },
  "a host-watch that did not run again is told once, also if its file is removed": {
    steps: [{ ...lost(stops), looks: 8 }, { ...then(it => { it.beat = null; }, other), looks: 9 }],
    told: ["host-watch has given no sign of life for", OTHERS],
  },
  "a broken commit of the default branch is told once": {
    steps: [lost(({ hub }) => { hub.land(2); hub.commitChecks(2, { a: "FAILURE" }); }), then(({ hub }) => { hub.land(3); hub.commitChecks(3, { a: "FAILURE" }); })],
    told: ["default branch at 2222222: checks failed", "default branch at 3333333: checks failed"],
  },
};
/** What goes wrong with a message after `lost`: the field of the desk that makes it so. */
const WAYS = { "with the answers": null, "without the answers": "loses", "without the messages": "drops" };

/** Without `wakes`: when a message counts is another matter. */
const settled = it => {
  const { repos, told, silence, missingSince, sending } = JSON.parse(it.saved);
  return { repos, told, silence, missingSince, sending };
};

for (const [name, { options, steps, told }] of Object.entries(STORIES)) {
  test(`whatever becomes of a message: ${name}`, async () => {
    const ends = [];
    for (const [way, fault] of Object.entries(WAYS)) {
      const it = await start(options);
      for (const { changes, isLost, looks } of steps) {
        for (const apply of changes) apply(it);
        Object.assign(it.desk, { loses: null, drops: null }, isLost && fault !== null ? { [fault]: BUNDLE } : {});
        for (let look = 0; look < looks; look++) await it.poll();
      }
      assert.deepEqual(bySubject(heard(it.desk)), bySubject(told), way);
      ends.push(settled(it));
    }
    for (const end of ends.slice(1)) assert.deepEqual(end, ends[0], "and what is written down is the same");
    assert.deepEqual(ends[0].sending, {});
  });
}

test("the next orchestrator gets what the last one may not have got, and then how things are by then", async () => {
  const it = await start();
  checks(7, { a: "SUCCESS" })(it);
  await it.poll();
  it.desk.loses = BUNDLE;
  checks(7, { a: "FAILURE" })(it);
  await it.poll();
  Object.assign(it.desk, { loses: null, holder: "mac:next" });
  it.desk.live.add("mac:next");
  checks(7, { a: "SUCCESS" })(it);
  for (let look = 0; look < 3; look++) await it.poll();
  assert.deepEqual(JSON.parse(it.saved).sending, {}, "nothing stays open for the one that is gone");
  let calls = 0;
  it.desk.before = () => { calls += 1; };
  await it.poll();
  assert.equal(calls, 0, "with nothing owed and nothing pending, ono-worker is not asked");
  assert.equal(it.fine, true);
  assert.deepEqual(it.desk.prompts.map(({ agentId, text }) => `${agentId} ${text.match(/checks [a-z]+/)}`), [
    "mac:boss checks passed", "mac:boss checks failed", "mac:next checks failed", "mac:next checks passed",
  ]);
  assert.equal(new Set(it.desk.prompts.slice(1, 3).map(({ requestId, text }) => `${requestId} ${text}`)).size, 1, "as it was, under its ID");
});

test("a repository that now belongs to another project keeps what that one was told", async () => {
  const it = await start({ others: { [OTHER]: "p1" } });
  it.desk.loses = BUNDLE;
  change(7, { mergeable: "CONFLICTING" })(it);
  await it.poll();
  // From here on only the first project hears no answer.
  it.desk.loses = it.desk.prompts[0].requestId;
  it.projectId = "p2";
  it.restart();
  push(7, 2)(it);
  checks(7, { a: "FAILURE" })(it);
  await it.poll();
  it.desk.loses = null;
  for (let look = 0; look < 3; look++) await it.poll();
  const told = it.desk.prompts.flatMap(({ text }) => text.split("\n")).filter(line => line.includes(`${REPO}#7 at 2222222: checks failed`));
  assert.equal(told.length, 1);
  assert.deepEqual(JSON.parse(it.saved).sending, {});
});

test("a project that the configuration no longer has still gets the message that is owed to it", async () => {
  const it = await start({ hostWatch: null });
  it.desk.drops = BUNDLE;
  checks(7, { a: "FAILURE" })(it);
  await it.poll();
  it.desk.drops = null;
  it.projectId = "p2";
  it.restart();
  await it.poll();
  assert.deepEqual(heard(it.desk), [FAILED]);
  assert.deepEqual(it.log.map(({ projectId, result }) => `${projectId} ${result}`), ["p1 failed", "p1 delivered"]);
  assert.deepEqual(JSON.parse(it.saved).sending, {});
});

test("a message that ono-worker refuses for certain is taken back, and the next one says how things are by then", async () => {
  const it = await start();
  const announced = () => JSON.parse(it.saved).repos[REPO].prs[7].announced;
  // It says that the agent has ended, and that the same call will never be taken.
  it.desk.live.delete("mac:boss");
  checks(7, { a: "FAILURE" })(it);
  await it.poll();
  assert.equal(it.fine, false);
  assert.deepEqual([announced(), JSON.parse(it.saved).sending], [[], {}]);
  it.desk.live.add("mac:boss");
  push(7, 2)(it);
  checks(7, { a: "SUCCESS" })(it);
  for (let look = 0; look < 3; look++) await it.poll();
  assert.deepEqual(heard(it.desk), ["#7 at 2222222: checks passed"]);
  assert.deepEqual(announced(), ["checks-pass"]);
});

test("a message that was owed before is not taken back when it is refused: too much has happened since", async () => {
  const it = await start();
  it.desk.drops = BUNDLE;
  change(7, { mergeable: "CONFLICTING" })(it);
  await it.poll();
  const owed = JSON.parse(it.saved).sending.p1;
  Object.assign(it.desk, { drops: null });
  it.desk.live.delete("mac:boss");
  push(7, 2)(it);
  await it.poll();
  assert.deepEqual(JSON.parse(it.saved).sending.p1, owed);
  it.desk.live.add("mac:boss");
  change(7, { mergeable: "MERGEABLE" })(it);
  await it.poll();
  change(7, { mergeable: "CONFLICTING" })(it);
  for (let look = 0; look < 3; look++) await it.poll();
  assert.deepEqual(heard(it.desk), ["#7 at 1111111: conflicts with its base branch", "#7 at 2222222: conflicts with its base branch"]);
});
