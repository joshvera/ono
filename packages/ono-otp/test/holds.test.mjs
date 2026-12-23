import assert from "node:assert/strict";
import test from "node:test";
import { replaceHostHolds } from "../src/holds.ts";

const local = { state: "held", key: { session: "s", hold: "old" } };
const other = { state: "submitted", key: { session: "t", attempt: "a" } };
const sessions = new Map([["s", { host: "h" }], ["t", { host: "elsewhere" }]]);
const state = { sessions, uncleared: [local, other] };
const empty = { type: "tab_holds", host: "h", holds: [] };

test("an empty reconnect clears only the reporting host", () => {
  assert.deepEqual(replaceHostHolds(state, empty), [other]);
});

test("a snapshot cannot claim a session missing from the directory", () => {
  const unknown = { state: "held", key: { session: "unknown", hold: "end" } };
  assert.deepEqual(replaceHostHolds(state, { ...empty, holds: [unknown] }), [other]);
});

test("replaying a snapshot replaces stale keys without accumulating duplicates", () => {
  const held = { state: "held", key: { session: "s", hold: "new" } };
  const dirty = { state: "dirty", key: { session: "s", attempt: "b" } };
  const snapshot = { ...empty, holds: [held, dirty, other] };
  const uncleared = replaceHostHolds(state, snapshot);
  assert.deepEqual(uncleared, [other, held, dirty]);
  assert.deepEqual(replaceHostHolds({ sessions, uncleared }, snapshot), uncleared);
});
