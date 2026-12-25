// One name for an agent and its tab: how a label is made and read, and who hears of a change.
import assert from "node:assert/strict";
import { test } from "node:test";
import { labelOf, readLabel, readRename } from "#otp/label";
import { Account } from "./helpers.mjs";

const points = (...codes) => String.fromCodePoint(...codes);
const JOIN = 0x200d;
const FIRE = "🔥";
const HEART = points(0x2764, 0xfe0f);
const FAMILY = points(0x1f468, JOIN, 0x1f469, JOIN, 0x1f467, JOIN, 0x1f466);
const GERMANY = points(0x1f1e9, 0x1f1ea);
/** RGI's longest: two people and their skin, with a kiss. */
const COUPLE = points(0x1f9d1, 0x1f3fb, JOIN, 0x2764, 0xfe0f, JOIN, 0x1f48b, JOIN, 0x1f9d1, 0x1f3fc);
const length = text => [...text].length;

test("a label is the emoji, a space and the name, or whichever there is", () => {
  assert.equal(labelOf({ name: "Fix login", emoji: FIRE }), `${FIRE} Fix login`);
  assert.equal(labelOf({ name: "Fix login", emoji: "" }), "Fix login");
  assert.equal(labelOf({ name: "", emoji: FIRE }), FIRE);
  assert.equal(labelOf({ name: "", emoji: "" }), null);
  assert.equal(labelOf({ name: " \t ", emoji: "" }), null);
});

test("a label has nothing that Rex refuses, and keeps its inner spaces", () => {
  assert.equal(labelOf({ name: " a\tb\nc  d ", emoji: "" }), "a b c  d");
  assert.equal(labelOf({ name: `half ${points(0xd83d)} pair`, emoji: "" }), "half   pair");
});

test("an emoji is read only as one emoji, a space and something else", () => {
  for (const emoji of [FIRE, HEART, FAMILY, GERMANY, COUPLE]) {
    assert.deepEqual(readLabel(`${emoji} Fix login`), { name: "Fix login", emoji });
  }
  for (const label of [
    FIRE, `${FIRE}Fix`, `${FIRE}  two spaces`, `${FIRE}${FIRE} two`, "1 one", "# x", `${points(0x2764)} text heart`, "Fix login",
  ]) assert.deepEqual(readLabel(label), { name: label, emoji: "" });
  assert.deepEqual(readLabel(null), { name: "", emoji: "" });
});

test("the label of what was read is the same label", () => {
  const parts = [FIRE, "a", " ", "1", HEART, points(0x2764), FAMILY, points(0x1f1e9), points(0x1f1ea), points(JOIN), points(0x20e3), points(0x301)];
  let tried = 0;
  const go = (text, depth) => {
    // Rex trims what it is given, and never holds an empty label.
    if (text !== "" && text === text.trim()) {
      assert.equal(labelOf(readLabel(text)), text);
      tried += 1;
    }
    if (depth > 0) for (const part of parts) go(text + part, depth - 1);
  };
  go("", 4);
  assert.ok(tried > 10_000);
  for (const label of ["x".repeat(128), `${FIRE} ${"x".repeat(126)}`, FIRE.repeat(128)]) assert.equal(labelOf(readLabel(label)), label);
});

test("a rename without an emoji keeps the agent's, and its tab gets that back", () => {
  const agent = { name: "Fix login", emoji: FIRE };
  for (const [typed, name, emoji, label] of [
    ["ono", "ono", FIRE, `${FIRE} ono`],
    // Another emoji replaces it, also if the space is forgotten or there are two.
    [`${HEART} ono`, "ono", HEART, `${HEART} ono`],
    [`${HEART}ono`, "ono", HEART, `${HEART} ono`],
    [`${FAMILY}  ono`, "ono", FAMILY, `${FAMILY} ono`],
    [`${FIRE}ono`, "ono", FIRE, `${FIRE} ono`],
    // Whoever leaves only an emoji has cleared the name.
    [FIRE, "", FIRE, FIRE],
    [HEART, "", HEART, HEART],
    ["1 one", "1 one", FIRE, `${FIRE} 1 one`],
    ["ono 🚀", "ono 🚀", FIRE, `${FIRE} ono 🚀`],
  ]) {
    const read = readRename(typed, agent);
    assert.deepEqual(read, { name, emoji }, typed);
    assert.equal(labelOf(read), label, typed);
    // So a label that ono has corrected is never corrected again.
    assert.deepEqual(readRename(label, read), read, typed);
  }
  assert.deepEqual(readRename(null, agent), { name: "", emoji: "" });
});

