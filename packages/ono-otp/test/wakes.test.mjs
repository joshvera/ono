// RFD 0004: one wake for many workers. The rules that specs/wake-batching.spock cannot state are here: texts, prompts, tabs and time.
import assert from "node:assert/strict";
import { test } from "node:test";
import { Account, completed, DAY } from "./helpers.mjs";

const MINUTES = 60;
const failed = (turn, outcome = "errored") => ({ ...completed(turn), outcome });
const lines = text => text.split("\n");

function crew(count, features) {
  const a = Account.team();
  if (features) a.online("h", features);
  a.crew = [a.worker, ...Array.from({ length: count - 1 }, () => a.open(a.projectId))];
  a.crew.forEach((agentId, at) => a.command({ name: "agents_update", args: { agentId, name: `n${at + 1}`, emoji: "🔧" } }));
  return a;
}
const label = (a, worker) => `🔧 n${a.crew.indexOf(worker) + 1} (h:${worker})`;
/** The orchestrator's tab is ready, and this is what it is sent. */
function wake(a, session = a.orchestrator) {
  a.ready(session);
  return a.delivery();
}
const confirm = (a, { key }) => a.answer(key, { type: "delivered" });
const giveUp = (a, { key }) => a.must({ type: "unresolved", key });
const settled = a => a.sent("settle").map(({ settle }) => settle.action);
/** Twice, so that a person has to decide. */
function undecided(a) {
  giveUp(a, wake(a));
  const second = wake(a);
  giveUp(a, second);
  return second;
}
const later = (a, seconds) => {
  a.clock += seconds * 1000;
  a.must({ type: "alarm" });
};
const eventsIn = a => a.state.mailbox.flatMap(({ source }) => source.lines?.map(({ eventId }) => eventId) ?? [source.eventId]);

// ─── The text ────────────────────────────────────────────────────────────────

test("a wake about one worker has a line for each signal, and one about several a line for each worker", () => {
  const a = crew(3);
  const [one, two, three] = a.crew;
  a.tell(one, completed(`${one}:3`));
  a.tell(one, completed(`${one}:4`));
  const alone = wake(a);
  assert.deepEqual(lines(alone.text), [`[Supervision: completed] ${label(a, one)}`, "turn 3 completed", "turn 4 completed"]);
  confirm(a, alone);

  a.tell(one, completed(`${one}:5`));
  a.tell(one, completed(`${one}:6`));
  a.tell(two, completed(`${two}:7`));
  a.tell(two, failed(`${two}:8`));
  a.tell(three, { type: "blocked", on: "permission", record: null });
  const { text } = wake(a);
  assert.deepEqual(lines(text), [
    "[Supervision: blocked, failed, completed] 3 agents",
    `- blocked ${label(a, three)}: waiting for a person: permission`,
    `- failed ${label(a, two)}: turn 7 completed; turn 8 failed with an error`,
    `- completed ${label(a, one)}: turns 5, 6 completed`,
  ]);
});

test("twenty workers that finish cost three wakes, and what is only counted is told in the next", () => {
  const a = crew(20);
  for (const worker of a.crew) a.tell(worker, completed(`${worker}:1`));
  const texts = [];
  for (let left = 20; left > 0; left = a.state.mailbox.length) {
    const next = wake(a);
    texts.push(next.text);
    confirm(a, next);
  }
  assert.deepEqual(texts.map(text => lines(text).filter(line => line.startsWith("- ")).length), [8, 8, 4]);
  assert.match(texts[0], /^\[Supervision: completed\] 20 agents\n/);
  assert.match(texts[0], /\n\+12 more agents \(12 completed\) in the next wake\. agents_list shows who is idle or blocked now\.$/);
  assert.doesNotMatch(texts[2], /more/);
  for (const worker of a.crew) assert.equal(texts.filter(text => text.includes(worker)).length, 1);
});

