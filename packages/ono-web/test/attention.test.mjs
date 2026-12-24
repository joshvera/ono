// What needs a person, and from when on.
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  candidates, orchestration, countAttention, groupSessions, hasStopFailed, isOverdue, isStuck, needsOrchestrator, observe, settlingMs, shownProjects,
} from "../src/attention.ts";
import { project, session, stop, submitted, view, wait } from "./support/views.mjs";

const SEEN_AT = 1_000_000;
/** Some milliseconds after the first sighting, with the time of day corrected by any amount. */
const after = (ms, corrected = 0) => ({ tick: SEEN_AT + ms, wall: 5_000_000 + ms + corrected });

test("a submitted tab is normal for a minute after it was first seen, then stuck", () => {
  const tab = submitted("a");
  const seen = observe(new Map(), view({ uncleared: [tab] }), after(0));
  assert.equal(settlingMs(tab, seen, after(0)), 60_000);
  assert.equal(isStuck(tab, seen, after(59_999)), false);
  assert.equal(isStuck(tab, seen, after(60_000)), true);
});

test("later views keep the time of the same attempt; a new attempt starts again", () => {
  const first = observe(new Map(), view({ uncleared: [submitted("a")] }), after(0));
  const second = observe(first, view({ uncleared: [submitted("a")] }), after(50_000));
  assert.equal(isStuck(submitted("a"), second, after(60_000)), true);
  const third = observe(second, view({ uncleared: [submitted("b")] }), after(60_000));
  assert.equal(isStuck(submitted("b"), third, after(60_001)), false);
  assert.equal(third.size, 1, "what is gone is forgotten");
});

test("the minute is sixty seconds of elapsed time, however the time of day is corrected", () => {
  const seen = observe(new Map(), view({ uncleared: [submitted("a")] }), after(0));
  for (const corrected of [60_000, -500_000]) {
    assert.equal(settlingMs(submitted("a"), seen, after(1_000, corrected)), 59_000);
    assert.equal(isStuck(submitted("a"), seen, after(59_999, corrected)), false, `${corrected} at 59,999 ms`);
    assert.equal(isStuck(submitted("a"), seen, after(60_000, corrected)), true, `${corrected} at 60,000 ms`);
  }
});

test("held and dirty tabs need a person at once, but not one that also just took a prompt", () => {
  const held = { ...submitted("a"), states: ["held"], clear: { session: "s", hold: "h" } };
  const dirty = { ...submitted("a"), states: ["dirty"] };
  const both = { ...submitted("a"), states: ["submitted", "held"], clear: { session: "s", attempt: "a", hold: "h" } };
  const seen = observe(new Map(), view({ uncleared: [both] }), after(0));
  assert.deepEqual([held, dirty, both].map(tab => settlingMs(tab, seen, after(0))), [0, 0, 60_000]);
  assert.equal(isStuck(held, seen, after(0)), false, "stuck is only said of submitted tabs");
});

test("mail that waits for a tab is normal for a minute, and a new wait starts again", () => {
  const since = after(0).wall;
  const seen = observe(new Map(), view({ waits: [wait({ since })] }), after(0));
  assert.equal(isOverdue(wait({ since }), seen, after(59_999)), false);
  assert.equal(isOverdue(wait({ since }), seen, after(60_000)), true);
  const next = wait({ since: after(60_000).wall });
  const later = observe(seen, view({ waits: [next] }), after(60_000));
  assert.equal(isOverdue(next, later, after(60_001)), false);
  const shown = view({ waits: [wait({ since })] });
  assert.deepEqual([0, 60_000].map(ms => countAttention(shown, seen, after(ms)).tabs), [0, 1]);
});

test("mail that has waited for over a minute is overdue as soon as the page is opened", () => {
  const { wall } = after(0);
  for (const [age, expected] of [[600_000, true], [60_000, true], [59_999, false]]) {
    const shown = view({ waits: [wait({ since: wall - age })] });
    const seen = observe(new Map(), shown, after(0));
    assert.equal(isOverdue(shown.waits[0], seen, after(0)), expected, `${age} ms`);
    assert.equal(countAttention(shown, seen, after(0)).tabs, expected ? 1 : 0);
  }
});

test("a clock behind the worker's hides overdue mail for no longer than a minute", () => {
  const ahead = wait({ since: after(0).wall + 3_600_000 });
  const seen = observe(new Map(), view({ waits: [ahead] }), after(0));
  assert.equal(isOverdue(ahead, seen, after(59_999)), false);
  assert.equal(isOverdue(ahead, seen, after(60_000)), true);
});