test("an agent's emoji is known in front of its name, whatever text it is", () => {
  const GEAR = points(0x2699);
  const PLAIN = points(0x2764);
  // The tools take any text of up to 16 code points for one.
  for (const emoji of [GEAR, PLAIN, "★", "✓", "WIP", "a b", FIRE + FIRE, FIRE + GEAR, HEART, " ", ` ${FIRE} `, "\t"]) {
    const agent = { name: "Old", emoji };
    const shown = labelOf({ name: "ono", emoji });
    assert.equal(labelOf(readRename(shown, agent)), shown, `${JSON.stringify(emoji)} was left alone`);
    assert.equal(readRename(shown, agent).name, "ono", JSON.stringify(emoji));
    for (const typed of ["ono", `${GEAR} ono`, `${GEAR}ono`, "WIPe", `${HEART} ono`, FIRE, GEAR, `${FIRE}  ono`]) {
      const read = readRename(typed, agent);
      const label = labelOf(read);
      assert.equal(labelOf(readRename(label, read)), label, JSON.stringify([emoji, typed]));
    }
  }
  assert.deepEqual(readRename(GEAR, { name: "Old", emoji: GEAR }), { name: "", emoji: GEAR });
  assert.deepEqual(readRename("WIPe", { name: "Old", emoji: "WIP" }), { name: "WIPe", emoji: "WIP" });
  // The same emoji, drawn as text or in color. The agent's stays, unless the other one is an emoji of its own.
  assert.deepEqual(readRename(`${PLAIN} ono`, { name: "Old", emoji: HEART }), { name: "ono", emoji: HEART });
  assert.deepEqual(readRename(`${HEART} ono`, { name: "Old", emoji: PLAIN }), { name: "ono", emoji: HEART });
  assert.equal(readRename(`${PLAIN} ono ${HEART}`, { name: "Old", emoji: HEART }).name, `ono ${HEART}`, "the name stays as typed");
  // One that shows nothing is none.
  assert.deepEqual(readRename(FIRE, { name: "Old", emoji: " " }), readLabel(FIRE));
});

test("an agent without an emoji is called what its tab says, as at an adoption", () => {
  for (const label of [null, "ono", FIRE, `${FIRE} ono`, `${FIRE}ono`, `${FIRE}  ono`]) {
    assert.deepEqual(readRename(label, { name: "Fix login", emoji: "" }), readLabel(label));
  }
});

test("the label that a rename ends with is read as the same label, however long", () => {
  for (const typed of ["x".repeat(128), `${"x".repeat(125)} yy`, FAMILY.repeat(18), `${HEART}${"x".repeat(126)}`, `a${points(0x301).repeat(127)}`]) {
    const label = labelOf(readRename(typed, { name: "", emoji: FIRE }));
    assert.ok(length(label) <= 128, typed);
    assert.equal(labelOf(readRename(label, { name: "", emoji: FIRE })), label);
  }
});

test("a label that is too long is cut between two graphemes, and has at most 128 code points", () => {
  assert.equal(labelOf({ name: "x".repeat(129), emoji: "" }), `${"x".repeat(127)}…`);
  // A family has 7 code points, so 18 of them are 126 and the next would not fit.
  assert.equal(labelOf({ name: FAMILY.repeat(20), emoji: "" }), `${FAMILY.repeat(18)}…`);
  assert.equal(labelOf({ name: `${"x".repeat(126)} yy`, emoji: "" }), `${"x".repeat(126)}…`);
  for (const part of [FAMILY, GERMANY, COUPLE, `e${points(0x301)}`]) {
    for (let before = 110; before <= 128; before += 1) {
      const label = labelOf({ name: "x".repeat(before) + part.repeat(20), emoji: FIRE });
      assert.ok(length(label) <= 128, String(length(label)));
      assert.match(label, new RegExp(`^${FIRE} x*(${part})*…$`, "u"));
    }
  }
});

// ─── Between ono-worker and onod ─────────────────────────────────────────────

const connect = (account, features = ["effort", "names"]) =>
  account.must({ type: "connection", host: { id: "h", online: true, features } });
/** One agent that runs on a host that knows names. */
function running(fields = { name: "Fix login", emoji: FIRE }) {
  const account = new Account();
  connect(account);
  assert.ok(account.run("agents_create", { idempotencyKey: "k", harness: "claude", workspace: "file://h/w", ...fields }));
  const [{ session, request, label }] = account.sent("host_command");
  account.must({ type: "host_result", request, session, result: { type: "ok" } });
  const agent = () => {
    const { name, emoji, renamesTaken } = account.state.sessions.get(session);
    return { name, emoji, renamesTaken };
  };
  const renamed = (count, text) => account.must({ type: "renamed", session, count, label: text });
  return { account, session, label, agent, renamed };
}

test("a new tab is asked for with the agent's label, and a wake with the one it had last", () => {
  const { account, session, label, renamed } = running();
  assert.equal(label, `${FIRE} Fix login`);
  assert.equal(running({}).label, null);
  renamed(1, "Theirs");
  account.end(session);
  assert.ok(account.run("agents_wake", { agentId: session }));
  assert.equal(account.sent("host_command")[0].label, `${FIRE} Theirs`);
  const woken = [...account.state.sessions.values()].at(-1);
  assert.equal(woken.renamesTaken, 0, "onod counts from the start in the new session");
});

