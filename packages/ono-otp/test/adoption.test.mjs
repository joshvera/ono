// Taking over an agent that a person started: RFD 0003, section 1.
import assert from "node:assert/strict";
import { test } from "node:test";
import { adoptable, sessionStatus } from "#otp/queries";
import { Account, completed } from "./helpers.mjs";

const FEATURES = ["effort", "names", "adopt"];
const connect = (account, features = FEATURES) =>
  account.must({ type: "connection", host: { id: "h", online: true, features } });
const lists = (account, ...sessions) => account.must({ type: "found", host: "h", agents: sessions.map(session =>
  ({ session, harness: "codex", workspace: "file://h/w", label: "🔥 Old name" })) });
const offered = account => adoptable(account.state).flatMap(({ agents }) => agents.map(({ session }) => session));

/** A host with one agent that a person started. */
function byHand() {
  const account = Account.team();
  connect(account);
  lists(account, "s");
  const adopt = (args = {}) => account.run("agents_adopt", { host: "h", agentId: "s", ...args });
  const command = () => [...account.state.pendingHostCommands.values()].find(({ session }) => session === "s");
  const answer = (result = { type: "ok" }) =>
    account.must({ type: "host_result", request: command().request, session: "s", result });
  const agent = () => account.state.sessions.get("s");
  const status = () => sessionStatus(agent());
  const watchers = () => [...account.state.supervisions.values()].filter(({ worker }) => worker === "s").map(({ target }) => target);
  return { account, adopt, command, answer, agent, status, watchers };
}

test("an adoption is one step: the session, its project, its supervision and the command for onod", () => {
  const { account, adopt, agent, watchers } = byHand();
  const { projectId } = account;
  assert.ok(adopt({ projectId }));
  assert.equal(account.response.adopted, true);
  const { harness, workspace, requested, resumedFrom, assignment } = agent();
  assert.deepEqual({ harness, workspace, requested, resumedFrom, role: assignment.role, projectId: assignment.projectId }, {
    harness: "codex", workspace: "file://h/w", requested: { model: null, effort: null }, resumedFrom: null, role: "worker", projectId,
  });
  assert.deepEqual(watchers(), [{ orchestratorOf: projectId }]);
  assert.deepEqual(account.effects.map(({ type }) => type), ["assign", "host_command"]);
  const [{ command, label }] = account.sent("host_command");
  assert.deepEqual([command, label], [{ name: "agents_adopt", args: { agentId: "s" } }, "🔥 Old name"]);
  assert.deepEqual(offered(account), []);
});

test("an agent in an unknown folder is said to be on its host", () => {
  const { account, adopt, agent } = byHand();
  account.must({ type: "found", host: "h", agents: [{ session: "s", harness: "claude", workspace: null, label: null }] });
  assert.ok(adopt());
  assert.deepEqual([agent().workspace, agent().name, agent().emoji], ["file://h/", "", ""]);
});

test("the name and the emoji each come from the call, or else from the tab", () => {
  for (const [args, name, emoji, label] of [
    [{}, "Old name", "🔥", null],
    [{ name: "lead" }, "lead", "🔥", "🔥 lead"],
    [{ emoji: "🧭" }, "Old name", "🧭", "🧭 Old name"],
    [{ name: "lead", emoji: "🧭" }, "lead", "🧭", "🧭 lead"],
  ]) {
    const { account, adopt, agent } = byHand();
    assert.ok(adopt(args));
    assert.deepEqual([agent().name, agent().emoji], [name, emoji]);
    assert.deepEqual(account.sent("name").map(effect => effect.label), label === null ? [] : [label]);
    // The tab is compared with what it was called, and not with what it is to be called.
    assert.equal(account.sent("host_command")[0].label, "🔥 Old name");
  }
});

