// `ono settle` for a prompt that nobody could confirm: onod asks for a person, over its own connection.
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseHostMessage } from "../src/protocol.ts";
import { eventually, got, quiet, team, tokenOf } from "./support/worker.mjs";

let requests = 0;
async function ask(onod, message, answer) {
  const request = `settle-${++requests}`;
  onod.say({ ...message, request });
  return eventually(() => onod.heard.find(heard => heard.type === answer && heard.request === request), answer);
}
const listOf = async (onod, session) => (await ask(onod, { type: "ask_unresolved", session }, "unresolved_list")).prompts;
const decide = async (onod, { key, seen }, action) =>
  (await ask(onod, { type: "decide", decision: { ...key, action, seen } }, "decide_result")).error;

/** onod dies after the paste, so it cannot say whether the agent has this prompt. */
async function unconfirmed(t, workers = 1) {
  const all = await team(t, workers);
  const { worker: cloud, onod, crew: [tab], prompt } = all;
  tab.takes = false;
  await prompt(tab, "build it");
  await eventually(() => tab.pasted.length === 1, "the paste");
  onod.crash();
  await cloud.connect(onod);
  await eventually(async () => (await cloud.view()).unresolved.length === 1, "the question to a person");
  tab.takes = true;
  return { ...all, tab };
}
/** The tab is held until its composer is empty. */
async function clear(cloud) {
  const [{ clear }] = await eventually(async () => {
    const { uncleared } = await cloud.view();
    return uncleared.length === 1 && uncleared;
  }, "the held tab");
  assert.deepEqual(await cloud.post("/api/clear", clear), [200]);
}

test("onod is told what there is to decide about a session, as ono-web shows it", async t => {
  const { worker: cloud, onod, boss, tab } = await unconfirmed(t);
  const { unresolved } = await cloud.view();
  const prompts = await listOf(onod, tab.session);
  assert.deepEqual(prompts, unresolved);
  assert.deepEqual([prompts[0].text, prompts[0].from, prompts[0].key.session], ["build it", { type: "prompt" }, tab.session]);
  assert.deepEqual(await listOf(onod, boss.session), []);
  assert.equal(await listOf(onod, "nobody"), null);
});

for (const [action, isTypedAgain] of [["read", false], ["resend", true], ["release", true]]) {
  test(`a person's ${action} through onod does what it does in ono-web, once`, async t => {
    const { worker: cloud, onod, tab, prompt } = await unconfirmed(t);
    const closes = [...onod.closes];
    const [open] = await listOf(onod, tab.session);
    assert.equal(await decide(onod, open, action), null);
    assert.deepEqual(await listOf(onod, tab.session), []);
    assert.match(await decide(onod, open, action), /any more/, "an approval that is used again changes nothing");
    if (isTypedAgain) {
      await clear(cloud);
      // For its own session, release is no way to get rid of a prompt.
      await got(tab, "build it", "build it");
      assert.notEqual(tab.pasted[1].attempt, open.key.attempt);
    } else {
      await quiet();
      if ((await cloud.view()).uncleared.length > 0) await clear(cloud);
      await prompt(tab, "next");
      await got(tab, "build it", "next");
    }
    assert.deepEqual(onod.closes, closes, "the connection of the decision holds");
  });
}

test("a host decides only about its own sessions, and an agent's token about none", async t => {
  const { worker: cloud, onod, tab } = await unconfirmed(t);
  const linux = await cloud.host("linux");
  const [open] = await listOf(onod, tab.session);
  assert.equal(await listOf(linux, tab.session), null);
  assert.match(await decide(linux, open, "read"), /no such session/);
  assert.deepEqual(linux.closes, [], "a mistyped session is no reason to close the connection");
  for (const token of [tokenOf("vera", "mcp"), tokenOf("vera", "host", "mac")]) {
    assert.deepEqual(await cloud.post("/api/settle", { ...open.key, action: "read" }, token), [403, "forbidden"]);
  }
  const { result: { tools } } = await cloud.rpc("tools/list", {});
  assert.deepEqual(tools.filter(({ name }) => /settle|decide|unresolved/.test(name)), []);
  assert.deepEqual(await listOf(onod, tab.session), [open], "nothing has changed");
});

test("the messages of a decision are read strictly", () => {
  const read = message => parseHostMessage(JSON.stringify(message));
  const decision = { message: "m", session: "s", attempt: "a", action: "read", seen: 7 };
  assert.deepEqual(read({ type: "decide", request: "r", decision }), { type: "decide", request: "r", decision });
  assert.deepEqual(read({ type: "ask_unresolved", request: "r", session: "s" }), { type: "ask_unresolved", request: "r", session: "s" });
  for (const message of [
    { type: "ask_unresolved", request: "r" },
    { type: "decide", request: "r" },
    { type: "decide", decision },
    { type: "decide", request: "r", decision: { ...decision, action: "retry" } },
    { type: "decide", request: "r", decision: { ...decision, seen: -1 } },
    { type: "decide", request: "r", decision: { ...decision, attempt: null } },
  ]) assert.throws(() => read(message), JSON.stringify(message));
});
