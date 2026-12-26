import assert from "node:assert/strict";
import { test } from "node:test";
import { Account, completed, DAY } from "./helpers.mjs";

const isAbout = text => text.includes("has been stuck");
const heard = account => account.given.filter(isAbout);
const waiting = account => account.state.mailbox.filter(({ source }) => source.kind === "stuck");
/** Each alert once, also while the wake that names it has no answer. */
function told(account) {
  const typed = new Set(account.state.inFlight.flatMap(({ mail }) => mail.source.type === "wake" ? mail.source.events : []));
  return heard(account).length + waiting(account).filter(({ source }) => !typed.has(source.eventId)).length;
}
const entry = (account, requestId = "fix-1") =>
  [...account.state.stuck].find(([message]) => message.includes(JSON.stringify(requestId)))?.[1];
const reconnect = account => account.must({ type: "connection", host: { id: "h", online: true } });
const refuse = (account, refused = true, session = account.worker) =>
  account.must({ type: "composer_refusal", session, refused });
const settle = (account, key, action) => account.must({ type: "settle", settle: { ...key, action } });

/** The orchestrator is on a host of its own, which stays online, and is free unless it is said to be busy. */
function team({ busy = false } = {}) {
  const account = new Account();
  account.online();
  account.online("h2");
  const projectId = account.project("Ono");
  const orchestrator = account.open(projectId, "h2");
  const worker = account.open(projectId);
  account.promote(projectId, orchestrator);
  account.tell(worker, { type: "gap" });
  account.given.length = 0;
  if (!busy) account.ready(orchestrator);
  return Object.assign(account, { projectId, orchestrator, worker });
}

/** A prompt that waits behind a draft. */
function shut(options) {
  const account = team(options);
  refuse(account);
  account.prompt(account.worker, "fix-1");
  return account;
}

/** One that was typed, and that onod could not confirm. */
function undecided(options) {
  const account = team(options);
  account.ready(account.worker);
  account.prompt(account.worker, "fix-1");
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  return Object.assign(account, { key });
}

function take(account, session = account.orchestrator) {
  account.answer(account.state.inFlight.find(({ mail }) => mail.source.type === "wake").key, { type: "delivered" });
  account.ready(session);
}

// ─── The causes ──────────────────────────────────────────────────────────────

test("a prompt behind a draft is reported after five minutes, once", () => {
  const account = shut();
  account.pass(4.9);
  assert.equal(told(account), 0);
  account.pass(0.1);
  assert.deepEqual(heard(account), [
    `[Supervision: stuck] h:${account.worker}\nprompt fix-1 has been stuck for 5 minutes: a person has to look at the tab, which takes no prompt`,
  ]);
  take(account);
  assert.deepEqual(waiting(account), []);
  account.pass(1_000);
  assert.equal(told(account), 1);
});

for (const state of ["held", "dirty", "submitted"]) {
  test(`a prompt behind a tab that is ${state} is reported`, () => {
    const account = team();
    const { worker } = account;
    const key = state === "held" ? { session: worker, hold: "h1" } : { session: worker, attempt: "a" };
    account.must({ type: "tab_hold", state, key });
    account.prompt(worker, "fix-1");
    account.pass(5);
    assert.match(heard(account)[0], /a person has to look at the tab/);
  });
}

test("a prompt for a host that is offline is reported", () => {
  const account = team();
  account.offline();
  account.prompt(account.worker, "fix-1");
  account.pass(5);
  assert.match(heard(account)[0], /stuck for 5 minutes: its host is offline$/);
});

test("a prompt that a person has to decide about is reported", () => {
  const account = undecided();
  account.pass(5);
  assert.match(heard(account)[0], /nobody knows whether the agent got it, and a person has to decide\. Do not send it again$/);
});

test("a prompt that was sent as an immediate turn is not in the mailbox, and is reported when it is unconfirmed", () => {
  const account = team();
  account.ready(account.worker);
  account.prompt(account.worker, "fix-1", "turn");
  const { key } = account.delivery();
  assert.deepEqual(account.state.mailbox, []);
  account.must({ type: "unresolved", key });
  account.pass(5);
  assert.match(heard(account)[0], /nobody knows/);
});

test("an immediate turn that has no answer yet is stuck once its host is offline", () => {
  const account = team();
  account.ready(account.worker);
  account.prompt(account.worker, "fix-1", "turn");
  account.offline();
  account.pass(5);
  assert.match(heard(account)[0], /its host is offline/);
});

