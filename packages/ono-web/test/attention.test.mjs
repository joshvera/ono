// What needs a person, and from when on.
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  candidates, coordination, countAttention, groupSessions, hasStopFailed, isStuck, needsCoordinator, observe, settlingMs, shownProjects,
} from "../src/attention.ts";
import { project, session, stop, submitted, view } from "./support/views.mjs";

const SEEN_AT = 1_000_000;

test("a submitted tab is normal for a minute after it was first seen, then stuck", () => {
  const tab = submitted("a");
  const seen = observe(new Map(), view({ uncleared: [tab] }), SEEN_AT);
  assert.equal(settlingMs(tab, seen, SEEN_AT), 60_000);
  assert.equal(isStuck(tab, seen, SEEN_AT + 59_999), false);
  assert.equal(isStuck(tab, seen, SEEN_AT + 60_000), true);
});

test("later views keep the time of the same attempt; a new attempt starts again", () => {
  const first = observe(new Map(), view({ uncleared: [submitted("a")] }), SEEN_AT);
  const second = observe(first, view({ uncleared: [submitted("a")] }), SEEN_AT + 50_000);
  assert.equal(isStuck(submitted("a"), second, SEEN_AT + 60_000), true);
  const third = observe(second, view({ uncleared: [submitted("b")] }), SEEN_AT + 60_000);
  assert.equal(isStuck(submitted("b"), third, SEEN_AT + 60_001), false);
  assert.equal(third.size, 1, "what is gone is forgotten");
});

test("a clock that was set back never makes the wait longer than a minute", () => {
  const seen = observe(new Map(), view({ uncleared: [submitted("a")] }), SEEN_AT);
  assert.equal(settlingMs(submitted("a"), seen, SEEN_AT - 500_000), 60_000);
});

test("held and dirty tabs need a person at once, but not one that also just took a prompt", () => {
  const held = { ...submitted("a"), states: ["held"], clear: { session: "s", hold: "h" } };
  const dirty = { ...submitted("a"), states: ["dirty"] };
  const both = { ...submitted("a"), states: ["submitted", "held"], clear: { session: "s", attempt: "a", hold: "h" } };
  const seen = observe(new Map(), view({ uncleared: [both] }), SEEN_AT);
  assert.deepEqual([held, dirty, both].map(tab => settlingMs(tab, seen, SEEN_AT)), [0, 0, 60_000]);
  assert.equal(isStuck(held, seen, SEEN_AT), false, "stuck is only said of submitted tabs");
});

test("a stop has failed at once if nothing was pressed, otherwise after ten seconds of this viewer's clock", () => {
  const seen = observe(new Map(), view({ stops: [stop()] }), SEEN_AT);
  for (const result of ["lost", "blocked", "unavailable"]) assert.equal(hasStopFailed(stop({ result }), seen, SEEN_AT), true, result);
  for (const result of ["sent", "uncertain", null]) {
    assert.equal(hasStopFailed(stop({ result }), seen, SEEN_AT + 9_999), false, String(result));
    assert.equal(hasStopFailed(stop({ result }), seen, SEEN_AT + 10_000), true, String(result));
  }
  assert.equal(hasStopFailed(stop({ result: "already_over" }), seen, SEEN_AT + 99_999), false);
});

test("a project is vacant without a coordinator, and one whose coordinator is not running needs a person too", () => {
  const boss = session("boss", { role: "coordinator" });
  const shown = view({ sessions: [boss, session("dead", { ended: { reason: "crashed", stranded: false } })] });
  const kinds = [null, "boss", "dead", "missing"].map(coordinator => coordination(project("p", { coordinator }), shown).type);
  assert.deepEqual(kinds, ["vacant", "live", "gone", "gone"]);
  assert.equal(needsCoordinator(project("p", { archived: true }), shown), false, "nobody has to staff an archived project");
});

test("only open members can be promoted", () => {
  const sessions = [
    session("boss"), session("open"), session("ended", { ended: { reason: "normal", stranded: false } }),
    session("other", { projectId: "q" }), session("loose", { projectId: null }),
  ];
  assert.deepEqual(candidates(project("p", { coordinator: "boss" }), view({ sessions })).map(({ id }) => id), ["open"]);
});

test("sessions are grouped by project: pinned, by name, archived, none; coordinator first, ended last, newest first", () => {
  const shown = view({
    projects: [project("b"), project("a"), project("z", { pinned: true }), project("old", { archived: true }), project("empty")],
    sessions: [
      session("a1", { projectId: "a", createdAt: 1 }), session("a2", { projectId: "a", createdAt: 2 }),
      session("a3", { projectId: "a", createdAt: 9, ended: { reason: "normal", stranded: false } }),
      session("a0", { projectId: "a", createdAt: 0, role: "coordinator" }),
      session("b1", { projectId: "b" }), session("z1", { projectId: "z" }), session("o1", { projectId: "old" }),
      session("l1", { projectId: null }), session("u1", { projectId: "unknown" }),
    ],
  });
  assert.deepEqual(groupSessions(shown).map(({ id, sessions }) => [id, ...sessions.map(({ id }) => id)]), [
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
  const seen = observe(new Map(), shown, SEEN_AT);
  assert.deepEqual(countAttention(shown, seen, SEEN_AT), { projects: 1, sessions: 0, deliveries: 2, tabs: 1, inbox: 2 });
  assert.equal(countAttention(shown, seen, SEEN_AT + 60_000).tabs, 3);
});