test("the text stays within its limit with long names, and a failure is told even behind twenty completions", () => {
  const a = crew(8);
  for (const agentId of a.crew) a.command({ name: "agents_update", args: { agentId, name: "a long name ".repeat(10).trim() } });
  for (const worker of a.crew) {
    for (let turn = 1; turn <= 20; turn++) a.tell(worker, completed(`${worker}:${turn}000000`));
    a.tell(worker, failed(`${worker}:21000000`));
  }
  let told = 0;
  while (a.state.mailbox.length) {
    const next = wake(a);
    const shown = lines(next.text).filter(line => line.startsWith("- ") || /^turn/.test(line));
    assert.ok(next.text.length <= 1_500 || shown.length === 1, `${next.text.length} characters for ${shown.length} workers`);
    assert.match(next.text, /turn 21000000 failed with an error/);
    assert.match(next.text, /…/);
    told += next.text.match(/failed with an error/g).length;
    confirm(a, next);
  }
  assert.equal(told, 8);
});

test("the reason of a block is cut, and the text goes in even if nothing else fits", () => {
  const a = crew(1);
  a.tell(a.worker, { type: "blocked", on: "x".repeat(5_000), record: null });
  const { text } = wake(a);
  assert.ok(text.length < 400, `${text.length} characters`);
  assert.match(text, /x…$/);
});

test("a wake keeps the name that a worker had when it signaled", () => {
  const a = crew(2);
  a.tell(a.worker, failed("t"));
  a.command({ name: "agents_update", args: { agentId: a.worker, name: "renamed" } });
  assert.equal(lines(wake(a).text)[0], `[Supervision: failed] ${label(a, a.worker)}`);
});

// ─── Prompts ─────────────────────────────────────────────────────────────────

test("a prompt between signals goes between their wakes", () => {
  const a = crew(2);
  a.tell(a.crew[0], completed("one"));
  a.prompt(a.orchestrator, "in between");
  a.tell(a.crew[1], completed("two"));
  const texts = [];
  for (let n = 0; n < 3; n++) {
    const next = wake(a);
    texts.push(next.text);
    confirm(a, next);
  }
  assert.match(texts[0], /turn one completed$/);
  assert.equal(texts[1], "in between");
  assert.match(texts[2], /turn two completed$/);
});

test("a prompt does not wait behind a failure that is held", () => {
  const a = crew(1);
  a.tell(a.worker, failed("one"));
  confirm(a, wake(a));
  a.tell(a.worker, failed("two"));
  a.ready(a.orchestrator);
  assert.deepEqual(a.sent("deliver"), [], "a repeat wakes nobody");
  a.prompt(a.orchestrator, "work");
  assert.equal(a.delivery().text, "work");
  assert.equal(a.state.mailbox.filter(({ source }) => source.type === "signal").length, 1);
});

test("a prompt does not wait behind signals that a person has to decide about", () => {
  const a = crew(2);
  a.tell(a.crew[0], completed("one"));
  undecided(a);
  a.prompt(a.orchestrator, "work");
  assert.equal(wake(a).text, "work");
});

test("a prompt for the role that was tried on the old holder is a new attempt for the next", () => {
  const a = crew(1);
  const next = a.open(a.projectId);
  a.prompt(a.orchestrator, "work");
  const first = wake(a);
  a.promote(a.projectId, next);
  const second = wake(a, next);
  assert.equal(second.key.session, next);
  assert.equal(second.key.message, first.key.message);
  assert.notEqual(second.key.attempt, first.key.attempt);
});

// ─── Answers ─────────────────────────────────────────────────────────────────

test("asked again, an open wake has the same text, whatever has come since", () => {
  const a = crew(2);
  a.tell(a.crew[0], completed("one"));
  const first = wake(a);
  a.tell(a.crew[0], completed("two"));
  a.tell(a.crew[1], completed("three"));
  assert.deepEqual(wake(a), first);
  a.busy(first.key, "working");
  assert.deepEqual(wake(a), first);
  confirm(a, first);
  const second = wake(a);
  assert.match(second.text, /turn two completed/);
  assert.match(second.text, /turn three completed/);
  assert.doesNotMatch(second.text, /turn one/);
});

test("a wake is given up on after a day without an answer", () => {
  const a = crew(1);
  a.tell(a.worker, completed("one"));
  const first = wake(a);
  later(a, DAY / 1000);
  assert.deepEqual(settled(a), ["release"]);
  assert.match(wake(a).text, /\(again\)/);
  assert.notEqual(a.delivery().key.message, first.key.message);
});