test("the prompt is named in one short line", () => {
  const account = team();
  refuse(account);
  account.prompt(account.worker, `fix\n${"x".repeat(100)}`);
  account.pass(5);
  const lines = heard(account)[0].split("\n");
  assert.equal(lines.length, 2);
  assert.ok(lines[1].startsWith(`prompt fix ${"x".repeat(55)}… has been stuck`), lines[1]);
});

// ─── What is normal ──────────────────────────────────────────────────────────

test("a prompt that waits for its worker's turn is never stuck, whatever is in the composer", () => {
  const account = team();
  account.tell(account.worker, { type: "working" });
  account.prompt(account.worker, "fix-1");
  refuse(account);
  account.pass(1_000);
  assert.equal(heard(account).length, 0);
  assert.equal(entry(account).cause, null);
});

test("a prompt that waits for a worker with a question is not reported as stuck", () => {
  const account = team();
  account.tell(account.worker, { type: "working" });
  account.tell(account.worker, { type: "blocked", on: "permission", record: null });
  account.prompt(account.worker, "fix-1");
  refuse(account);
  account.pass(1_000);
  assert.equal(told(account), 0);
});

test("a subagent that still has a question after the turn's end is not a stuck prompt", () => {
  const account = team();
  const { worker } = account;
  const turn = account.tell(worker, { type: "working" });
  account.tell(worker, { type: "blocked", on: "permission", record: "sub/1" });
  account.prompt(worker, "fix-1");
  refuse(account);
  account.tell(worker, completed(turn));
  assert.equal(account.state.sessions.get(worker).activeTurn, null);
  account.pass(100);
  assert.equal(told(account), 0);
  account.tell(worker, { type: "unblocked", record: "sub/1" });
  account.pass(5);
  assert.equal(told(account), 1);
});

test("a turn that is long over does not hide a draft, also once a delivery has shut the gate", () => {
  const account = team();
  const { worker } = account;
  account.tell(worker, { type: "working" });
  account.ready(worker);
  account.prompt(worker, "fix-1");
  const { key } = account.delivery();
  account.busy(key, "working");
  refuse(account);
  const { activeTurn, ready } = account.state.sessions.get(worker);
  assert.deepEqual([activeTurn !== null, ready], [true, false], "it looks as if it worked");
  account.pass(5);
  assert.equal(told(account), 1);
});

test("a turn hides neither an unconfirmed prompt nor a host that is offline", () => {
  const account = undecided();
  account.tell(account.worker, { type: "working" });
  account.pass(5);
  assert.match(heard(account)[0], /nobody knows/);
  const other = team();
  other.tell(other.worker, { type: "working" });
  other.prompt(other.worker, "fix-1");
  other.offline();
  other.pass(5);
  assert.match(heard(other)[0], /offline/);
});

test("a worker that is starting is not stuck, unless something is in the way of its first prompt", () => {
  const account = team();
  const fresh = account.open(account.projectId);
  account.prompt(fresh, "first");
  account.pass(100);
  assert.equal(told(account), 0);
  refuse(account, true, fresh);
  account.pass(5);
  assert.match(heard(account)[0], /prompt first has been stuck for 5 minutes: a person has to look/);
});

test("prompts for the role, wakes and timers have no entry", () => {
  const account = team();
  refuse(account, true, account.orchestrator);
  account.prompt(account.orchestrator, "for-the-role");
  account.run("projects_timer_set", { projectId: account.projectId, name: "ci", minutes: 1, note: "look" });
  account.tell(account.worker, { ...completed("one"), outcome: "errored" });
  account.pass(100);
  assert.equal(account.state.stuck.size, 0);
  assert.equal(told(account), 0);
});

// ─── The clock ───────────────────────────────────────────────────────────────

test("the clock goes on from one cause to the next, and each is told once", () => {
  const account = shut();
  account.pass(3);
  account.offline();
  account.pass(1.9);
  assert.equal(told(account), 0);
  account.pass(0.1);
  assert.match(heard(account)[0], /stuck for 5 minutes: its host is offline/);
  take(account);
  reconnect(account);
  account.pass(1);
  assert.match(heard(account)[1], /stuck for 6 minutes: a person has to look/);
  take(account);
  account.offline();
  account.pass(10);
  reconnect(account);
  account.pass(10);
  assert.equal(told(account), 2);
});