test("an adoption is refused whole, and changes nothing", () => {
  const { account, adopt } = byHand();
  const { projectId, orchestrator, worker } = account;
  account.end(worker);
  const archived = account.project("Old");
  account.command({ name: "projects_update", args: { projectId: archived, archived: true } });
  const refused = (args, code) => {
    const before = account.state;
    assert.equal(adopt(args), false, JSON.stringify(args));
    assert.equal(account.refused, code, JSON.stringify(args));
    assert.equal(account.state, before);
  };
  refused({ agentId: "nobody" }, "not_found");
  refused({ host: "other" }, "not_found");
  refused({ projectId: "nowhere" }, "not_found");
  refused({ projectId: archived }, "archived");
  refused({ orchestrator: true }, "invalid_argument");
  refused({ projectId, orchestrator: true }, "orchestrator_protected");
  refused({ supervisor: "s" }, "invalid_argument");
  refused({ supervisor: "nobody" }, "not_found");
  refused({ supervisor: worker }, "session_ended");
  account.offline();
  refused({ supervisor: orchestrator }, "unavailable");
});

test("the list is one host's, and only of agents that ono does not have", () => {
  const { account, adopt } = byHand();
  lists(account, "s", account.worker, "t");
  assert.deepEqual(offered(account), ["s", "t"]);
  account.must({ type: "connection", host: { id: "other", online: true, features: FEATURES } });
  account.must({ type: "found", host: "other", agents: [{ session: "s", harness: "pi", workspace: null, label: null }] });
  assert.ok(adopt());
  assert.deepEqual(offered(account), ["t"], "whichever host lists it");
  lists(account, "s");
  assert.deepEqual(offered(account), [], "a list from before the adoption");
  lists(account, "t");
  account.offline();
  assert.deepEqual(offered(account), []);
  lists(account, "t");
  assert.deepEqual(offered(account), [], "a list that arrives after its host has gone");
});

test("an agent that takes the role is not supervised by it, until another one has it", () => {
  const { account, adopt, answer, agent, watchers } = byHand();
  const { projectId, orchestrator, worker } = account;
  account.end(orchestrator);
  assert.ok(adopt({ projectId, orchestrator: true }));
  assert.deepEqual(account.state.projects.get(projectId).orchestrator, { session: "s" });
  assert.equal(agent().assignment.role, "orchestrator");
  assert.deepEqual(watchers(), []);
  answer();
  account.promote(projectId, worker);
  assert.deepEqual(watchers(), [{ orchestratorOf: projectId }]);
});

test("a supervisor that is named with the role is registered, and null asks for none", () => {
  const { account, adopt, watchers } = byHand();
  const { projectId, orchestrator, worker } = account;
  account.end(orchestrator);
  assert.ok(adopt({ projectId, orchestrator: true, supervisor: worker, superviseOnce: true }));
  assert.deepEqual(watchers(), [{ session: worker }]);
  assert.equal([...account.state.supervisions.values()].find(({ worker: id }) => id === "s").once, true);
  const other = byHand();
  assert.ok(other.adopt({ projectId: other.account.projectId, supervisor: null }));
  assert.deepEqual(other.watchers(), []);
});

// ─── Adopting twice ──────────────────────────────────────────────────────────

