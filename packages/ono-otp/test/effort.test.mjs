// Model and effort as they were asked for: kept with the session, and passed again on a wake.
import assert from "node:assert/strict";
import { test } from "node:test";
import { withDigest } from "ono-otp/request";
import { Account } from "./helpers.mjs";

const connect = (account, features) => account.must({ type: "connection", host: { id: "h", online: true, ...(features && { features }) } });
function online() {
  const account = new Account();
  connect(account, ["effort"]);
  return account;
}
const plan = { idempotencyKey: "k", harness: "claude", workspace: "file://h/w" };
const requestOf = account => {
  const [{ session, command }] = account.sent("host_command");
  return { session, args: command.args, requested: account.state.sessions.get(session).requested };
};
/** Opens an agent, ends it and wakes it. */
function woken(fields) {
  const account = online();
  assert.ok(account.run("agents_create", { ...plan, ...fields }));
  const { session } = requestOf(account);
  account.end(session);
  assert.ok(account.run("agents_wake", { agentId: session }));
  return { old: session, account, ...requestOf(account) };
}

for (const harness of ["claude", "agy", "pi", "codex"]) {
  test(`a wake of ${harness} asks for the same model and effort again, and so does a wake of that one`, () => {
    for (const requested of [{ model: "m", effort: "high" }, { model: "m", effort: null }, { model: null, effort: null }]) {
      const given = Object.fromEntries(Object.entries(requested).filter(([, value]) => value !== null));
      const { old, account, ...first } = woken({ harness, ...given });
      assert.deepEqual(first.args, { agentId: old, ...requested });
      assert.deepEqual(first.requested, requested);
      account.end(first.session);
      account.run("agents_wake", { agentId: first.session });
      assert.deepEqual(requestOf(account).requested, requested);
    }
  });
}

for (const harness of ["claude", "agy", "pi", "codex"]) {
  test(`a wake of ${harness} keeps an effort without a model`, () => {
    const { args, old, requested } = woken({ harness, effort: "low" });
    assert.deepEqual(args, { agentId: old, model: null, effort: "low" });
    assert.deepEqual(requested, { model: null, effort: "low" });
  });
}

test("Codex takes a lone effort for an old conversation too, and onod finds its model", () => {
  const { account, session } = woken({ harness: "codex" });
  account.end(session);
  const resume = { ...plan, idempotencyKey: "again", harness: "codex", sessionId: session };
  assert.ok(account.run("agents_create", { ...resume, effort: "high" }));
  assert.deepEqual(requestOf(account).requested, { model: null, effort: "high" });
});

test("a host that never said it knows effort opens nothing with one", () => {
  const { account, old, session } = woken({ effort: "max" });
  account.end(session);
  connect(account);
  const before = account.state;
  for (const [name, args] of [
    ["agents_create", { ...plan, idempotencyKey: "new", effort: "low" }], ["agents_wake", { agentId: session }],
  ]) {
    assert.equal(account.run(name, args), false);
    assert.equal(account.refused, "unsupported");
  }
  assert.equal(account.state, before);
  assert.ok(account.run("agents_create", { ...plan, idempotencyKey: "plain", model: "m" }));
  // A repeat opens nothing, so it still finds its session.
  assert.ok(account.run("agents_create", { ...plan, effort: "max" }));
  assert.deepEqual([account.response.session.id, account.response.created], [old, false]);
});

test("an onod from before there was an effort is given no wake with a model, but a create with one", () => {
  const { account, session } = woken({ model: "m" });
  account.end(session);
  connect(account);
  assert.equal(account.run("agents_wake", { agentId: session }), false);
  assert.equal(account.refused, "unsupported");
  assert.ok(account.run("agents_create", { ...plan, idempotencyKey: "model", model: "m" }));
  assert.ok(account.run("agents_create", { ...plan, idempotencyKey: "plain" }));
  const plain = requestOf(account).session;
  account.end(plain);
  assert.ok(account.run("agents_wake", { agentId: plain }));
});

for (const requested of [{ effort: "high" }, { model: "m" }, { model: "m", effort: "high" }]) {
  test(`an unanswered open with ${Object.keys(requested)} waits for an onod that understands it`, () => {
    for (const isWake of [false, true]) {
      const account = online();
      account.run("agents_create", { ...plan, ...requested });
      if (isWake) {
        const { session } = requestOf(account);
        const [{ request }] = account.sent("host_command");
        account.must({ type: "host_result", request, session, result: { type: "ok" } });
        account.end(session);
        account.run("agents_wake", { agentId: session });
      }
      const [first] = account.sent("host_command");
      account.offline();
      connect(account);
      // Every onod knows a create with a model.
      const isKnown = !isWake && requested.effort === undefined;
      assert.deepEqual(account.sent("host_command"), isKnown ? [first] : []);
      assert.ok(account.state.pendingHostCommands.has(first.request));
      account.offline();
      connect(account, ["effort"]);
      assert.deepEqual(account.sent("host_command"), [first]);
    }
  });
}

test("a call without effort has the digest it always had, and the same key with another effort is a conflict", async () => {
  // Computed before there was an effort.
  const { digest } = await withDigest({ idempotencyKey: "create-01", harness: "codex", workspace: "file://h/w", model: "m", prompt: "Review" });
  assert.equal(digest, "ca47426bcbd1f007a9593c82035ebf9c71f9571ca1f75453398a038fdcfe90b3");

  const account = online();
  account.run("agents_create", { ...plan, effort: "low" });
  for (const other of [{ effort: "high" }, {}]) {
    assert.equal(account.run("agents_create", { ...plan, ...other }), false);
    assert.equal(account.refused, "idempotencyConflict");
  }
  assert.equal(account.state.sessions.size, 1);
});