test("a turn stops the clock, and it begins anew after that", () => {
  const account = shut();
  account.pass(4);
  const turn = account.tell(account.worker, { type: "working" });
  account.pass(2);
  account.tell(account.worker, completed(turn));
  account.pass(4.9);
  assert.equal(told(account), 0);
  account.pass(0.1);
  assert.equal(told(account), 1);
});

test("a connection that breaks for a moment is not told, and one that breaks often does not hide a draft", () => {
  const account = shut();
  account.pass(4.9);
  account.offline();
  account.pass(0.5);
  assert.equal(told(account), 0);
  reconnect(account);
  account.pass(0.9);
  assert.equal(told(account), 0);
  account.pass(0.1);
  assert.match(heard(account)[0], /stuck for 6 minutes: a person has to look/);
});

test("a host that connects again without having been missed has a minute to say how its tabs are", () => {
  const account = shut();
  account.pass(4.9);
  reconnect(account);
  account.pass(0.9);
  assert.equal(told(account), 0);
  refuse(account, false);
  account.pass(100);
  assert.equal(told(account), 0);
});

test("a reconnect moves only the prompts of its own host", () => {
  const account = shut();
  account.must({ type: "connection", host: { id: "h2", online: true } });
  account.pass(5);
  assert.equal(told(account), 1);
});

test("while a prompt waits and nothing seems wrong, somebody looks every five minutes, and no longer than that", () => {
  const account = team();
  account.ready(account.worker);
  account.prompt(account.worker, "fix-1");
  const { key } = account.delivery();
  for (let n = 0; n < 5; n++) {
    assert.equal(account.alarmAt - account.clock, 5 * 60_000);
    account.pass(5);
  }
  account.answer(key, { type: "delivered" });
  assert.equal(account.state.stuck.size, 0);
  account.pass(5);
  assert.equal(account.alarmAt, Infinity);
});

test("an attempt that expires during an alarm waits a minute before it is told as unconfirmed", () => {
  const account = team();
  account.ready(account.worker);
  account.prompt(account.worker, "fix-1");
  account.pass(DAY / 60_000);
  assert.equal(entry(account).cause, "unconfirmed");
  assert.equal(told(account), 0);
  account.pass(5);
  assert.match(heard(account)[0], /nobody knows/);
});

test("a state from before there were clocks gets one with the next input, and nothing is told at once", () => {
  const account = shut();
  account.pass(100);
  account.state = { ...account.state, stuck: new Map(), mailbox: account.state.mailbox.filter(({ source }) => source.type === "prompt"), inFlight: [] };
  account.given.length = 0;
  account.ready(account.orchestrator);
  account.run("projects_update", { projectId: account.projectId, pinned: true });
  account.pass(4.9);
  assert.equal(told(account), 0);
  account.pass(0.1);
  assert.equal(told(account), 1);
});

test("an input that changes nothing about a prompt keeps its entry as it is", () => {
  const account = shut();
  const { stuck } = account.state;
  account.run("projects_update", { projectId: account.projectId, pinned: true });
  assert.equal(account.state.stuck, stuck);
});

// ─── When it goes away ───────────────────────────────────────────────────────

for (const [name, over] of [
  ["the tab is free again", account => refuse(account, false)],
  ["a turn begins", account => account.tell(account.worker, { type: "working" })],
  ["the prompt is cancelled", account => account.run("agents_cancel", { agentId: account.worker, submissionId: "fix-1" })],
  ["the worker ends", account => account.end(account.worker)],
  ["the worker is deleted", account => account.run("agents_delete", { agentId: account.worker, mode: "archive" })],
  ["the project is archived", account => account.run("projects_update", { projectId: account.projectId, archived: true })],
  ["the worker leaves the project", account => account.run("projects_move", { sessions: [account.worker], projectId: null })],
  ["the worker gets the role", account => account.promote(account.projectId, account.worker)],
]) {
  test(`an alert that waits is withdrawn when ${name}`, () => {
    const account = shut({ busy: true });
    account.pass(5);
    assert.equal(waiting(account).length, 1);
    over(account);
    assert.deepEqual(waiting(account), []);
    account.pass(1_000);
    assert.equal(told(account), 0);
  });

  test(`an alert that has only met Busy is not sent again when ${name}`, () => {
    const account = shut();
    account.pass(5);
    const { key } = account.state.inFlight.find(({ mail }) => mail.source.type === "wake");
    account.busy(key, "working");
    over(account);
    assert.deepEqual(account.state.inFlight.filter(({ mail }) => mail.source.type === "wake" && mail.source.events.some(id => id.includes(".stuck."))), []);
    account.given.length = 0;
    account.ready(account.orchestrator);
    assert.deepEqual(heard(account), []);
  });
}

