import assert from "node:assert/strict";
import { test } from "node:test";
import { waitsFor } from "#otp/queries";
import { Account, completed, DAY } from "./helpers.mjs";

const HOUR = 60;
const notices = account => account.given.filter(text => /^\[Supervision: [^\]]*waiting/.test(text));
/** What this session would be told of prompts if its tab were free now. Nothing changes. */
function unread(account, session = account.orchestrator) {
  const { state, clock, events, alarmAt, given, effects } = account;
  account.given = [];
  account.ready(session);
  const texts = notices(account);
  Object.assign(account, { state, clock, events, alarmAt, given, effects });
  return texts;
}
/** What is stored for the orchestrator role. */
const mailOfRole = account => account.state.mailbox.filter(({ target }) => "orchestratorOf" in target);
const reconnect = (account, id = "h") => account.must({ type: "connection", host: { id, online: true } });
const wakeOf = account => account.state.inFlight.find(({ mail }) => mail.source.type === "wake");
const cancel = (account, submissionId) => account.run("agents_cancel", { agentId: account.worker, submissionId });

/** The worker is in a turn. The orchestrator is on a host of its own, and is free unless it is said to be busy. */
function working({ busy = false } = {}) {
  const account = new Account();
  account.online();
  account.online("h2");
  const projectId = account.project("Ono");
  const orchestrator = account.open(projectId, "h2");
  const worker = account.open(projectId);
  account.promote(projectId, orchestrator);
  account.tick = 0;
  account.given.length = 0;
  if (!busy) account.ready(orchestrator);
  const turn = account.tell(worker, { type: "working" });
  return Object.assign(account, { projectId, orchestrator, worker, turn });
}

/** The orchestrator takes what was typed and is free for the next. */
function take(account, session = account.orchestrator) {
  account.answer(wakeOf(account).key, { type: "delivered" });
  account.ready(session);
}

/** As an agent that writes to its transcript all the time, so that it is not silent. */
function writes(account, minutes) {
  for (let n = 0; n < minutes; n += 10) {
    account.must({ type: "activity", host: "h", sessions: [{ session: account.worker, quietSeconds: 0 }] });
    account.pass(10);
  }
}

// ─── What is told ────────────────────────────────────────────────────────────

test("prompts that wait behind a turn for 20 minutes are told together, by ID, and once", () => {
  const account = working();
  account.prompt(account.worker, "verdict");
  account.pass(5);
  account.prompt(account.worker, "sign-off");
  account.pass(14);
  assert.deepEqual(account.given, []);
  account.pass(1);
  assert.deepEqual(account.given, [
    `[Supervision: waiting] h:${account.worker}\n2 prompts wait, the oldest for 20 minutes, now behind turn ${account.turn}: verdict, sign-off`,
  ]);
  take(account);
  assert.deepEqual(account.state.mailbox.map(({ source }) => source.type), ["prompt", "prompt"]);
  writes(account, 2 * HOUR);
  assert.equal(account.given.length, 1);
});

