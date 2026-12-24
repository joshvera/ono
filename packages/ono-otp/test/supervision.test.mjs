import assert from "node:assert/strict";
import { test } from "node:test";
import { transition } from "#otp/transition";
import { project as findProject, supervisions } from "#otp/queries";
import { Account, completed, DAY } from "./helpers.mjs";

const turnEnded = fields => ({ ...completed("t1"), ...fields });

for (const [name, event, kind, words] of [
  ["a completed turn", turnEnded({}), "completed", /^turn t1 completed$/m],
  ["a turn with subagents left", turnEnded({ subagents: 2 }), "completed", /^turn t1 completed \(subagents: 2 running\)$/m],
  ["a turn with unknown subagents", turnEnded({ subagents: "unknown" }), "completed", /^turn t1 completed \(subagents: unknown\)$/m],
  ["a turn that asked", turnEnded({ asked: true }), "completed", /^turn t1 completed \(asked a question\)$/m],
  ["an errored turn", turnEnded({ outcome: "errored" }), "failed", /^turn t1 failed with an error$/m],
  ["an interrupted turn", turnEnded({ outcome: "interrupted" }), "failed", /^turn t1 was interrupted$/m],
  ["an unseen outcome", turnEnded({ outcome: "unknown" }), "failed", /^turn t1 ended, outcome not seen$/m],
  ["finished subagents", { type: "subagents_ended", turn: "t1", outcome: "finished" }, "completed", /^turn t1: counted subagents finished$/m],
  ["lost subagents", { type: "subagents_ended", turn: "t1", outcome: "unknown" }, "failed", /^turn t1: lost track of its subagents$/m],
  ["a block", { type: "blocked", on: "permission\nprompt", record: null }, "blocked", /^waiting for a person: permission prompt$/m],
  ["a crash at rest", { type: "ended", reason: "crashed", stranded: false, evidence: { exit_code: 7 } }, "failed", /^session crashed \(exit code 7\)$/m],
  ["a close during a turn", { type: "ended", reason: "normal", stranded: true, evidence: null }, "failed", /^session closed, possibly during a turn$/m],
  ["a reboot", { type: "ended", reason: "host_rebooted", stranded: true, evidence: null }, "failed", /^machine rebooted, possibly during a turn$/m],
]) {
  test(`${name} signals ${kind}`, () => {
    const account = Account.team();
    account.tell(account.worker, event);
    const [mail] = account.state.mailbox;
    assert.ok(mail.text.startsWith(`[Supervision: ${kind}] `));
    assert.match(mail.text, words);
  });
}

test("a wake names the qualified agent once and shortens the turn", () => {
  const account = Account.team();
  const { orchestrator, worker } = account;
  account.run("agents_update", { agentId: worker, name: "docs", emoji: "📝" });
  account.ready(worker);
  account.prompt(worker, "docs-1");
  const { key } = account.delivery();
  const turn = worker + ":21";
  account.must({ type: "turn_linked", key, turn });
  account.tell(worker, { ...completed(turn), subagents: "unknown" });
  account.tell(worker, { type: "resting", turn: worker + ":22" });
  account.ready(orchestrator);
  assert.equal(account.delivery().text, [
    `[Supervision: completed] 📝 docs (h:${worker})`,
    "turn 21 completed for docs-1 (subagents: unknown)",
    "turn 22 stopped (background jobs still running)",
  ].join("\n"));
});

test("a worker without a name is shown by its address alone", () => {
  const account = Account.team();
  account.run("agents_update", { agentId: account.worker, name: "", emoji: "" });
  account.tell(account.worker, turnEnded({}));
  assert.equal(account.state.mailbox[0].text, `[Supervision: completed] h:${account.worker}\nturn t1 completed`);
});

test("a completion joins a message that was stored in the old format", () => {
  const account = Account.team();
  account.tell(account.worker, turnEnded({}));
  const [mail] = account.state.mailbox;
  const old = { ...mail,
    text: "[Supervision: completed] worker (id), supervision s\nTurn t1 completed.\nUse agents_get(…) to inspect.",
    source: { ...mail.source, lines: mail.source.lines.map(line => ({ ...line, detail: "Turn t1 completed." })) } };
  account.state = { ...account.state, mailbox: [old] };
  account.tell(account.worker, completed("t2"));
  assert.equal(account.state.mailbox[0].text,
    "[Supervision: completed] worker (id), supervision s\nTurn t1 completed.\nturn t2 completed");
});

test("a normal end between turns is silent, and so are ready, working and unblocked", () => {
  const account = Account.team();
  for (const event of [{ type: "ready" }, { type: "working" }, { type: "unblocked", record: null }]) {
    account.tell(account.worker, event);
  }
  account.end(account.worker);
  assert.deepEqual(account.state.mailbox, []);
});

