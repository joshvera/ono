// disabled_every samples refusals in the drive models. Each one that a rule depends on is tried here.
import assert from "node:assert/strict";
import { test } from "node:test";
import { transition } from "#otp/transition";
import { Account, completed } from "./helpers.mjs";

function refuses(account, input, error, context = {}) {
  const before = structuredClone(account.state);
  const result = transition(account.state, input, { now: 1e6, inputId: "refused", mailboxLimit: 50, ...context });
  assert.deepEqual(result, { ok: false, error });
  assert.deepEqual(account.state, before);
}
const command = (name, args) => ({ type: "command", command: { name, args } });
const missing = (resource, id) => ({ code: "not_found", resource, id });

test("an event out of order is refused until the missing one arrives", () => {
  const account = Account.team();
  const { worker } = account;
  const early = account.event(worker, "late", completed("t"), 1);
  refuses(account, { type: "event", event: early }, { code: "sequence_gap", session: worker, expected: 1 });
  account.tell(worker, { type: "working" });
  account.must({ type: "event", event: early });
  assert.equal(account.state.mailbox.length, 1);
});

test("an event with a used number and a new id is not taken for a repeat", () => {
  const account = Account.team();
  account.tell(account.worker, { type: "working" });
  refuses(account, { type: "event", event: { id: "other", session: account.worker, sequence: 1, event: { type: "ready" } } },
    { code: "sequence_gap", session: account.worker, expected: 2 });
});

test("an event of an unknown session is refused", () => {
  refuses(Account.team(), { type: "event", event: { id: "e", session: "nobody", sequence: 1, event: { type: "ready" } } },
    missing("session", "nobody"));
});

test("deleting the coordinator, or a session of another project, is refused", () => {
  const account = Account.team();
  refuses(account, command("agents_delete", { agentId: account.coordinator, mode: "erase" }),
    { code: "coordinator_protected", session: account.coordinator });
  refuses(account, command("agents_delete", { agentId: account.worker, mode: "erase", projectId: "other" }),
    { code: "invalid_argument", field: "projectId", reason: "The session belongs to another project." });
});

test("the role is refused to a session that ended, is being deleted or works elsewhere", () => {
  const account = Account.team();
  const { projectId, worker } = account;
  const elsewhere = account.open(account.project("Other"));
  refuses(account, command("projects_coordinate", { projectId, session: elsewhere }),
    { code: "invalid_argument", field: "session", reason: "The session belongs to another project." });
  refuses(account, command("projects_coordinate", { projectId, session: account.open(null), mode: "promote" }),
    { code: "invalid_argument", field: "session", reason: "Only a member of this project can be promoted." });
  refuses(account, command("projects_coordinate", { projectId, session: worker, mode: "coordinate" }),
    { code: "coordinator_protected", session: account.coordinator });
  account.run("agents_delete", { agentId: worker, mode: "archive" });
  refuses(account, command("projects_coordinate", { projectId, session: worker }), { code: "session_ended", session: worker });
  account.end(worker);
  refuses(account, command("projects_coordinate", { projectId, session: worker }), { code: "session_ended", session: worker });
});

test("a settle that names no unresolved attempt changes nothing", () => {
  const account = Account.team();
  account.prompt(account.worker, "m");
  account.ready(account.worker);
  const { key } = account.delivery();
  const settle = { type: "settle", settle: { ...key, action: "resend" } };
  const stale = { code: "stale_attempt", key: { session: key.session, attempt: key.attempt } };
  refuses(account, settle, stale);
  account.busy(key, "unconfirmed");
  account.must(settle);
  refuses(account, settle, stale);
  assert.equal(account.state.mailbox.length, 1);
});

test("a clear that names nothing shown is refused, for an attempt, a hold or another session", () => {
  const account = Account.team();
  const { worker: session, coordinator } = account;
  account.must({ type: "tab_hold", state: "held", key: { session, hold: "new" } });
  account.must({ type: "tab_hold", state: "dirty", key: { session, attempt: "new" } });
  for (const key of [{ session, hold: "old" }, { session, attempt: "old" }, { session, attempt: "old", hold: "old" },
    { session: coordinator, hold: "new" }]) {
    refuses(account, { type: "clear", clear: key }, { code: "stale_clear", key });
  }
  refuses(account, { type: "clear", clear: { session: "nobody", hold: "new" } }, missing("session", "nobody"));
  // One named part still holds, so the person's decision about it counts.
  account.must({ type: "clear", clear: { session, attempt: "old", hold: "new" } });
  assert.equal(account.sent("clear").length, 1);
});

test("prompts are refused for a session that is unknown, ended or unreachable right now", () => {
  const account = Account.team();
  const { worker } = account;
  const prompt = delivery => command("agents_prompt", { agentId: worker, requestId: "r", text: "t", delivery });
  refuses(account, command("agents_prompt", { agentId: "nobody", requestId: "r", text: "t" }), missing("session", "nobody"));
  account.offline();
  refuses(account, prompt("turn"), { code: "host_offline", session: worker });
  account.online();
  account.end(worker);
  refuses(account, prompt("followUp"), { code: "session_ended", session: worker });
});