for (const action of ["read", "resend", "release"]) {
  test(`an alert about an unconfirmed prompt is withdrawn by ${action}`, () => {
    const account = undecided({ busy: true });
    account.pass(5);
    assert.equal(waiting(account).length, 1);
    settle(account, account.key, action);
    assert.deepEqual(waiting(account), []);
    assert.equal(entry(account)?.cause, action === "read" ? undefined : null);
  });
}

test("a late answer settles the prompt and withdraws the alert", () => {
  const account = undecided({ busy: true });
  account.pass(5);
  account.must({ type: "taken", key: account.key });
  assert.deepEqual([waiting(account), account.state.stuck.size], [[], 0]);
});

test("a delete that fails begins a new clock, and what was read is not told again", () => {
  const account = shut();
  account.pass(5);
  take(account);
  account.run("agents_delete", { agentId: account.worker, mode: "archive" });
  const [{ request }] = account.sent("host_command");
  account.pass(100);
  account.must({ type: "host_result", request, session: account.worker, result: { type: "failed", reason: "no" } });
  assert.equal(entry(account).since, account.clock);
  account.pass(100);
  assert.equal(told(account), 1);
});

test("an alert that was withdrawn unread is told when its cause is back", () => {
  const account = shut({ busy: true });
  account.pass(5);
  refuse(account, false);
  refuse(account, true);
  account.pass(5);
  assert.equal(waiting(account).length, 1);
});

test("an archived project hears nothing, and at once if the prompt is still stuck when it is restored", () => {
  const account = shut();
  const archived = value => account.run("projects_update", { projectId: account.projectId, archived: value });
  archived(true);
  account.pass(100);
  assert.equal(told(account), 0);
  archived(false);
  account.pass(0);
  assert.match(heard(account)[0], /stuck for 100 minutes/);
});

// ─── Who hears of it ─────────────────────────────────────────────────────────

test("supervisions have no say: neither who asked for what, nor quiet, nor a supervisor by name", () => {
  const account = team();
  const { worker, orchestrator } = account;
  const named = account.open(account.projectId, "h2");
  account.ready(named);
  account.run("agents_unsupervise", { worker });
  account.run("agents_supervise", { supervisor: named, worker });
  refuse(account);
  account.must({ type: "command", command: {
    name: "agents_prompt", args: { agentId: worker, requestId: "fix-1", text: "fix", quiet: true },
  } });
  account.pass(5);
  assert.equal(told(account), 1);
  assert.equal(account.state.inFlight.find(({ mail }) => mail.source.type === "wake").key.session, orchestrator);
});

test("it waits for a vacant role, and whoever gets that hears of it", () => {
  const account = shut({ busy: true });
  const next = account.open(account.projectId, "h2");
  account.end(account.orchestrator);
  account.pass(5);
  assert.equal(waiting(account).length, 1);
  account.promote(account.projectId, next);
  account.ready(next);
  assert.equal(heard(account).length, 1);
});

test("the answer of an orchestrator that has lost the role settles nothing", () => {
  const account = shut();
  account.pass(5);
  const { key } = account.state.inFlight.find(({ mail }) => mail.source.type === "wake");
  const next = account.open(account.projectId, "h2");
  account.promote(account.projectId, next);
  account.answer(key, { type: "delivered" });
  assert.equal(waiting(account).length, 1);
  account.ready(next);
  assert.equal(heard(account).length, 2);
  take(account, next);
  account.pass(100);
  assert.equal(told(account), 2);
});

test("an alert that nobody had read is told again if its worker gets the role and loses it", () => {
  const account = shut({ busy: true });
  const next = account.open(account.projectId, "h2");
  account.pass(5);
  account.promote(account.projectId, account.worker);
  assert.deepEqual([waiting(account), entry(account).told], [[], []]);
  account.pass(10);
  assert.equal(told(account), 0);
  account.promote(account.projectId, next);
  account.pass(0);
  account.ready(next);
  assert.match(heard(account)[0], /stuck for 15 minutes/);
});

test("an alert that was read is not told again after such a handover", () => {
  const account = shut();
  const next = account.open(account.projectId, "h2");
  account.pass(5);
  take(account);
  account.promote(account.projectId, account.worker);
  assert.deepEqual(entry(account).told, ["composer"]);
  account.promote(account.projectId, next);
  account.ready(next);
  account.pass(100);
  assert.equal(told(account), 1);
});

