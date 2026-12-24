// Taking over an agent that a person started, over real connections and with its real storage.
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseHostMessage } from "../src/protocol.ts";
import { acknowledged, eventually, got, quiet, signals, team, Worker } from "./support/worker.mjs";

const offered = async cloud => (await cloud.tool("agents_adoptable")).hosts.flatMap(({ agents }) => agents);
const isOffered = (cloud, session) => eventually(async () =>
  (await offered(cloud)).find(({ id }) => id.endsWith(`:${session}`)), `${session} on the list`);
const agentOf = async (cloud, tab) => (await cloud.tool("agents_get", { agentId: tab.agentId })).agent;

/** What `ono adopt` is told. */
async function ask(onod, session, fields = {}) {
  const request = `ask-${onod.heard.length}`;
  onod.say({ type: "adopt", request, session, name: null, emoji: null, ...fields });
  return (await eventually(() => onod.heard.find(message => message.type === "adopt_result" && message.request === request))).error;
}

test("an agent that a person started is listed, adopted as it is, and then like any other", async t => {
  const { worker: cloud, onod, project, boss, prompt } = await team(t, 0);
  const tab = onod.start("s1", "🔥 Fix login");
  tab.work();
  assert.deepEqual(await isOffered(cloud, "s1"),
    { id: "mac:s1", harness: "claude-code", name: "Fix login", emoji: "🔥", workspace: "file://mac/w" });
  assert.deepEqual((await cloud.view()).adoptable,
    [{ agentId: "mac:s1", host: "mac", harness: "claude", workspace: "file://mac/w", name: "Fix login", emoji: "🔥" }]);
  const { adopted, agent, supervision } = await cloud.tool("agents_adopt", { agentId: "mac:s1", projectId: project.id });
  assert.deepEqual([adopted, agent.name, agent.emoji, agent.status], [true, "Fix login", "🔥", "working"]);
  assert.ok(supervision);
  assert.deepEqual(tab.texts, [], "nothing is typed");
  assert.deepEqual(await offered(cloud), []);
  // The turn that was open at the line, and none before.
  tab.finish();
  await got(boss, "completed");
  await prompt(tab, "go on");
  await got(tab, "go on");
  assert.equal((await cloud.tool("agents_adopt", { agentId: "mac:s1", projectId: project.id })).adopted, false);
});

test("an adoption with a name renames the tab, and with the role it gets the role's mail", async t => {
  const { worker: cloud, onod, project, boss, crew: [worker], works } = await team(t);
  boss.end();
  await works(worker);
  worker.finish();
  await acknowledged(onod);
  const tab = onod.start("s1", "🔥 Fix login");
  tab.ready();
  await isOffered(cloud, "s1");
  await cloud.tool("agents_adopt", { agentId: "mac:s1", projectId: project.id, orchestrator: true, name: "lead" });
  assert.equal(tab.label, "🔥 lead");
  await got(tab, "completed");
  assert.equal(tab.pasted[0].role, "orchestrator");
});

test("an agent that quits before the command costs no role, and the caller is told", async t => {
  const { worker: cloud, onod, project, boss } = await team(t, 0);
  boss.end();
  await acknowledged(onod);
  const tab = onod.start("s1");
  await isOffered(cloud, "s1");
  // The list that says so is still on its way.
  tab.ended = true;
  assert.equal(await cloud.refused("agents_adopt", { agentId: "mac:s1", projectId: project.id, orchestrator: true }), "agentUnavailable");
  const { projects, sessions } = await cloud.view();
  assert.equal(projects[0].orchestrator, null);
  assert.equal(sessions.some(({ id }) => id === "s1"), false);
});

for (const isDrawn of [false, true]) {
  test(`the connection breaks ${isDrawn ? "after" : "before"} the line, and nothing after it is lost`, async t => {
    const { worker: cloud, onod, project, boss } = await team(t, 0);
    const tab = onod.start("s1");
    tab.work();
    await isOffered(cloud, "s1");
    if (isDrawn) onod.breakBeforeAnswering = ({ command }) => command?.name === "agents_adopt";
    else onod.answers = false;
    // Its caller goes away with the worker, so nobody waits for this answer.
    void cloud.rpc("tools/call", { name: "agents_adopt", arguments: { agentId: "mac:s1", projectId: project.id } }).catch(() => null);
    await eventually(() => onod.heard.some(({ command }) => command?.name === "agents_adopt"));
    assert.equal((await agentOf(cloud, tab)).status, "starting");
    onod.disconnect();
    if (!isDrawn) tab.finish();
    await cloud.restart();
    onod.answers = true;
    await cloud.connect(onod);
    await eventually(async () => (await agentOf(cloud, tab)).status === (isDrawn ? "working" : "idle"), "the answer");
    if (isDrawn) tab.finish();
    else {
      await quiet();
      assert.deepEqual(signals(boss), [], "a turn from before the line wakes nobody");
      tab.work();
      tab.finish();
    }
    await got(boss, "completed");
  });
}