test("a second adoption is compared with what is true now, one argument at a time", () => {
  const { account, adopt, answer } = byHand();
  const { projectId, orchestrator, worker } = account;
  const other = account.project("Other");
  assert.ok(adopt({ projectId, name: "lead", superviseOn: ["failed"], superviseDelivery: "whenIdle" }));
  const again = (args, matches) => {
    const before = account.state;
    assert.equal(adopt(args), matches, JSON.stringify(args));
    if (matches) assert.equal(account.response.adopted, false);
    else assert.equal(account.refused, "already_managed");
    assert.deepEqual(account.state, before);
    assert.deepEqual(account.effects, []);
  };
  for (const isAnswered of [false, true]) {
    if (isAnswered) answer();
    again({}, true);
    again({ name: "lead", emoji: "🔥", projectId }, true);
    again({ name: "Old name" }, false);
    again({ emoji: "🧭" }, false);
    again({ projectId: other }, false);
    again({ orchestrator: false }, true);
    again({ projectId, orchestrator: true }, false);
    again({ supervisor: null }, true);
    again({ supervisor: worker }, false);
    // The role supervises it, and not the session that has the role.
    again({ supervisor: orchestrator }, false);
    again({ superviseOn: ["failed"], superviseDelivery: "whenIdle", superviseOnce: false }, true);
    again({ superviseOn: ["failed", "blocked"] }, false);
    again({ superviseOnce: true }, false);
    again({ superviseDelivery: "followUp" }, false);
  }
  account.run("agents_supervise", { worker: "s", supervisor: worker, once: true });
  again({ supervisor: worker, superviseOnce: true }, true);
  again({ supervisor: worker, superviseOn: ["completed", "blocked", "failed", "silent"] }, true);
  again({ supervisor: worker, superviseOn: ["completed", "blocked", "failed"] }, false);
  again({ supervisor: worker, superviseOnce: false }, false);
  account.promote(projectId, "s");
  again({ projectId, orchestrator: true }, true);
  // A person has renamed the tab, so the first call is not true any more.
  account.must({ type: "renamed", session: "s", count: 1, label: "Theirs" });
  again({ name: "lead" }, false);
  again({ name: "Theirs", emoji: "🔥" }, true);
});

test("an agent that ono opened counts as adopted, and one that has ended does not", () => {
  const { account, adopt, answer } = byHand();
  const { worker, projectId } = account;
  assert.ok(adopt({ agentId: worker, projectId }));
  assert.equal(account.response.adopted, false);
  assert.equal(adopt({ agentId: worker, name: "mine" }), false);
  assert.equal(account.refused, "already_managed");
  assert.equal(adopt({ agentId: worker, host: "other" }), false);
  assert.equal(account.refused, "not_found", "the host is part of its address");
  adopt();
  answer();
  account.end("s");
  assert.equal(adopt(), false);
  assert.equal(account.refused, "session_ended");
});

test("of two callers with two projects the first one gets the agent", () => {
  const { account, adopt, agent } = byHand();
  const { projectId } = account;
  const other = account.project("Other");
  assert.ok(adopt({ projectId }));
  assert.equal(adopt({ projectId: other }), false);
  assert.equal(account.refused, "already_managed");
  assert.equal(agent().assignment.projectId, projectId);
});

// ─── The answer ──────────────────────────────────────────────────────────────

test("an adopted agent is starting until onod answers, and not longer", () => {
  const { account, adopt, answer, status } = byHand();
  adopt();
  assert.equal(status(), "starting");
  // onod draws the line first, so its events can be here before its answer.
  const turn = account.tell("s", { type: "working" });
  assert.equal(status(), "starting");
  answer();
  assert.equal(status(), "working");
  account.tell("s", completed(turn));
  assert.equal(status(), "idle");
});

test("an agent whose gate is shut at the line sends no event, and is idle all the same", () => {
  const { account, adopt, answer, agent, status } = byHand();
  adopt();
  answer();
  assert.equal(agent().sequence, 0);
  assert.equal(status(), "idle");
  account.must({ type: "tab_hold", state: "held", key: { session: "s", hold: "h1" } });
  assert.equal(account.state.uncleared.length, 1);
});

test("an adoption that failed leaves nothing, and its role is vacant again", () => {
  const { account, adopt, command, answer } = byHand();
  const { projectId, orchestrator } = account;
  account.end(orchestrator);
  adopt({ projectId, orchestrator: true });
  answer({ type: "failed", reason: "gone" });
  assert.equal(account.state.sessions.has("s"), false);
  assert.equal(account.state.projects.get(projectId).orchestrator, "vacant");
  assert.equal([...account.state.supervisions.values()].some(({ worker }) => worker === "s"), false);
  assert.equal(command(), undefined);
  assert.deepEqual(offered(account), [], "not offered before the next list");
  assert.equal(adopt(), false);
  assert.equal(account.refused, "not_found");
  lists(account, "s");
  assert.ok(adopt({ projectId, orchestrator: true }));
});

