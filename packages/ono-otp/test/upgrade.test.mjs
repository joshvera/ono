// State that was stored before a wake could tell several signals (RFD 0004).
import assert from "node:assert/strict";
import { test } from "node:test";
import { transition } from "ono-otp/transition";
import { upgrade } from "ono-otp/upgrade";
import { Account, completed } from "./helpers.mjs";

/** The attempt as it was: the mail of the signal itself, which only waits in the mailbox while it is in flight. */
function before(event = completed("one")) {
  const a = Account.team();
  a.tell(a.worker, event);
  const [{ source: { about: _about, ...source }, ...mail }] = a.state.mailbox;
  const old = { ...mail, source };
  const key = { message: old.message, session: a.orchestrator, attempt: "old" };
  const pending = { mail: old, key, startedAt: 1, turn: null, outcome: null, sequence: 0 };
  return { a, old, key, pending };
}

test("a state without attempts at signals is not touched", () => {
  const { state } = Account.team();
  assert.equal(upgrade(state), state);
});

test("an open attempt at a signal is a wake with that signal, asked again as it was", () => {
  const { a, old, key, pending } = before();
  a.state = upgrade({ ...a.state, mailbox: [old], inFlight: [pending] });
  a.ready(a.orchestrator);
  assert.deepEqual(a.delivery(), { key, text: old.text });
  a.answer(key, { type: "delivered" });
  assert.deepEqual([a.state.mailbox, a.state.inFlight], [[], []]);
});

for (const action of ["read", "resend", "release"]) {
  test(`an unresolved signal still waits for its person: ${action}`, () => {
    const { a, old, key, pending } = before();
    a.state = upgrade({ ...a.state, mailbox: [], unresolved: [pending] });
    a.ready(a.orchestrator);
    assert.deepEqual(a.sent("deliver"), []);
    a.must({ type: "settle", settle: { ...key, action } });
    if (action === "read") {
      assert.deepEqual([a.state.mailbox, a.state.unresolved, a.state.past], [[], [], []]);
      return;
    }
    a.ready(a.orchestrator);
    const next = a.delivery();
    assert.equal(next.text, old.text);
    assert.equal(next.key.message === key.message, action === "resend");
  });
}

test("a block that ended before the change is not put back, and its person still decides", () => {
  const { a, key, pending } = before({ type: "blocked", on: "permission", record: null });
  a.state = { ...a.state, mailbox: [] };
  a.tell(a.worker, { type: "unblocked", record: null });
  a.state = upgrade({ ...a.state, unresolved: [pending] });
  assert.deepEqual(a.state.mailbox, []);
  a.must({ type: "settle", settle: { ...key, action: "read" } });
  assert.deepEqual(a.state.unresolved, []);
});

test("a late prompt settles a signal that was unresolved before the change", () => {
  const { a, key, pending } = before();
  const state = upgrade({ ...a.state, mailbox: [], unresolved: [pending] });
  const { value } = transition(state, { type: "taken", key }, { now: 5_000, inputId: "late", mailboxLimit: 50 });
  assert.deepEqual([value.state.mailbox, value.state.unresolved], [[], []]);
});