test("onod is told to release the first try and not the second, and read frees the tab", () => {
  const a = crew(1);
  a.tell(a.worker, completed("one"));
  giveUp(a, wake(a));
  assert.deepEqual(settled(a), ["release"]);
  assert.deepEqual(a.state.unresolved, []);
  const second = wake(a);
  assert.match(second.text, /^\[Supervision: completed\] .* \(again\)\nturn one completed$/);
  giveUp(a, second);
  assert.deepEqual(settled(a), [], "a tab that was released is dirty, and read does not free that");
  assert.equal(a.state.unresolved.length, 1);
  assert.equal(a.state.mailbox.length, 1);
  a.must({ type: "settle", settle: { ...second.key, action: "read" } });
  assert.deepEqual(settled(a), ["read"]);
  assert.deepEqual([a.state.unresolved, a.state.mailbox, a.state.past], [[], [], []]);
});

test("a person sends an undecided wake again: the same message and text, and what was seen", () => {
  const a = crew(1, ["recovery"]);
  a.tell(a.worker, completed("one"));
  const second = undecided(a);
  a.must({ type: "settle", settle: { ...second.key, action: "resend", seen: 7 } });
  const third = wake(a);
  assert.deepEqual([third.key.message, third.text], [second.key.message, second.text]);
  assert.notEqual(third.key.attempt, second.key.attempt);
  assert.equal(a.sent("deliver")[0].delivery.seen, 7);
  giveUp(a, third);
  assert.equal(a.state.unresolved.length, 1, "a person is asked again");
  a.must({ type: "settle", settle: { ...third.key, action: "release" } });
  assert.doesNotMatch(wake(a).text, /\(again\)/);
});

test("the late prompt of the first try ends the decision about the second", () => {
  const a = crew(1);
  a.tell(a.worker, completed("one"));
  const first = wake(a);
  giveUp(a, first);
  giveUp(a, wake(a));
  a.must({ type: "taken", key: first.key });
  assert.deepEqual([a.state.unresolved, a.state.mailbox, a.state.past], [[], [], []]);
  assert.deepEqual(settled(a), ["release"], "the tab still has the second");
});

test("a block that is over stays with the person, whose answer frees the tab", () => {
  const a = crew(1);
  a.tell(a.worker, { type: "blocked", on: "permission", record: null });
  const { key } = undecided(a);
  a.tell(a.worker, { type: "unblocked", record: null });
  assert.deepEqual(a.state.mailbox, []);
  assert.equal(a.state.unresolved.length, 1);
  a.must({ type: "settle", settle: { ...key, action: "read" } });
  assert.deepEqual(settled(a), ["read"]);
});

test("new signals are never told with those of a second try, and the more urgent wake goes first", () => {
  const a = crew(2);
  const [one, two] = a.crew;
  a.tell(one, completed("old"));
  giveUp(a, wake(a));
  a.tell(two, { type: "blocked", on: "permission", record: null });
  const urgent = wake(a);
  assert.match(urgent.text, /permission\n\+1 more agent \(1 completed\) in the next wake/);
  assert.doesNotMatch(urgent.text, /\(again\)|old/);
  confirm(a, urgent);
  assert.match(wake(a).text, /\(again\)\nturn old completed$/);
});

// ─── Who reads ───────────────────────────────────────────────────────────────

test("after a handover, an answer settles what is for the session by name and not what is for the role", () => {
  const a = crew(1);
  const next = a.open(a.projectId);
  const loner = a.open(null);
  a.command({ name: "agents_supervise", args: { worker: loner, supervisor: a.orchestrator } });
  const forRole = a.tell(a.worker, completed("role"));
  a.tell(loner, completed("name"));
  const both = wake(a);
  assert.match(both.text, /2 agents/);
  a.promote(a.projectId, next);
  confirm(a, both);
  assert.deepEqual(eventsIn(a), [forRole]);
  const other = wake(a, next);
  assert.match(other.text, /turn role completed$/);
  assert.doesNotMatch(other.text, /again/);
  a.promote(a.projectId, a.orchestrator);
  assert.deepEqual(a.state.mailbox, [], "it had this already");
});