test("a stop has failed at once if nothing was pressed, otherwise after ten seconds of this viewer's clock", () => {
  const seen = observe(new Map(), view({ stops: [stop()] }), after(0));
  for (const result of ["lost", "blocked", "unavailable"]) assert.equal(hasStopFailed(stop({ result }), seen, after(0)), true, result);
  for (const result of ["sent", "uncertain", null]) {
    assert.equal(hasStopFailed(stop({ result }), seen, after(9_999)), false, String(result));
    assert.equal(hasStopFailed(stop({ result }), seen, after(10_000)), true, String(result));
  }
  assert.equal(hasStopFailed(stop({ result: "already_over" }), seen, after(99_999)), false);
});

test("a project is vacant without an orchestrator, and one whose orchestrator is not running needs a person too", () => {
  const boss = session("boss", { role: "orchestrator" });
  const shown = view({ sessions: [boss, session("dead", { ended: { reason: "crashed", stranded: false } })] });
  const kinds = [null, "boss", "dead", "missing"].map(orchestrator => orchestration(project("p", { orchestrator }), shown).type);
  assert.deepEqual(kinds, ["vacant", "live", "gone", "gone"]);
  assert.equal(needsOrchestrator(project("p", { archived: true }), shown), false, "nobody has to staff an archived project");
});

test("only open members can be promoted", () => {
  const sessions = [
    session("boss"), session("open"), session("ended", { ended: { reason: "normal", stranded: false } }),
    session("other", { projectId: "q" }), session("loose", { projectId: null }),
  ];
  assert.deepEqual(candidates(project("p", { orchestrator: "boss" }), view({ sessions })).map(({ id }) => id), ["open"]);
});

test("sessions are grouped by project: pinned, by name, archived, none; orchestrator first, ended last, newest first", () => {
  const shown = view({
    projects: [project("b"), project("a"), project("z", { pinned: true }), project("old", { archived: true }), project("empty")],
    sessions: [
      session("a1", { projectId: "a", createdAt: 1 }), session("a2", { projectId: "a", createdAt: 2 }),
      session("a3", { projectId: "a", createdAt: 9, ended: { reason: "normal", stranded: false } }),
      session("a0", { projectId: "a", createdAt: 0, role: "orchestrator" }),
      session("b1", { projectId: "b" }), session("z1", { projectId: "z" }), session("o1", { projectId: "old" }),
      session("l1", { projectId: null }), session("u1", { projectId: "unknown" }),
    ],
  });
  assert.deepEqual(groupSessions(shown).map(({ project, sessions }) => [project?.id ?? "", ...sessions.map(({ id }) => id)]), [
    ["z", "z1"], ["a", "a0", "a2", "a1", "a3"], ["b", "b1"], ["old", "o1"], ["", "l1", "u1"],
  ]);
  assert.deepEqual(shownProjects(shown).map(({ id }) => id), ["z", "a", "b", "empty"]);
  assert.deepEqual(groupSessions(shown, "B1 idle").flatMap(({ sessions }) => sessions.map(({ id }) => id)), ["b1"]);
  assert.deepEqual(groupSessions(shown, "nothing"), []);
});

test("the counts leave out what is still normal or already on its way", () => {
  const shown = view({
    projects: [project("p")], unresolved: [{}, {}], approvals: [{}], questions: [{}],
    uncleared: [submitted("a"), { ...submitted("b"), states: ["dirty"] }, { ...submitted("c"), states: ["dirty"], clearing: true }],
    stops: [stop()],
  });
  const seen = observe(new Map(), shown, after(0));
  assert.deepEqual(countAttention(shown, seen, after(0)), { projects: 1, sessions: 0, deliveries: 2, tabs: 1, inbox: 2 });
  assert.equal(countAttention(shown, seen, after(60_000)).tabs, 3);
});

test("tabs group by placement within a project, using its default only for missing placements", () => {
  const shown = view({
    projects: [project("p", { placement: { group: "main" } })],
    sessions: [
      session("boss", { role: "orchestrator" }),
      session("same", { placement: { group: "main" } }),
      session("other", { placement: { group: "side" } }),
      session("split", { placement: { splitWith: "side" } }),
      session("loose", { projectId: null, placement: { group: "side" } }),
    ],
  });
  assert.deepEqual(groupSessions(shown).map(({ placement, sessions }) => [placement, ...sessions.map(s => s.id)]), [
    [{ group: "main" }, "boss", "same"], [{ group: "side" }, "other"],
    [{ splitWith: "side" }, "split"], [{ group: "side" }, "loose"],
  ]);
});