test("agents_update tells onod, and an agent that has ended keeps its tab's label", () => {
  const { account, session } = running();
  assert.ok(account.run("agents_update", { agentId: session, name: "Review" }));
  assert.deepEqual(account.effects, [{ type: "name", session, label: `${FIRE} Review`, taken: 0 }]);
  account.end(session);
  assert.ok(account.run("agents_update", { agentId: session, name: "Later" }));
  assert.deepEqual(account.effects, []);
});

test("a person's rename is taken once, with its emoji, and always answered", () => {
  const { account, session, agent, renamed } = running();
  renamed(1, `${HEART} Theirs`);
  assert.deepEqual(agent(), { name: "Theirs", emoji: HEART, renamesTaken: 1 });
  assert.deepEqual(account.effects, [{ type: "name", session, label: `${HEART} Theirs`, taken: 1 }]);
  // The answer was lost, and the agent has another name by now.
  assert.ok(account.run("agents_update", { agentId: session, name: "Ours" }));
  renamed(1, `${HEART} Theirs`);
  assert.deepEqual(agent(), { name: "Ours", emoji: HEART, renamesTaken: 1 });
  assert.deepEqual(account.effects, [{ type: "name", session, label: `${HEART} Ours`, taken: 1 }]);
  renamed(3, null);
  assert.deepEqual(agent(), { name: "", emoji: "", renamesTaken: 3 });
  assert.deepEqual(account.effects, [{ type: "name", session, label: null, taken: 3 }]);
});

test("a person's rename without an emoji is answered with the label that the tab gets", () => {
  const { account, session, agent, renamed } = running();
  const answered = label => assert.deepEqual(account.effects, [{ type: "name", session, label, taken: agent().renamesTaken }]);
  renamed(1, "ono");
  assert.deepEqual(agent(), { name: "ono", emoji: FIRE, renamesTaken: 1 });
  answered(`${FIRE} ono`);
  // The answer was lost.
  renamed(1, "ono");
  assert.deepEqual(agent(), { name: "ono", emoji: FIRE, renamesTaken: 1 });
  answered(`${FIRE} ono`);
  // agents_update came first, so its emoji is the one that stays.
  assert.ok(account.run("agents_update", { agentId: session, name: "Ours", emoji: HEART }));
  renamed(2, "Theirs");
  assert.deepEqual(agent(), { name: "Theirs", emoji: HEART, renamesTaken: 2 });
  answered(`${HEART} Theirs`);
  // The emoji goes with the whole label, and does not come back by itself.
  renamed(3, null);
  answered(null);
  renamed(4, "ono");
  assert.deepEqual(agent(), { name: "ono", emoji: "", renamesTaken: 4 });
  answered("ono");
});

test("a rename since the list keeps the emoji that the adoption gave", () => {
  const account = new Account();
  connect(account, ["names", "adopt"]);
  account.must({ type: "found", host: "h", agents: [{ session: "s", harness: "claude", workspace: null, label: `${FIRE} Old` }] });
  assert.ok(account.run("agents_adopt", { host: "h", agentId: "s", emoji: HEART }));
  const [{ request }] = account.sent("host_command");
  account.must({ type: "host_result", request, session: "s", result: { type: "ok" } });
  account.must({ type: "renamed", session: "s", count: 1, label: "ono" });
  const { name, emoji } = account.state.sessions.get("s");
  assert.deepEqual({ name, emoji }, { name: "ono", emoji: HEART });
  assert.deepEqual(account.sent("name").map(({ label }) => label), [`${HEART} ono`]);
});

test("a rename of a session that is gone changes nothing", () => {
  const { account } = running();
  const before = account.state.sessions;
  account.must({ type: "renamed", session: "nobody", count: 1, label: "x" });
  assert.equal(account.state.sessions, before);
  assert.deepEqual(account.effects, []);
});

test("a connection starts with a hello, then each assignment and name, then what has no answer", () => {
  const { account, session } = running();
  assert.ok(account.run("agents_create", { idempotencyKey: "k2", harness: "claude", workspace: "file://h/w", name: "Second" }));
  account.offline();
  assert.ok(account.run("agents_update", { agentId: session, name: "Meanwhile" }));
  assert.deepEqual(account.effects, []);
  connect(account);
  assert.deepEqual(account.effects.map(({ type }) => type), ["hello", "assign", "name", "assign", "name", "host_command"]);
  assert.deepEqual(account.effects[0], { type: "hello", host: "h", features: ["names", "recovery", "adopt", "causes", "settle", "activity", "restart", "continued"], adopted: [] });
  assert.deepEqual(account.sent("name").map(({ label }) => label), [`${FIRE} Meanwhile`, "Second"]);
});

test("an onod that does not know names hears none of it, and keeps its agents", () => {
  const { account, session } = running();
  connect(account, ["effort"]);
  assert.deepEqual(account.effects.map(({ type }) => type), ["assign"]);
  assert.ok(account.run("agents_update", { agentId: session, name: "Ours" }));
  assert.deepEqual(account.effects, []);
  connect(account);
  assert.deepEqual(account.sent("name"), [{ type: "name", session, label: `${FIRE} Ours`, taken: 0 }]);
});