test("subagents are remembered per turn until their notice or the end", () => {
  const account = Account.team();
  const { worker } = account;
  const left = () => [...account.state.sessions.get(worker).awaitingSubagents];
  account.tell(worker, turnEnded({ turn: "a", subagents: 1 }));
  account.tell(worker, turnEnded({ turn: "b", subagents: 2 }));
  account.tell(worker, { type: "subagents_ended", turn: "a", outcome: "finished" });
  assert.deepEqual(left(), [["b", 2]]);
  account.end(worker);
  assert.deepEqual(left(), []);
});

test("a promoted worker learns its role before its first signal", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  account.tell(orchestrator, completed("own"));
  assert.deepEqual(account.state.mailbox, []);
  account.end(orchestrator);
  const third = account.open(projectId);
  account.tell(third, completed("t"));
  account.ready(worker);
  account.run("projects_orchestrate", { projectId, session: worker });
  assert.deepEqual(account.effects.slice(0, 2).map(({ type }) => type), ["assign", "deliver"]);
  assert.equal(account.sent("assign")[0].assignment.role, "orchestrator");
});

test("a replaced orchestrator becomes a supervised worker, and an unresolved message moves on while its host is offline", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  const third = account.open(projectId);
  account.tell(third, completed("t"));
  account.ready(orchestrator);
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  account.offline();
  account.promote(projectId, worker);
  assert.equal(account.state.mailbox.length, 1);
  assert.deepEqual(account.state.pendingSettles, [{ ...key, action: "release" }]);
  assert.equal(account.state.sessions.get(orchestrator).assignment.role, "worker");
  account.tell(orchestrator, completed("later"));
  assert.equal(account.state.mailbox.length, 2);
});

test("an unresolved message outlives the session that had it", () => {
  const account = Account.team();
  account.tell(account.worker, completed("t"));
  account.ready(account.orchestrator);
  account.must({ type: "unresolved", key: account.delivery().key });
  account.end(account.orchestrator, "crashed");
  const { orchestrator, vacancyReason } = account.state.projects.get(account.projectId);
  assert.deepEqual([orchestrator, vacancyReason], ["vacant", "crashed"]);
  assert.equal(account.state.mailbox.length, 1);
  assert.deepEqual(account.state.unresolved, []);
});

test("an unresolved message about a worker is dropped when that worker gets the role", () => {
  const account = Account.team();
  account.tell(account.worker, completed("t"));
  account.ready(account.orchestrator);
  account.must({ type: "unresolved", key: account.delivery().key });
  account.promote(account.projectId, account.worker);
  assert.deepEqual([account.state.mailbox, account.state.unresolved, account.state.inFlight], [[], [], []]);
});

test("mail for a named supervisor moves to its project's role when it ends", () => {
  const account = Account.team();
  const { projectId, worker } = account;
  const named = account.open(projectId);
  const watched = account.open(null);
  account.run("agents_supervise", { supervisor: named, worker: watched, on: ["completed"] });
  account.tell(watched, completed("t"));
  account.end(named);
  assert.deepEqual(account.state.mailbox.map(({ target }) => target), [{ orchestratorOf: projectId }]);
  account.tell(watched, completed("t2"));
  account.tell(watched, turnEnded({ outcome: "errored" }));
  assert.equal(account.state.mailbox.length, 2);
  assert.equal(supervisions(account.state, { supervisor: account.orchestrator, worker: watched }).length, 1);
  assert.equal(supervisions(account.state, { worker }).length, 1);
});

test("without a project it stays readable for seven days", () => {
  const account = Account.team();
  const named = account.open(null);
  const watched = account.open(null);
  account.run("agents_supervise", { supervisor: named, worker: watched });
  account.tell(watched, completed("t"));
  account.end(named);
  assert.deepEqual(account.state.mailbox, []);
  const [{ expiresAt }] = account.state.retained;
  assert.deepEqual(account.sent("alarm"), [{ type: "alarm", at: expiresAt }]);
  const left = now => transition(account.state, { type: "alarm" }, { now, inputId: "a", mailboxLimit: 9 }).value.state.retained;
  assert.equal(left(expiresAt - 1).length, 1);
  assert.equal(left(expiresAt).length, 0);
  assert.ok(expiresAt > 7 * DAY);
});

test("prompts for a session that ends are cancelled, and one with an attempt stays unconfirmed", () => {
  const account = Account.team();
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "sent");
  account.prompt(worker, "waiting");
  account.prompt(worker, "now", "turn");
  account.end(worker);
  assert.deepEqual(["sent", "waiting", "now"].map(id => account.status(id)), ["unconfirmed", "cancelled", "unconfirmed"]);
  assert.deepEqual([account.state.mailbox, account.state.inFlight], [[], []]);
  assert.equal(account.state.retained.length, 3);
});

test("a failure-only watch survives repeated failures", () => {
  const account = Account.team();
  const [supervisor, worker] = [account.open(null), account.open(null)];
  account.run("agents_supervise", { supervisor, worker, once: true, on: ["failed"] });
  account.tell(worker, completed("t"));
  account.tell(worker, turnEnded({ outcome: "errored" }));
  account.tell(worker, turnEnded({ outcome: "errored" }));
  assert.equal(account.state.mailbox.length, 2);
});