test("a handover takes the role's signals from a person's decision and leaves the others", () => {
  const a = crew(1);
  const next = a.open(a.projectId);
  const loner = a.open(null);
  a.command({ name: "agents_supervise", args: { worker: loner, supervisor: a.orchestrator } });
  a.tell(a.worker, completed("role"));
  const byName = a.tell(loner, completed("name"));
  undecided(a);
  a.promote(a.projectId, next);
  assert.deepEqual(a.state.unresolved.map(({ mail }) => mail.source.events), [[byName]]);
  assert.deepEqual(settled(a), []);
  assert.match(wake(a, next).text, /\nturn role completed$/);
});

test("an event that one session gets through the role and by name is told once, and settled as one", () => {
  const a = crew(1);
  const next = a.open(a.projectId);
  a.command({ name: "agents_supervise", args: { worker: a.worker, supervisor: next } });
  a.tell(a.worker, completed("one"));
  a.promote(a.projectId, next);
  assert.equal(a.state.mailbox.length, 2);
  const { key, text } = wake(a, next);
  assert.equal(text.match(/turn one/g).length, 1);
  confirm(a, { key });
  assert.deepEqual(a.state.mailbox, []);
});

// ─── Runs of failures ────────────────────────────────────────────────────────

test("a worker that keeps failing wakes its orchestrator once, and again when the window ends", () => {
  const a = crew(1);
  a.tell(a.worker, failed("1"));
  confirm(a, wake(a));
  a.ready(a.orchestrator);
  const [window] = a.state.windows.values();
  for (let turn = 2; turn <= 15; turn++) {
    a.tell(a.worker, failed(String(turn)));
    assert.deepEqual(a.sent("deliver"), []);
  }
  assert.equal(a.state.mailbox.length, 1);
  assert.equal(a.state.mailbox[0].source.lines.length, 2, "only the first and the last are kept");
  later(a, 14 * MINUTES);
  assert.deepEqual(a.sent("deliver"), []);
  assert.ok(a.sent("alarm").some(({ at }) => at === window.until), "an alarm is asked for");
  later(a, 1 * MINUTES);
  assert.match(a.delivery().text, /\n14 turns failed with an error, from turn 2 to turn 15$/);
  confirm(a, a.delivery());
  a.ready(a.orchestrator);
  a.tell(a.worker, failed("16"));
  assert.deepEqual(a.sent("deliver"), [], "a repeat that was told opens the window again");
});

test("a held failure comes along with other news", () => {
  const a = crew(2);
  const [one, two] = a.crew;
  a.tell(one, failed("1"));
  confirm(a, wake(a));
  a.tell(one, failed("2"));
  a.tell(two, completed("3"));
  const { text } = wake(a);
  assert.deepEqual(lines(text).slice(1), [
    `- completed ${label(a, two)}: turn 3 completed`, `- failed ${label(a, one)}: turn 2 failed with an error`,
  ]);
});

test("a repeat does not join one that an open wake names", () => {
  const a = crew(1);
  for (const turn of ["1", "2", "3"]) a.tell(a.worker, failed(turn));
  const open = wake(a);
  assert.match(open.text, /\nturn 1 failed with an error\n2 turns failed with an error, from turn 2 to turn 3$/);
  a.tell(a.worker, failed("4"));
  assert.deepEqual(a.state.mailbox.map(({ source }) => source.run.repeats), [0, 2, 1]);
  confirm(a, open);
  assert.deepEqual(a.state.mailbox.map(({ source }) => source.run.repeats), [1]);
});

for (const [what, change] of [
  ["another outcome", a => a.tell(a.worker, failed("2", "interrupted"))],
  ["a completion between them", a => { a.tell(a.worker, completed("between")); a.tell(a.worker, failed("2")); }],
  ["a crash", a => a.end(a.worker, "crashed")],
  ["subagents whose end is unknown", a => {
    a.tell(a.worker, { type: "subagents_ended", turn: "1", outcome: "unknown" });
  }],
]) {
  test(`${what} wakes the orchestrator inside the window`, () => {
    const a = crew(1);
    a.tell(a.worker, { ...failed("1"), subagents: 1 });
    confirm(a, wake(a));
    change(a);
    a.ready(a.orchestrator);
    assert.equal(a.sent("deliver").length, 1);
  });
}