test("an adoption that failed after its first event can be made again in the same turn", () => {
  const { account, adopt, answer, status } = byHand();
  adopt();
  account.hears("s", "first", { type: "working" });
  answer({ type: "failed", reason: "gone" });
  lists(account, "s");
  adopt();
  account.hears("s", "second", { type: "working" });
  answer();
  assert.equal(status(), "working");
  account.hears("s", "end", completed("second"));
  assert.equal(status(), "idle");
});

test("a turn that rests at the line signals at once, and leaves a supervision that ends with one completion", () => {
  const { account, adopt, answer, watchers } = byHand();
  const { projectId } = account;
  const signals = () => account.state.mailbox.map(({ text }) => text);
  adopt({ projectId, superviseOnce: true });
  account.hears("s", "turn", { type: "working" });
  account.hears("s", "rest", { type: "resting", turn: "turn" });
  answer();
  assert.equal(signals().length, 1);
  assert.match(signals()[0], /\[Supervision: completed\][^]*background jobs/);
  assert.deepEqual(watchers(), [{ orchestratorOf: projectId }]);
  account.hears("s", "end", completed("turn"));
  assert.deepEqual(watchers(), []);
});

test("mail for the role that an adoption fills waits until the agent is ready", () => {
  const { account, adopt, answer } = byHand();
  const { projectId, orchestrator, worker } = account;
  account.end(orchestrator);
  const turn = account.tell(worker, { type: "working" });
  account.tell(worker, completed(turn));
  adopt({ projectId, orchestrator: true });
  answer();
  assert.deepEqual(account.sent("deliver"), []);
  account.ready("s");
  assert.equal(account.delivery().key.session, "s");
});

// ─── Connections ─────────────────────────────────────────────────────────────

test("hello lists each live agent of the host that a person started, and which still waits", () => {
  const { account, adopt, answer } = byHand();
  adopt();
  const hello = () => {
    account.offline();
    connect(account);
    return account.effects.filter(({ type }) => type === "hello" || type === "host_command")
      .map(effect => effect.type === "hello" ? effect.adopted : effect.command.name);
  };
  assert.deepEqual(hello(), [[{ session: "s", pending: true }], "agents_adopt"]);
  answer();
  assert.deepEqual(hello(), [[{ session: "s", pending: false }]]);
  account.end("s");
  assert.deepEqual(hello(), [[]]);
});

test("an onod that is too old fails what waits for its answer, and keeps what was answered", () => {
  const waiting = byHand();
  const { projectId, orchestrator } = waiting.account;
  waiting.account.end(orchestrator);
  waiting.adopt({ projectId, orchestrator: true });
  waiting.account.offline();
  connect(waiting.account, ["effort", "names"]);
  assert.equal(waiting.agent(), undefined);
  assert.equal(waiting.account.state.projects.get(projectId).orchestrator, "vacant");
  assert.equal(waiting.command(), undefined);

  const answered = byHand();
  answered.adopt();
  answered.answer();
  answered.account.offline();
  connect(answered.account, ["effort", "names"]);
  assert.equal(answered.status(), "idle");
  answered.account.offline();
  connect(answered.account);
  assert.deepEqual(answered.account.sent("hello")[0].adopted, [{ session: "s", pending: false }]);
});

// ─── What stays the person's ─────────────────────────────────────────────────

test("an adopted agent is not closed, woken or resumed, and can be put away once it has ended", () => {
  const { account, adopt, answer } = byHand();
  const refused = (name, args) => {
    assert.equal(account.run(name, args), false, name);
    assert.equal(account.refused, "unsupported", name);
  };
  const resume = { idempotencyKey: "again", harness: "codex", workspace: "file://h/w", sessionId: "s" };
  adopt();
  answer();
  for (const mode of ["archive", "erase"]) refused("agents_delete", { agentId: "s", mode });
  refused("agents_wake", { agentId: "s" });
  refused("agents_create", resume);
  account.end("s");
  refused("agents_wake", { agentId: "s" });
  refused("agents_create", resume);
  assert.ok(account.run("agents_delete", { agentId: "s", mode: "archive" }));
});