test("an orchestrator that also supervises by name hears each event once", () => {
  const account = Account.team();
  const { orchestrator, worker } = account;
  account.run("agents_supervise", { supervisor: orchestrator, worker });
  account.tell(worker, completed("t"));
  assert.equal(account.state.mailbox.length, 1);
  account.run("agents_unsupervise", { supervisor: orchestrator, worker });
  account.tell(worker, completed("t2"));
  assert.equal(account.state.mailbox.length, 1);
});

// ─── Sessions and projects ───────────────────────────────────────────────────

const args = { idempotencyKey: "create-1", harness: "claude", workspace: "file://h/w" };

test("agents_create registers supervision with the session, and repeats nothing", () => {
  const account = Account.team();
  account.run("agents_create", { ...args, projectId: account.projectId });
  const session = account.state.creations.get("create-1").session;
  assert.deepEqual(account.effects.map(({ type }) => type), ["assign", "host_command"]);
  assert.equal(supervisions(account.state, { worker: session }).length, 1);
  const before = account.state;
  account.run("agents_create", { ...args, projectId: account.projectId });
  assert.deepEqual([account.state, account.effects], [before, []]);
  account.run("agents_create", { ...args, idempotencyKey: "create-2", projectId: account.projectId, supervisor: null });
  assert.equal(supervisions(account.state, { worker: account.state.creations.get("create-2").session }).length, 0);
});

test("a tab that never opened leaves nothing behind, and the same request can try again", () => {
  const account = Account.team();
  account.run("agents_create", { ...args, projectId: account.projectId });
  const session = account.state.creations.get("create-1").session;
  const [{ request }] = account.sent("host_command");
  account.prompt(session, "m");
  account.must({ type: "host_result", request, session, result: { type: "failed", reason: "no" } });
  assert.equal(account.state.sessions.has(session), false);
  assert.equal(account.status("m"), "cancelled");
  assert.equal(supervisions(account.state, { worker: session }).length, 0);
  account.run("agents_create", { ...args, projectId: account.projectId });
  assert.equal(account.sent("host_command").length, 1);
});

test("waking opens one new session that keeps the project and not the role", () => {
  const account = Account.team();
  const { orchestrator, projectId } = account;
  account.run("agents_wake", { agentId: orchestrator });
  assert.deepEqual(account.effects, []);
  account.end(orchestrator);
  account.run("agents_wake", { agentId: orchestrator });
  const [command] = account.sent("host_command");
  assert.equal(command.resumedFrom, orchestrator);
  const { assignment, ended } = account.state.sessions.get(command.session);
  assert.deepEqual([assignment.projectId, assignment.role, ended], [projectId, "worker", null]);
  account.run("agents_wake", { agentId: orchestrator });
  assert.deepEqual(account.sent("host_command"), []);
});

for (const order of ["ended first", "answer first"]) {
  test(`an erased session goes once its last signals are stored, ${order}`, () => {
    const account = Account.team();
    const { worker } = account;
    account.tell(worker, { type: "working" });
    account.run("agents_delete", { agentId: worker, mode: "erase" });
    const [{ request }] = account.sent("host_command");
    const answer = () => account.must({ type: "host_result", request, session: worker, result: { type: "ok" } });
    const event = account.event(worker, "end", { type: "ended", reason: "normal", stranded: true, evidence: null });
    if (order === "answer first") answer();
    account.must({ type: "event", event });
    assert.deepEqual(account.sent("host_command"), []);
    answer();
    assert.equal(account.state.sessions.has(worker), false);
    assert.equal(account.state.pendingHostCommands.size, 0);
    assert.equal(account.state.mailbox.length, 1);
    // The acknowledgement was lost. onod may still forget the event.
    account.must({ type: "event", event });
    assert.deepEqual(account.sent("ack_event"), [{ type: "ack_event", session: worker, id: "end" }]);
  });
}

test("a new instruction reaches every member as a newer revision, and an icon reaches none", () => {
  const account = Account.team();
  const { projectId, worker } = account;
  const { revision } = account.state.sessions.get(worker).assignment;
  account.run("projects_update", { projectId, instructions: "Be brief." });
  assert.equal(account.sent("assign").length, 2);
  assert.equal(account.state.sessions.get(worker).assignment.revision, revision + 1);
  account.run("projects_update", { projectId, icon: "star" });
  assert.deepEqual(account.sent("assign"), []);
});

test("moving the orchestrator away vacates its project and changes who supervises it", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  const other = account.project("Other");
  account.tell(worker, completed("t"));
  account.run("projects_move", { sessions: [orchestrator], projectId: other });
  const { orchestrator: holder, vacancyReason } = account.state.projects.get(projectId);
  assert.deepEqual([holder, vacancyReason], ["vacant", "moved"]);
  assert.equal(account.state.mailbox.length, 1);
  assert.equal(account.state.sessions.get(orchestrator).assignment.projectName, "Other");
  assert.deepEqual(supervisions(account.state, { worker: orchestrator }).map(({ target }) => target), [{ orchestratorOf: other }]);
  assert.equal(findProject(account.state, { name: "other" }).value.project.id, other);
});