test("each of eight prompts during a turn of seven hours is told once", () => {
  const account = working();
  for (let n = 1; n <= 8; n++) {
    account.prompt(account.worker, `p${n}`);
    writes(account, 50);
    if (wakeOf(account)) take(account);
  }
  // Each text once, also if it was asked about again. The other notice is that the worker is still busy.
  const texts = [...new Set(account.given)];
  const named = texts.filter(text => text.startsWith("[Supervision: waiting]")).map(text => /: ([^:(]+?)(?: \(.*)?$/.exec(text)[1]);
  assert.deepEqual(texts.length - named.length, 1);
  assert.deepEqual(named, ["p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8"]);
});

test("a later prompt has a notice of its own, which counts those that were reported before", () => {
  const account = working();
  account.prompt(account.worker, "one");
  account.pass(20);
  take(account);
  account.prompt(account.worker, "two");
  account.must({ type: "activity", host: "h", sessions: [{ session: account.worker, quietSeconds: 0 }] });
  account.pass(20);
  assert.match(account.given[1], /\n1 prompt has waited for 20 minutes, now behind turn ev\d+: two \(1 more was reported before\)$/);
});

test("a prompt's text is in no notice", () => {
  const account = working();
  account.run("agents_prompt", { agentId: account.worker, requestId: "fix-1", text: "a secret" });
  account.pass(20);
  account.pass(10);
  assert.ok(account.given.length > 0);
  for (const text of account.given) {
    assert.doesNotMatch(text, /secret/);
    assert.match(text, /fix-1/);
  }
});

test("of many prompts ten are named and the rest counted, and a long ID is cut", () => {
  const account = working();
  account.prompt(account.worker, `long\n${"x".repeat(100)}`);
  for (let n = 1; n <= 12; n++) account.prompt(account.worker, `p${n}`);
  account.pass(20);
  const [head, line, ...rest] = account.given[0].split("\n");
  assert.equal(head, `[Supervision: waiting] h:${account.worker}`);
  assert.deepEqual(rest, []);
  assert.ok(line.startsWith("13 prompts wait, the oldest for 20 minutes, now behind "), line);
  assert.ok(line.endsWith(`: long ${"x".repeat(54)}…, p1, p2, p3, p4, p5, p6, p7, p8, p9 and 3 more`), line);
});

test("a worker that waits for a person says so", () => {
  const account = working();
  account.tell(account.worker, { type: "blocked", on: "permission", record: null });
  take(account);
  account.prompt(account.worker, "next");
  account.pass(20);
  assert.match(account.given[1], /1 prompt has waited for 20 minutes, now behind turn ev\d+, which waits for a person: next$/);
});

test("a worker that asks something outside of a turn is named as such", () => {
  const account = working();
  account.tell(account.worker, completed(account.turn));
  take(account);
  account.tell(account.worker, { type: "blocked", on: "permission", record: null });
  take(account);
  account.prompt(account.worker, "next");
  account.pass(20);
  assert.match(account.given.at(-1), /1 prompt has waited for 20 minutes, now behind a question, which waits for a person: next$/);
});

test("the workers whose prompts wait are told in one wake, and what does not fit in the next", () => {
  const account = working();
  const workers = [account.worker, ...Array.from({ length: 9 }, () => account.open(account.projectId))];
  for (const [n, worker] of workers.entries()) {
    if (n > 0) account.tell(worker, { type: "working" });
    account.prompt(worker, `p${n}`);
  }
  account.pass(20);
  assert.equal(account.given.length, 1);
  const [head, ...lines] = account.given[0].split("\n");
  assert.equal(head, "[Supervision: waiting] 10 agents");
  assert.deepEqual(lines.slice(0, 8).map(line => /^- waiting h:\S+: 1 prompt has waited .+: (p\d)$/.exec(line)?.[1]), ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7"]);
  assert.match(lines[8], /^\+2 more agents \(2 waiting\) in the next wake\./);
  take(account);
  assert.match(account.given[1], /^\[Supervision: waiting\] 2 agents\n.+: p8\n.+: p9$/);
  take(account);
  account.pass(5);
  assert.equal(account.given.length, 2);
});

test("a prompt to the orchestrator goes in before a notice that was due later, and after one that was due before", () => {
  const texts = wait => {
    const account = working({ busy: true });
    account.run("agents_unsupervise", { worker: account.worker });
    account.prompt(account.worker, "behind");
    account.pass(wait);
    account.prompt(account.orchestrator, "for-the-role");
    account.pass(30 - wait);
    account.ready(account.orchestrator);
    account.answer(account.state.inFlight.find(({ key }) => key.session === account.orchestrator).key, { type: "delivered" });
    account.ready(account.orchestrator);
    return account.given.map(text => text.split("]")[0]);
  };
  assert.deepEqual(texts(10), ["for-the-role", "[Supervision: waiting"]);
  assert.deepEqual(texts(25), ["[Supervision: waiting", "for-the-role"]);
});

// ─── Together with a silence ─────────────────────────────────────────────────

test("a notice of a silence has the number of prompts that wait and their IDs, and they are not told again", () => {
  const account = working();
  account.pass(15);
  account.prompt(account.worker, "verdict");
  account.prompt(account.worker, "sign-off");
  account.pass(15);
  assert.deepEqual(account.given, [
    `[Supervision: silent] h:${account.worker}\nnothing heard for 30 minutes in turn ${account.turn} (a long job or a hang). 2 prompts wait, the oldest for 15 minutes, now behind it: verdict, sign-off`,
  ]);
  take(account);
  assert.deepEqual(unread(account), []);
  account.pass(10 * HOUR);
  assert.equal(account.given.length, 1);
});

test("a notice of a worker that is still busy after three hours names every prompt that waits", () => {
  const account = working();
  account.prompt(account.worker, "early");
  account.pass(20);
  take(account);
  writes(account, 2 * HOUR + 30);
  account.prompt(account.worker, "late");
  writes(account, 10);
  assert.match(account.given.at(-1), /\nstill busy after 180 minutes in turn .+ \(a long job or a loop\)\. 2 prompts wait, the oldest for 180 minutes, now behind it: early, late$/);
});

test("a silence with nothing behind it is told as before", () => {
  const account = working();
  account.pass(30);
  assert.match(account.given[0], /\(a long job or a hang\)$/);
});

test("whoever supervises a worker by name hears of the prompts with its silence, and the role still has its own notice", () => {
  const account = working();
  const other = account.open(null, "h2");
  account.run("agents_unsupervise", { worker: account.worker });
  account.run("agents_supervise", { worker: account.worker, supervisor: other });
  account.ready(other);
  account.pass(25);
  account.prompt(account.worker, "next");
  account.pass(5);
  assert.match(account.given[0], /^\[Supervision: silent\].*\n.*1 prompt has waited for 5 minutes, now behind it: next$/);
  account.pass(15);
  assert.equal(notices(account).length, 1);
});

test("a young prompt is not told by itself after the silence that would have named it is over", () => {
  const ends = {
    "it asks a person": account => account.tell(account.worker, { type: "blocked", on: "permission", record: null }),
    "the next turn has begun": account => {
      account.tell(account.worker, completed(account.turn));
      account.tell(account.worker, { type: "working" });
    },
  };
  for (const [how, end] of Object.entries(ends)) {
    const account = working({ busy: true });
    account.pass(29.8);
    account.prompt(account.worker, "brand-new");
    account.pass(0.2);
    end(account);
    account.ready(account.orchestrator);
    assert.deepEqual(notices(account), [], how);
    take(account);
    account.pass(20);
    assert.equal(notices(account).length, 1, `${how}: it is told once it has waited for long`);
  }
});

test("a prompt that came while a silence waited to be read is told with it, and not again", () => {
  const account = working({ busy: true });
  account.pass(31);
  account.prompt(account.worker, "late-arrival");
  account.pass(1);
  account.ready(account.orchestrator);
  assert.match(account.given[0], /^\[Supervision: silent\].*\n.*1 prompt has waited for 1 minute, now behind it: late-arrival$/);
  take(account);
  account.pass(2 * HOUR);
  assert.equal(account.given.length, 1);
});

test("a prompt that came after a silence was sent is not told with it", () => {
  const account = working();
  account.pass(30);
  account.prompt(account.worker, "later");
  take(account);
  account.pass(20);
  assert.equal(notices(account).length, 1);
});

test("a silence that is told just after a reconnect says nothing of prompts, which can be over", () => {
  const account = working({ busy: true });
  account.prompt(account.worker, "next");
  account.pass(30);
  account.offline();
  reconnect(account);
  account.ready(account.orchestrator);
  assert.match(account.given[0], /^\[Supervision: silent\].*\n.* \(a long job or a hang\)$/);
  take(account);
  account.pass(1);
  assert.equal(notices(account).length, 1);
});

// ─── What waits behind a turn ────────────────────────────────────────────────

test("a prompt whose own turn has begun, while its answer is still out, does not wait", () => {
  const account = working();
  account.tell(account.worker, completed(account.turn));
  take(account);
  account.ready(account.worker);
  account.prompt(account.worker, "long-job");
  assert.equal(account.sent("deliver").length, 1);
  account.tell(account.worker, { type: "working" });
  account.pass(25);
  assert.deepEqual(notices(account), []);
});

test("a prompt that onod has refused because another turn was quicker does wait", () => {
  const account = working({ busy: true });
  account.ready(account.worker);
  account.prompt(account.worker, "next");
  const { key } = account.delivery();
  account.tell(account.worker, { type: "working" });
  account.busy(key, "working");
  account.pass(20);
  // The alarm of a stuck prompt has asked again, so onod says so again.
  assert.deepEqual(unread(account), []);
  account.busy(key, "working");
  assert.equal(unread(account).length, 1);
});

test("a refused prompt that is given up on just as the orchestrator becomes free is not told as waiting", () => {
  const account = working({ busy: true });
  account.ready(account.worker);
  account.prompt(account.worker, "next");
  const { key } = account.delivery();
  account.tell(account.worker, { type: "working" });
  account.busy(key, "working");
  account.pass(19);
  account.busy(key, "working");
  account.pass(1);
  account.busy(key, "working");
  account.run("agents_unsupervise", { worker: account.worker });
  // The orchestrator is quicker than the alarm.
  account.clock += DAY;
  account.ready(account.orchestrator);
  assert.equal(account.status("next"), "unconfirmed");
  assert.deepEqual(account.given.filter(text => /prompts? (wait|has waited)/.test(text)), []);
});

test("a prompt that was refused and is being typed after all does not wait behind its own turn", () => {
  const account = working();
  account.prompt(account.worker, "next");
  account.pass(19.95);
  account.ready(account.worker);
  const { key } = account.delivery();
  // Asked twice, onod was busy for the first and types it for the second.
  account.busy(key, "working");
  account.busy(key, "typing");
  account.tell(account.worker, { type: "working" });
  account.pass(0.1);
  assert.deepEqual([notices(account), unread(account)], [[], []]);
});

test("one short turn after the other does not hide a prompt that keeps waiting", () => {
  const account = working({ busy: true });
  account.prompt(account.worker, "patient");
  let { turn } = account;
  for (let n = 0; n < 4; n++) {
    account.pass(4);
    account.tell(account.worker, completed(turn));
    turn = account.tell(account.worker, { type: "working" });
  }
  account.pass(4);
  assert.equal(unread(account).length, 1);
});

test("a prompt that is stuck for another reason is no matter of the turn", () => {
  const account = working();
  account.prompt(account.worker, "next");
  account.offline();
  account.pass(25);
  assert.deepEqual(notices(account), []);
  assert.match(account.given[0], /^\[Supervision: stuck\]/);
});

test("a prompt to a worker that was given an immediate turn is not waiting", () => {
  const account = working();
  account.prompt(account.worker, "now", "turn");
  assert.equal(account.response.waitsBehind, null);
});

// ─── The answer to agents_prompt ─────────────────────────────────────────────

test("agents_prompt says whether the prompt waits behind a turn, and how many go first", () => {
  const account = working();
  const { worker, turn } = account;
  const asked = (id, delivery, to = worker) => {
    assert.ok(account.prompt(to, id, delivery));
    return account.response.waitsBehind;
  };
  assert.deepEqual(asked("one"), { turn, ahead: 0 });
  assert.deepEqual(asked("two"), { turn, ahead: 1 });
  assert.deepEqual(asked("urgent", "interrupt"), { turn, ahead: 0 });
  assert.deepEqual(asked("two"), { turn, ahead: 2 }, "a repeated request");
  const idle = account.open(account.projectId);
  account.ready(idle);
  assert.equal(asked("sent", undefined, idle), null);
  assert.equal(account.response.submission.status, "queued");
  assert.equal(asked("starting", undefined, account.open(account.projectId)), null);
  const busyBoss = account.tell(account.orchestrator, { type: "working" });
  assert.deepEqual(asked("role", undefined, account.orchestrator), { turn: busyBoss, ahead: 0 });
  account.offline();
  assert.equal(asked("offline"), null);
});

// ─── When it goes away ───────────────────────────────────────────────────────

test("a prompt that is delivered or cancelled just before the notice is not told", () => {
  for (const goes of [
    account => cancel(account, "next"),
    account => {
      account.tell(account.worker, completed(account.turn));
      account.ready(account.worker);
      account.answer(account.state.inFlight.find(({ mail }) => mail.source.type === "prompt").key, { type: "delivered" });
      account.tell(account.worker, { type: "working" });
    },
  ]) {
    const account = working({ busy: true });
    account.prompt(account.worker, "next");
    account.pass(19.9);
    goes(account);
    account.pass(5);
    assert.deepEqual(unread(account), []);
  }
});

test("a notice that waits for a busy orchestrator loses the prompts that are over, and says how it is when it is read", () => {
  const account = working({ busy: true });
  account.prompt(account.worker, "gone");
  account.prompt(account.worker, "stays");
  account.pass(20);
  assert.match(unread(account)[0], /: gone, stays$/);
  cancel(account, "gone");
  account.pass(5);
  account.ready(account.orchestrator);
  assert.deepEqual(account.given, [
    `[Supervision: waiting] h:${account.worker}\n1 prompt has waited for 25 minutes, now behind turn ${account.turn}: stays`,
  ]);
  const other = working({ busy: true });
  other.prompt(other.worker, "gone");
  other.pass(20);
  cancel(other, "gone");
  other.ready(other.orchestrator);
  assert.deepEqual(other.given, []);
});

test("between two turns nothing is told, until the prompt waits behind a turn again", () => {
  const account = working({ busy: true });
  account.run("agents_unsupervise", { worker: account.worker });
  account.prompt(account.worker, "patient");
  account.pass(20);
  account.tell(account.worker, completed(account.turn));
  account.ready(account.orchestrator);
  assert.deepEqual(account.given, []);
  const next = account.tell(account.worker, { type: "working" });
  assert.deepEqual(account.given, [
    `[Supervision: waiting] h:${account.worker}\n1 prompt has waited for 20 minutes, now behind turn ${next}: patient`,
  ]);
});

test("a wake that onod refused is not sent again as it was, and a late answer to it still counts", () => {
  const account = working();
  account.prompt(account.worker, "gone");
  account.prompt(account.worker, "stays");
  account.pass(20);
  const { key } = account.state.inFlight[0];
  account.busy(key, "working");
  cancel(account, "gone");
  account.pass(10);
  account.ready(account.orchestrator);
  assert.notEqual(wakeOf(account).key.message, key.message);
  assert.match(account.given.at(-1), /1 prompt has waited for 30 minutes, now behind (it|turn \S+): stays$/);
  // onod had typed the first after all.
  account.answer(key, { type: "delivered" });
  assert.deepEqual(unread(account), []);
});

test("a wake that onod refused still keeps the orchestrator's tab waiting", () => {
  const account = working();
  account.run("agents_unsupervise", { worker: account.worker });
  account.prompt(account.worker, "next");
  account.pass(20);
  assert.equal(waitsFor(account.state, account.orchestrator), true);
  account.busy(wakeOf(account).key, "composer");
  assert.equal(waitsFor(account.state, account.orchestrator), true);
  cancel(account, "next");
  assert.equal(waitsFor(account.state, account.orchestrator), false);
});

test("a prompt that was told is not told again after a person has had it sent once more", () => {
  const account = working();
  account.prompt(account.worker, "next");
  account.pass(20);
  take(account);
  account.tell(account.worker, completed(account.turn));
  take(account);
  account.ready(account.worker);
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  account.must({ type: "settle", settle: { ...key, action: "resend" } });
  account.tell(account.worker, { type: "working" });
  const { length } = notices(account);
  account.pass(1);
  assert.equal(account.status("next"), "queued");
  assert.equal(notices(account).length, length);
});

test("a wake that is read while a person decides about its prompt still counts once the prompt waits again", () => {
  const account = working({ busy: true });
  account.run("agents_unsupervise", { worker: account.worker });
  account.tell(account.worker, completed(account.turn));
  account.prompt(account.worker, "next");
  account.ready(account.worker);
  const { key } = account.delivery();
  account.tell(account.worker, { type: "working" });
  account.busy(key, "working");
  account.pass(20);
  account.busy(key, "working");
  account.ready(account.orchestrator);
  assert.equal(notices(account).length, 1);
  const { key: wake } = wakeOf(account);
  account.must({ type: "unresolved", key });
  account.answer(wake, { type: "delivered" });
  account.must({ type: "settle", settle: { ...key, action: "release" } });
  assert.equal(account.status("next"), "queued");
  assert.deepEqual(unread(account), []);
});

test("a notice without an answer is asked about again before a later prompt goes to the orchestrator", () => {
  const account = working();
  account.run("agents_unsupervise", { worker: account.worker });
  account.prompt(account.worker, "next");
  account.pass(20);
  const { key } = wakeOf(account);
  account.prompt(account.orchestrator, "for-the-role");
  const { length } = account.given;
  account.ready(account.orchestrator);
  assert.deepEqual(account.sent("deliver").map(({ delivery }) => delivery.attempt), [key.attempt]);
  assert.equal(account.given.length, length + 1);
  account.answer(key, { type: "delivered" });
  account.ready(account.orchestrator);
  assert.equal(account.given.at(-1), "for-the-role");
});

test("a prompt that is stuck and one that waits behind a turn are told in one wake, each by its own words", () => {
  const account = working({ busy: true });
  account.run("agents_unsupervise", { worker: account.worker });
  account.tell(account.worker, completed(account.turn));
  account.prompt(account.worker, "typed");
  account.ready(account.worker);
  account.must({ type: "unresolved", key: account.delivery().key });
  account.tell(account.worker, { type: "working" });
  account.prompt(account.worker, "behind");
  account.pass(20);
  account.ready(account.orchestrator);
  assert.match(account.given.at(-1), /^\[Supervision: stuck, waiting\] \S+\nprompt typed has been stuck for \d+ minutes: .+\n1 prompt has waited for 20 minutes, now behind turn \S+: behind$/);
});

test("a wake that is given up on is told once more, and then a person decides about it", () => {
  for (const action of ["read", "release"]) {
    const account = working();
    account.run("agents_unsupervise", { worker: account.worker });
    account.prompt(account.worker, "next");
    account.pass(20);
    for (let n = 0; n < 2; n++) {
      account.must({ type: "unresolved", key: wakeOf(account).key });
      if (n === 0) account.ready(account.orchestrator);
    }
    assert.match(account.given.at(-1), /^\[Supervision: waiting\] \S+ \(again\)\n1 prompt has waited/);
    assert.deepEqual(unread(account), []);
    const [{ key }] = account.state.unresolved;
    account.must({ type: "settle", settle: { ...key, action } });
    assert.equal(unread(account).length, action === "read" ? 0 : 1, action);
  }
});

test("while onod types a wake, the wake stays as it is", () => {
  const account = working();
  account.prompt(account.worker, "next");
  account.pass(20);
  const { key } = account.state.inFlight[0];
  account.busy(key, "typing");
  assert.deepEqual(wakeOf(account).key, key);
});

// ─── The role ────────────────────────────────────────────────────────────────

test("a vacant role hears of it once it is filled, and a successor is not told again", () => {
  const account = working({ busy: true });
  const next = account.open(account.projectId, "h2");
  const last = account.open(account.projectId, "h2");
  account.prompt(account.worker, "next");
  account.end(account.orchestrator);
  account.pass(25);
  assert.deepEqual(account.given, []);
  account.promote(account.projectId, next);
  account.ready(next);
  assert.match(account.given.at(-1), /1 prompt has waited for 25 minutes/);
  take(account, next);
  const { length } = account.given;
  account.run("projects_update", { projectId: account.projectId, silentAfterMinutes: null });
  account.promote(account.projectId, last);
  account.ready(last);
  account.pass(100);
  assert.equal(account.given.length, length);
});

test("a worker that gets the role hears nothing of itself, and whoever gets it next does", () => {
  const account = working({ busy: true });
  account.prompt(account.worker, "next");
  account.pass(20);
  account.promote(account.projectId, account.worker);
  assert.deepEqual([unread(account), unread(account, account.worker)], [[], []]);
  account.pass(5);
  assert.deepEqual([unread(account), unread(account, account.worker)], [[], []]);
  account.promote(account.projectId, account.orchestrator);
  assert.equal(unread(account).length, 1);
});

test("a wake that is taken after a handover is news for the successor, and no news once its reader has the role again", () => {
  const account = working();
  account.run("agents_unsupervise", { worker: account.worker });
  const next = account.open(account.projectId, "h2");
  account.prompt(account.worker, "next");
  account.pass(20);
  const { key } = wakeOf(account);
  account.promote(account.projectId, next);
  account.answer(key, { type: "delivered" });
  assert.equal(unread(account, next).length, 1);
  account.promote(account.projectId, account.orchestrator);
  assert.deepEqual(unread(account), []);
});

test("an archived project is quiet, and a worker that is moved is reported where it is now", () => {
  const account = working({ busy: true });
  account.prompt(account.worker, "next");
  account.pass(20);
  account.run("projects_update", { projectId: account.projectId, archived: true });
  assert.deepEqual(unread(account), []);
  account.pass(5);
  assert.deepEqual(unread(account), []);
  const other = account.project("Other");
  const boss = account.open(other, "h2");
  account.promote(other, boss);
  account.run("projects_move", { sessions: [account.worker], projectId: other });
  assert.deepEqual([unread(account).length, unread(account, boss).length], [0, 1]);
  account.run("projects_move", { sessions: [account.worker], projectId: null });
  account.pass(100);
  assert.deepEqual([unread(account), unread(account, boss)], [[], []]);
});

test("a worker that is being deleted is quiet, and if that fails its prompts are told", () => {
  const account = working({ busy: true });
  account.run("agents_unsupervise", { worker: account.worker });
  account.prompt(account.worker, "next");
  account.pass(20);
  account.run("agents_delete", { agentId: account.worker, mode: "archive" });
  assert.deepEqual([unread(account), mailOfRole(account)], [[], []]);
  const [request] = account.state.pendingHostCommands.keys();
  account.must({ type: "host_result", request, session: account.worker, result: { type: "failed", reason: "busy" } });
  assert.equal(unread(account).length, 1);
});

test("a notice is not stored, so an older ono-worker finds nothing that it does not know", () => {
  const account = working({ busy: true });
  account.run("agents_unsupervise", { worker: account.worker });
  account.prompt(account.worker, "next");
  account.pass(25);
  assert.equal(unread(account).length, 1);
  assert.deepEqual(mailOfRole(account), []);
});

test("notices do not keep prompts from the orchestrator", () => {
  const account = working({ busy: true });
  const second = account.open(account.projectId);
  account.tell(second, { type: "working" });
  for (let n = 0; n < 50; n++) assert.ok(account.prompt(n % 2 ? second : account.worker, `p${n}`));
  account.pass(20);
  assert.match(unread(account)[0], /^\[Supervision: waiting\] 2 agents\n.+ 25 prompts wait, .+\n.+ 25 prompts wait, /);
  assert.ok(account.prompt(account.orchestrator, "for-the-role"));
});

// ─── The clock ───────────────────────────────────────────────────────────────

test("after a reconnect a notice waits for a minute, so that onod can say what has happened since", () => {
  const account = working();
  account.prompt(account.worker, "next");
  account.pass(19.9);
  reconnect(account);
  account.pass(0.9);
  assert.deepEqual(account.given, []);
  account.pass(0.1);
  assert.equal(notices(account).length, 1);
});

test("a prompt from before this was built is told with the next alarm, by its age", () => {
  const account = working();
  account.prompt(account.worker, "old");
  account.clock += 5 * HOUR * 60_000;
  account.must({ type: "alarm" });
  assert.match(account.given[0], /1 prompt has waited for 300 minutes, now behind /);
});

test("nothing is remembered of a prompt that is over, or of a reconnect after a minute", () => {
  const account = working();
  const remembered = () => [account.state.toldWaits.size, account.state.catchingUp.size];
  assert.deepEqual(remembered(), [0, 2]);
  account.pass(1);
  account.prompt(account.worker, "next");
  assert.deepEqual(remembered(), [0, 0]);
  account.pass(20);
  assert.deepEqual(remembered(), [0, 0], "sent, and not read yet");
  take(account);
  assert.deepEqual(remembered(), [1, 0]);
  cancel(account, "next");
  assert.deepEqual(remembered(), [0, 0]);
});

test("the alarm for a prompt is asked for once, also if the orchestrator is busy when it comes", () => {
  const account = working({ busy: true });
  account.run("projects_update", { projectId: account.projectId, silentAfterMinutes: null });
  account.prompt(account.worker, "next");
  // Of the alarms that a prompt asks for in case it is stuck, none comes then.
  account.state = { ...account.state, stuck: new Map() };
  account.pass(2);
  account.prompt(account.worker, "another");
  const due = [18, 20].map(minutes => account.clock + minutes * 60_000);
  const alarms = [];
  while (account.clock < due[1] + 5 * 60_000) {
    account.clock = account.alarmAt;
    account.must({ type: "alarm" });
    alarms.push(account.clock);
  }
  assert.deepEqual(due.map(at => alarms.filter(other => other === at).length), [1, 1]);
});