test("a caller hears of it when an older onod connects while it waits", async t => {
  const cloud = await Worker.start(t);
  const onod = await cloud.host();
  onod.start("s1");
  await isOffered(cloud, "s1");
  onod.answers = false;
  const refused = cloud.refused("agents_adopt", { agentId: "mac:s1" });
  await eventually(() => onod.heard.some(({ command }) => command?.name === "agents_adopt"));
  onod.disconnect();
  onod.features = "effort,names";
  await cloud.connect(onod);
  const started = Date.now();
  assert.equal(await refused, "agentUnavailable");
  assert.ok(Date.now() - started < 5_000);
  // And back again.
  onod.disconnect();
  onod.features = "effort,names,adopt";
  onod.answers = true;
  await cloud.connect(onod);
  await isOffered(cloud, "s1");
  assert.equal((await cloud.tool("agents_adopt", { agentId: "mac:s1" })).adopted, true);
});

test("of two callers at once one gets the agent, and the other sees whose it is", async t => {
  const { worker: cloud, onod, project } = await team(t, 0);
  const { project: other } = await cloud.tool("projects_create", { name: "Other" });
  onod.start("s1");
  await isOffered(cloud, "s1");
  const calls = await Promise.all([project, other].map(({ id }) =>
    cloud.rpc("tools/call", { name: "agents_adopt", arguments: { agentId: "mac:s1", projectId: id } })));
  const [won, lost] = calls.map(({ result }) => result).sort((a, b) => Number(a.isError ?? false) - Number(b.isError ?? false));
  assert.equal(won.structuredContent.adopted, true);
  const { code, data } = lost.structuredContent.error;
  assert.equal(code, "already_managed");
  assert.equal(data.agent.id, "mac:s1");
  assert.equal((await cloud.view()).sessions.find(({ id }) => id === "s1").projectId, data.projectId);
});

test("a list for another host is dropped, and the connection stays open", async t => {
  const cloud = await Worker.start(t);
  const onod = await cloud.host();
  await cloud.host("linux");
  const agent = { session: "stolen", harness: "pi", workspace: null, label: null };
  onod.say({ type: "found", host: "linux", agents: [agent] });
  onod.start("s1");
  await isOffered(cloud, "s1");
  assert.deepEqual((await offered(cloud)).map(({ id }) => id), ["mac:s1"]);
  assert.deepEqual(onod.closes, []);
});

test("ono adopt is answered, whatever it asks, and the connection stays open", async t => {
  const { worker: cloud, onod, boss } = await team(t, 0);
  const linux = await cloud.host("linux");
  const tab = onod.start("s1", "Fix login");
  linux.start("far");
  await isOffered(cloud, "s1");
  await isOffered(cloud, "far");
  for (const [session, fields, reason] of [
    ["s1", { name: "x".repeat(81) }, /name .*80/],
    ["s1", { name: "  " }, /name/],
    ["s1", { emoji: "x".repeat(17) }, /emoji .*16/],
    ["s1", { emoji: "" }, /emoji/],
    ["nobody", {}, /Unknown agent/],
    ["far", {}, /Unknown agent/],
    [boss.session, { name: "mine" }, /already/],
  ]) assert.match(await ask(onod, session, fields), reason);
  assert.deepEqual(onod.closes, []);
  assert.equal(await ask(onod, "s1", { name: "Review" }), null);
  await eventually(() => !tab.isFound && tab.label === "Review");
  assert.equal(await ask(onod, "s1", { name: "Review" }), null, "again");
  assert.equal(await ask(onod, boss.session), null, "one that ono opened");
  assert.equal((await agentOf(cloud, tab)).name, "Review");
  tab.end();
  await acknowledged(onod);
  assert.match(await ask(onod, "s1"), /ended/);
});

test("the messages of an adoption are read strictly", () => {
  const read = message => parseHostMessage(JSON.stringify(message));
  const agent = { session: "s", harness: "agy", workspace: null, label: null };
  const adopt = { type: "adopt", request: "r", session: "s", name: null, emoji: "🧭" };
  assert.deepEqual(read({ ...adopt, projectId: "p", orchestrator: true }), adopt, "a host cannot name a project or a role");
  assert.deepEqual(read({ type: "found", host: "h", agents: [agent] }), { type: "found", host: "h", agents: [agent] });
  for (const message of [
    { type: "adopt", request: "r", session: "s" },
    { ...adopt, name: 1 },
    { type: "found", host: "h", agents: [{ ...agent, harness: "emacs" }] },
    { type: "found", host: "h", agents: [{ session: "s", harness: "pi" }] },
    { type: "found", host: "h" },
  ]) assert.throws(() => read(message), JSON.stringify(message));
});