test("a full mailbox refuses prompts and still stores signals", () => {
  const account = Account.team();
  const { coordinator, worker, projectId } = account;
  account.prompt(coordinator, "one");
  refuses(account, command("agents_prompt", { agentId: coordinator, requestId: "two", text: "t" }),
    { code: "mailbox_full", target: { coordinatorOf: projectId } }, { mailboxLimit: 1 });
  const signal = transition(account.state, { type: "event", event: account.event(worker, "e", completed("t")) },
    { now: 1e6, inputId: "i", mailboxLimit: 1 });
  assert.equal(signal.ok && signal.value.state.mailbox.length, 2);
});

test("a stale revision is refused before anything changes", () => {
  const account = Account.team();
  const current = account.state.revision;
  for (const input of [
    command("projects_create", { name: "New", revision: 0 }),
    command("projects_update", { projectId: account.projectId, name: "New", revision: 0 }),
    command("projects_move", { sessions: [account.worker], projectId: null, revision: 0 }),
    command("projects_coordinate", { projectId: account.projectId, session: account.worker, revision: 0 }),
  ]) refuses(account, input, { code: "revision_conflict", current });
});

test("projects refuse a taken name and instructions that hooks could not carry", () => {
  const account = Account.team();
  const { projectId } = account;
  const taken = { code: "invalid_argument", field: "name", reason: "A project with this name already exists." };
  refuses(account, command("projects_create", { name: "ONO" }), taken);
  account.project("Other");
  refuses(account, command("projects_update", { projectId, name: "other" }), taken);
  const long = { code: "invalid_argument", field: "instructions", reason: "The name and instructions must fit in 9000 characters." };
  refuses(account, command("projects_update", { projectId, instructions: "x".repeat(9_000) }), long);
  // Escaping doubles a newline, and onod sends JSON.
  refuses(account, command("projects_update", { projectId, instructions: "\n".repeat(4_600) }), long);
  refuses(account, command("projects_update", { projectId: "none" }), missing("project", "none"));
});

test("an archived project takes no sessions", () => {
  const account = Account.team();
  const { projectId } = account;
  const free = account.open(null);
  account.run("projects_update", { projectId, archived: true });
  const error = reason => ({ code: "invalid_argument", field: "projectId", reason });
  refuses(account, command("projects_move", { sessions: [free], projectId }), error("Restore this project before adding sessions."));
  refuses(account, command("projects_coordinate", { projectId, session: free }), error("Restore this project first."));
});

test("one bad session refuses a whole move", () => {
  const account = Account.team();
  refuses(account, command("projects_move", { sessions: [account.worker, "nobody"], projectId: null }), missing("session", "nobody"));
});

test("agents_create refuses what it cannot open now", () => {
  const account = Account.team();
  const args = { idempotencyKey: "new-key", harness: "claude", workspace: "file://h/w" };
  refuses(account, command("agents_create", { ...args, workspace: "/w" }),
    { code: "invalid_argument", field: "workspace", reason: "Expected file://<host>/<path>." });
  refuses(account, command("agents_create", { ...args, workspace: "file://other/w" }), missing("host", "other"));
  refuses(account, command("agents_create", { ...args, projectId: "none" }), missing("project", "none"));
  refuses(account, command("agents_create", { ...args, supervisor: "none" }), missing("session", "none"));
  refuses(account, command("agents_create", { idempotencyKey: "k", workspace: "file://h/w" }),
    { code: "invalid_argument", field: "harness", reason: "Neither the request nor the project names a harness." });
  account.offline();
  refuses(account, command("agents_create", args), { code: "unavailable", reason: "Host h is offline." });
});

test("nobody supervises itself, and only a named supervision can be removed", () => {
  const account = Account.team();
  const { worker } = account;
  refuses(account, command("agents_supervise", { supervisor: worker, worker }),
    { code: "invalid_argument", field: "supervisor", reason: "An agent cannot supervise itself." });
  refuses(account, command("agents_unsupervise", {}),
    { code: "invalid_argument", field: "supervisionId", reason: "Name a supervision, a supervisor or a worker." });
  refuses(account, command("agents_unsupervise", { supervisionId: "none" }), missing("supervision", "none"));
});

test("a stop is refused while the host is offline, and stays possible", () => {
  const account = Account.team();
  const { worker: agentId } = account;
  const turn = account.tell(agentId, { type: "working" });
  account.offline();
  refuses(account, command("agents_cancel", { agentId }), { code: "host_offline", session: agentId });
  refuses(account, command("agents_cancel", { agentId, submissionId: "none" }), missing("submission", "none"));
  account.online();
  assert.ok(account.run("agents_cancel", { agentId }));
  assert.deepEqual(account.sent("stop"), [{ type: "stop", stop: { session: agentId, turn } }]);
});