test("a worker in no project asks for no alarm", () => {
  const account = team();
  const loose = account.open(null);
  account.ready(loose);
  account.alarmAt = Infinity;
  account.prompt(loose, "waits");
  assert.equal(entry(account, "waits").since, null, "nobody has to look");
  refuse(account, true, loose);
  account.pass(DAY / 60_000 - 1);
  assert.equal(entry(account, "waits").cause, "composer");
  assert.equal(told(account), 0);
});

test("a worker in no project that is stuck and gets one is reported there", () => {
  const account = team();
  const loose = account.open(null);
  refuse(account, true, loose);
  account.prompt(loose, "waits");
  account.pass(20);
  assert.equal(told(account), 0);
  account.run("projects_move", { sessions: [loose], projectId: account.projectId });
  account.pass(0);
  assert.match(heard(account)[0], /prompt waits has been stuck for 20 minutes/);
});

test("a worker in no project whose prompt only waits is looked after from when it gets one", () => {
  const account = team();
  const loose = account.open(null);
  account.tell(loose, { type: "working" });
  account.prompt(loose, "waits");
  account.pass(10);
  account.run("projects_move", { sessions: [loose], projectId: account.projectId });
  assert.equal(entry(account, "waits").since, account.clock);
  assert.equal(account.alarmAt, account.clock + 5 * 60_000);
});

test("the orchestrator of the project that a worker is moved to hears of it, and the old one's alert is withdrawn", () => {
  const account = shut({ busy: true });
  const other = account.project("Other");
  const boss = account.open(other, "h2");
  account.promote(other, boss);
  account.pass(5);
  const [old] = waiting(account);
  account.run("projects_move", { sessions: [account.worker], projectId: other });
  assert.deepEqual(waiting(account), []);
  account.pass(0);
  const [moved] = waiting(account);
  assert.deepEqual(moved.target, { orchestratorOf: other });
  assert.notEqual(moved.source.eventId, old.source.eventId);
  account.ready(boss);
  account.ready(account.orchestrator);
  assert.equal(heard(account).length, 1);
  assert.equal(account.state.inFlight.find(({ mail }) => mail.source.type === "wake").key.session, boss);
});

test("one that was read in the old project is told in the new one as well", () => {
  const account = shut();
  account.pass(5);
  take(account);
  const other = account.project("Other");
  const boss = account.open(other, "h2");
  account.promote(other, boss);
  account.ready(boss);
  account.run("projects_move", { sessions: [account.worker], projectId: other });
  account.pass(0);
  assert.equal(heard(account).length, 2);
});

test("a full mailbox does not keep an alert out", () => {
  const account = shut({ busy: true });
  for (let n = 0; n < 60; n++) account.prompt(account.orchestrator, `m${n}`);
  account.pass(5);
  assert.equal(waiting(account).length, 1);
});

// ─── In a wake ───────────────────────────────────────────────────────────────

test("several prompts of one worker share a wake, and one answer settles them", () => {
  const account = shut({ busy: true });
  account.prompt(account.worker, "fix-2");
  account.pass(6);
  assert.equal(waiting(account).length, 2);
  account.ready(account.orchestrator);
  const lines = heard(account)[0].split("\n");
  assert.match(lines[0], /^\[Supervision: stuck\] /);
  assert.deepEqual(lines.slice(1).map(line => line.split(" ")[1]), ["fix-1", "fix-2"]);
  take(account);
  account.pass(100);
  assert.equal(told(account), 1);
});

test("a wake names a stuck prompt after a failure and before a silence", () => {
  const account = team({ busy: true });
  const { projectId, orchestrator, worker } = account;
  const open = () => account.open(projectId, "h2");
  const [silent, failing, done, asking] = [open(), open(), open(), open()];
  account.tell(done, completed("one"));
  account.tell(silent, { type: "working" });
  account.pass(30);
  refuse(account);
  account.prompt(worker, "fix-1");
  account.pass(5);
  account.tell(failing, { ...completed("two"), outcome: "errored" });
  account.tell(asking, { type: "blocked", on: "permission", record: null });
  account.ready(orchestrator);
  assert.deepEqual(account.delivery().text.split("\n").map(line => line.replace(/ h2?:.*/, "")), [
    "[Supervision: blocked, failed, stuck, silent, completed] 5 agents",
    "- blocked", "- failed", "- stuck", "- silent", "- completed",
  ]);
});