test("a failure of a prompted turn is told at once, also if the link is lost", () => {
  for (const isLinked of [true, false]) {
    const a = crew(1);
    a.tell(a.worker, failed("1"));
    confirm(a, wake(a));
    a.prompt(a.worker, "try again");
    const { key } = wake(a, a.worker);
    const turn = a.tell(a.worker, { type: "working" });
    if (isLinked) a.must({ type: "turn_linked", key, turn });
    else a.answer(key, { type: "delivered" });
    a.tell(a.worker, failed(turn));
    assert.equal(wake(a).key.session, a.orchestrator, `linked: ${isLinked}`);
  }
});

test("after a lost link, only the turn that may have taken the prompt begins a run", () => {
  const a = crew(1);
  a.prompt(a.worker, "go");
  a.answer(wake(a, a.worker).key, { type: "delivered" });
  for (let n = 0; n < 3; n++) a.tell(a.worker, failed(a.tell(a.worker, { type: "working" })));
  assert.deepEqual(a.state.mailbox.map(({ source }) => source.run.repeats), [0, 2]);
  assert.equal(a.state.doubts.size, 0);
  assert.equal(a.state.unplaced.size, 1, "superviseOnce still waits for the link");
});

test("a prompt that onod refused does not begin a run, and one that it is typing may", () => {
  for (const [state, repeats] of [["working", [0, 1]], ["typing", [0, 0]]]) {
    const a = crew(1);
    a.tell(a.worker, failed("1"));
    a.prompt(a.worker, "go");
    a.busy(wake(a, a.worker).key, state);
    a.tell(a.worker, failed("2"));
    assert.deepEqual(a.state.mailbox.filter(({ source }) => source.type === "signal").map(({ source }) => source.run.repeats), repeats, state);
  }
});

test("a new orchestrator is told of a failure that was held from the old one", () => {
  const a = crew(1);
  const next = a.open(a.projectId);
  a.tell(a.worker, failed("1"));
  confirm(a, wake(a));
  a.tell(a.worker, failed("2"));
  a.promote(a.projectId, next);
  assert.match(wake(a, next).text, /turn 2 failed/);
});

// ─── Deleted workers ─────────────────────────────────────────────────────────

for (const mode of ["archive", "erase"]) {
  const remove = (a, result) => {
    a.command({ name: "agents_delete", args: { agentId: a.worker, mode } });
    for (const { request } of a.sent("host_command")) a.must({ type: "host_result", request, session: a.worker, result });
  };
  const waits = a => {
    a.tell(a.worker, completed("done"));
    return a.tell(a.worker, failed("bad"));
  };

  test(`${mode} drops the completions of a worker that has ended, and keeps its failure`, () => {
    const a = crew(1);
    const failure = waits(a);
    a.end(a.worker);
    remove(a, { type: "ok" });
    assert.deepEqual(eventsIn(a), [failure]);
    const { text } = wake(a);
    assert.equal(lines(text)[0], `[Supervision: failed] ${label(a, a.worker)}`);
    assert.doesNotMatch(text, /done/);
  });

  test(`${mode} of a live worker tells no completion, and drops it when the session has ended`, () => {
    const a = crew(1);
    const failure = waits(a);
    remove(a, { type: "ok" });
    assert.equal(eventsIn(a).length, 2, "the session has not ended");
    const open = wake(a);
    assert.doesNotMatch(open.text, /done/);
    a.end(a.worker);
    assert.deepEqual(eventsIn(a), [failure]);
    confirm(a, open);
    assert.deepEqual(a.state.mailbox, []);
  });

  test(`${mode} that fails leaves the completions to be told`, () => {
    const a = crew(1);
    a.tell(a.worker, completed("done"));
    a.ready(a.crew[0]);
    a.command({ name: "agents_delete", args: { agentId: a.worker, mode } });
    const [{ request }] = a.sent("host_command");
    a.ready(a.orchestrator);
    assert.deepEqual(a.sent("deliver"), []);
    a.must({ type: "host_result", request, session: a.worker, result: { type: "failed", code: "busy", message: "busy" } });
    assert.match(a.delivery().text, /turn done completed$/);
  });

  test(`${mode} leaves an open wake alone, and does not tell its completions again`, () => {
    const a = crew(1);
    a.tell(a.worker, completed("done"));
    const open = wake(a);
    remove(a, { type: "ok" });
    a.end(a.worker);
    assert.equal(a.state.mailbox.length, 1);
    giveUp(a, open);
    assert.deepEqual([a.state.mailbox, a.state.past], [[], []]);
  });
}
