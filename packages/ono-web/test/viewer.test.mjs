// The shipped bundle against the shipped worker: what a person sees and decides, end to end.
import assert from "node:assert/strict";
import { test } from "node:test";
import { said, Transcripts } from "../../ono-worker/test/support/transcripts.mjs";
import { acknowledged, eventually, got, quiet, team, tokenOf, Worker } from "../../ono-worker/test/support/worker.mjs";
import { parseView } from "../src/wire.ts";
import { ENDPOINT, files, html, Page, script, VIEWER } from "./support/page.mjs";

/** A prompt that was typed but never confirmed, because onod crashed. */
async function lose({ worker: cloud, onod, prompt }, tab, text) {
  tab.takes = false;
  await prompt(tab, text);
  await eventually(() => tab.texts.at(-1) === text);
  onod.crash();
  await cloud.connect(onod);
  tab.takes = true;
}

/** The agent took a prompt but shows no turn. */
function submit(onod, tab, attempt = "att-1") {
  tab.gate = { state: "submitted", key: { message: "m", session: tab.session, attempt } };
  onod.say({ type: "tab_hold", state: "submitted", key: { session: tab.session, attempt } });
}
function hold(onod, tab, id = "hold-1") {
  tab.hold = id;
  onod.say({ type: "tab_hold", state: "held", key: { session: tab.session, hold: id } });
}

test("the build is one page with one script and one style sheet, for production, with a strict policy", () => {
  assert.deepEqual(files.map(({ file }) => file.replace(/-[A-Z0-9]{8}/, "")).sort(), ["app.js", "style.css"]);
  for (const { file } of files) assert.ok(html.includes(`"/assets/${file}"`), file);
  assert.doesNotMatch(html, /%[A-Z]+%|<script>|unsafe/);
  assert.match(html, /default-src 'none'; script-src 'self'/);
  assert.doesNotMatch(script, /process\.env|jsx-dev-runtime/);
  const size = files.reduce((sum, { bytes }) => sum + bytes, 0);
  assert.ok(size < 400_000, `${size} bytes`);
});

test("connecting asks for a viewer token, keeps it for this tab only, and never puts it anywhere else", async t => {
  const { worker: cloud } = await team(t);
  const page = await Page.open(t, cloud, { token: null });
  await page.shows("Connect to your ono worker");
  const submit = (endpoint, token) => {
    page.type(page.document.querySelector("[name=endpoint]"), endpoint);
    page.type(page.document.querySelector("[name=token]"), token);
    return page.press("Connect");
  };
  await submit("http://ono.test", VIEWER);
  await page.shows("Plain http:// would send your token unencrypted");
  assert.deepEqual(page.requests, []);
  await submit(ENDPOINT, "wrong");
  await page.shows("does not accept this token");
  assert.equal(page.dom.window.sessionStorage.length, 0, "a refused token is forgotten");
  await submit(ENDPOINT, tokenOf("vera", "mcp"));
  await page.shows("Use one with the role “viewer”");
  await submit(ENDPOINT, VIEWER);
  await page.shows("Live");
  await page.shows("boss");
  assert.equal(page.dom.window.localStorage.length, 0);
  assert.equal(page.document.cookie, "");
  assert.ok(page.requests.every(({ path }) => path === "/api/view/stream"), "no token in a URL");
  assert.ok(!page.dom.serialize().includes(VIEWER));
  assert.ok(!page.logged.join().includes(VIEWER));
  await page.press("Disconnect");
  await page.shows("Connect to your ono worker");
  assert.equal(page.dom.window.sessionStorage.length, 0);
});

test("the worker's own views are read without loss, whatever is in them", async t => {
  const run = await team(t);
  const { worker: cloud, onod, boss, crew: [worker] } = run;
  await lose(run, worker, "lost");
  worker.block(null, "Run rm?");
  boss.work();
  hold(onod, boss);
  const asked = [
    cloud.tool("elicitation_create", { message: "Ship it?", title: "Release", sessionId: boss.agentId }),
    cloud.tool("elicitation_create", { message: "Sign in", mode: "url", url: "https://x.test/" }),
  ];
  const view = await eventually(async () => {
    const now = await cloud.view();
    return now.questions.length === 2 && now.approvals.length === 1 && now.unresolved.length === 1 && now.uncleared.length > 0 && now;
  }, "one of everything");
  assert.deepEqual(parseView(view, "view"), view);
  for (const { request } of view.questions) await cloud.post(`/api/questions/${request}`, { action: "cancel" });
  await Promise.all(asked);
});

test("a vacancy is announced with its reason, and a promotion from here fills it", async t => {
  const { worker: cloud, project, boss, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud);
  await page.shows(/Ono.*boss.*Idle/);
  assert.equal(page.row("no orchestrator"), null);
  boss.end("crashed");
  await page.shows("A project has no orchestrator");
  await page.shows("The last orchestrator crashed.");
  await eventually(() => page.document.title.startsWith("(1) "), "the count in the title");
  assert.equal(page.find("Promote boss"), null, "a session that ended cannot lead");
  await page.press("Promote worker1");
  await page.shows("worker1 becomes the orchestrator of Ono");
  assert.equal(page.requests.some(({ path }) => path === "/mcp"), false, "nothing is sent before confirming");
  await page.press("Promote worker1");
  await page.hides("has no orchestrator");
  assert.equal((await cloud.view()).projects[0].orchestrator, worker.session);
  const { body } = page.requests.find(({ path }) => path === "/mcp");
  assert.deepEqual([body.params.arguments.projectId, body.params.arguments.mode], [project.id, "assign"]);
});

test("each session shows its derived status and holds, and its page works without a transcript", async t => {
  const { worker: cloud, onod, boss, crew: [first, second] } = await team(t, 2);
  const page = await Page.open(t, cloud, { path: "/sessions" });
  const row = name => page.row(name)?.textContent ?? "";
  await eventually(() => /Idle/.test(row("worker1")) && /Orchestrator/.test(row("boss")), "idle rows");
  first.work();
  await eventually(() => /Working/.test(row("worker1")), "working");
  first.block(null, "Run rm?");
  await eventually(() => /Input required/.test(row("worker1")), "input required");
  hold(onod, second);
  await eventually(() => /Held/.test(row("worker2")), "held");
  boss.end("normal");
  await eventually(() => /Unavailable.*closed/.test(row("boss")), "unavailable");
  await cloud.disconnect(onod);
  await eventually(() => /machine offline/.test(row("worker2")), "an offline machine");
  page.row("worker1").click();
  await page.shows("No transcripts come from the agent's machine now.");
  assert.equal(page.dom.window.location.pathname, `/sessions/${encodeURIComponent(first.agentId)}`);
  assert.match(page.document.querySelector("article").textContent, /Run rm\?/);
  page.dom.window.history.back();
  await page.shows("Choose a session");
});

test("a transcript is read when its session is opened, on refresh, and page by page into the past", async t => {
  const { worker: cloud, crew: [first, second] } = await team(t, 2);
  const host = await Transcripts.open(cloud, first.agentId);
  const page = await Page.open(t, cloud, { path: "/sessions" });
  await eventually(() => page.row("worker1"));
  await quiet();
  assert.deepEqual(host.asked, [], "the list reads nothing");
  page.row("worker1").click();
  const items = () => [...page.document.querySelectorAll(".transcript li")].map(({ textContent }) => textContent);
  const opened = await host.request();
  assert.deepEqual([opened.reader, opened.session, opened.cursor, opened.from], ["viewer", first.session, null, "end"]);
  host.page(opened, [
    said("3", "user", "<b>Fix it</b>"), { id: "4", turn: null, message: null, kind: "tool", name: "Bash", status: "error" }, said("5", "assistant", "Fixed"),
  ], { cursor: "older" });
  await page.shows("Fixed");
  assert.deepEqual(items(), ["Prompt<b>Fix it</b>", "Tool Bash failed", "AgentFixed"]);

  await page.press("Load older");
  const older = await host.request(1);
  assert.equal(older.cursor, "older");
  host.page(older, [said("1", "user", "Hello"), said("2", "assistant", "the end of it", { truncated: true })], { partial: true });
  await page.shows("Hello");
  assert.deepEqual(items().map(text => text.slice(0, 11)), ["PromptHello", "Agentthe en", "Prompt<b>Fi", "Tool Bash f", "AgentFixed"]);
  await page.shows("This is only a part of the text.");
  await page.shows("Something is missing here.");
  assert.equal(page.find("Load older"), null);

  await page.press("Refresh");
  host.page(await host.request(2), [said("6", "assistant", "Newest")]);
  await page.shows("Newest");
  assert.deepEqual(items(), ["AgentNewest"]);
  assert.ok(!page.text.includes("Something is missing"));

  // An answer for a session that is no longer open is shown nowhere.
  await page.press("Refresh");
  const late = await host.request(3);
  page.row("worker2").click();
  const next = await host.request(4);
  assert.equal(next.session, second.session);
  host.page(late, [said("7", "assistant", "Too late")]);
  await quiet();
  host.page(next, []);
  await page.shows("Nothing has been said yet.");
  assert.ok(!page.text.includes("Too late"));
  assert.ok(!page.logged.join().includes("Newest"));
  assert.ok(!Object.values(page.dom.window.sessionStorage).join().includes("Newest"));
});

test("a person can still decide while a transcript hangs, and after it has failed", async t => {
  const { worker: cloud, crew: [worker] } = await team(t);
  const host = await Transcripts.open(cloud, worker.agentId);
  const page = await Page.open(t, cloud, { path: `/sessions/${encodeURIComponent(worker.agentId)}` });
  const first = await host.request();
  await page.shows("Reading…");
  const ask = message => cloud.tool("elicitation_create", { message, sessionId: worker.agentId });
  const answer = async message => {
    const answered = ask(message);
    await page.shows(message);
    await page.press("Decline", () => page.row(message));
    assert.equal((await answered).action, "decline");
    await page.hides(message);
  };
  await answer("While it hangs?");
  host.page(first, [said("1", "assistant", "Shown before")], { cursor: "c" });
  await page.shows("Shown before");
  await page.press("Load older");
  host.refuse(await host.request(1), "stale_cursor");
  await page.shows("The transcript has changed");
  assert.ok(page.text.includes("Shown before"), "what was read stays");
  await answer("After it has failed?");
  await page.press("Refresh");
  host.page(await host.request(2), [said("2", "assistant", "Works again")]);
  await page.shows("Works again");
  assert.ok(!page.text.includes("The transcript has changed"));
});

test("an unresolved delivery is settled with read, resend or release, each after saying what it does", async t => {
  const run = await team(t);
  const { worker: cloud, onod, crew: [worker] } = run;
  const page = await Page.open(t, cloud, { path: "/deliveries" });
  await page.shows("Every message arrived");
  const settles = () => page.requests.filter(({ path }) => path === "/api/settle").map(({ body }) => body.action);
  const freeTab = async () => {
    const { uncleared: [{ clear }] } = await eventually(async () => {
      const view = await cloud.view();
      return view.uncleared.length === 1 && view;
    });
    assert.deepEqual(await cloud.post("/api/clear", clear), [200]);
  };
  const decide = async (label, explanation) => {
    await page.press(label, () => page.row("sent"));
    await page.shows(explanation);
    const before = settles().length;
    await quiet();
    assert.equal(settles().length, before, "nothing is sent before confirming");
    await page.press(label, () => page.row("sent"));
    await page.shows("Every message arrived");
  };

  await lose(run, worker, "one");
  await page.shows("one");
  await decide("Read", "It is not typed again.");
  await freeTab();
  await quiet();
  assert.deepEqual(worker.texts, ["one"]);

  await lose(run, worker, "two");
  await page.shows("two");
  await decide("Resend", "If the agent did get it, it gets it twice.");
  await freeTab();
  await got(worker, "one", "two", "two");
  worker.finish();
  // Not until every session rests: the orchestrator starts a turn on the signal about this one.
  await acknowledged(onod);

  await lose(run, worker, "three");
  await page.shows("three");
  await decide("Release", "Puts it back in the mailbox");
  await freeTab();
  await got(worker, "one", "two", "two", "three", "three");
  assert.deepEqual(settles(), ["read", "resend", "release"]);
});

test("a decision that someone else made first is explained, not repeated", async t => {
  const run = await team(t);
  const { worker: cloud, crew: [worker] } = run;
  await lose(run, worker, "one");
  const page = await Page.open(t, cloud, { path: "/deliveries" });
  await page.press("Resend");
  const [{ key }] = (await cloud.view()).unresolved;
  assert.deepEqual(await cloud.post("/api/settle", { ...key, action: "read" }), [200]);
  await page.shows("Every message arrived");
  assert.equal(page.requests.filter(({ path }) => path === "/api/settle").length, 0);
});

test("a turn since the message is shown, and the answer carries the event that the page had", async t => {
  const run = await team(t);
  const { worker: cloud, onod, crew: [worker] } = run;
  await lose(run, worker, "one");
  const page = await Page.open(t, cloud, { path: "/deliveries" });
  await page.shows("one");
  assert.doesNotMatch(page.text, /A turn has run in this tab since/);
  worker.work();
  worker.finish();
  await acknowledged(onod);
  await page.shows("A turn has run in this tab since");
  const [{ seen }] = (await cloud.view()).unresolved;
  await page.press("Resend", () => page.row("sent"));
  await page.shows("you are asked again");
  await page.press("Resend", () => page.row("sent"));
  await page.shows("Every message arrived");
  assert.equal(page.requests.find(({ path }) => path === "/api/settle").body.seen, seen);
});

test("a composer that keeps mail waiting is shown after a minute, and no longer once it is empty", async t => {
  const { worker: cloud, crew: [worker], prompt } = await team(t);
  const page = await Page.open(t, cloud, { path: "/tabs" });
  await page.shows("Live");
  worker.hasDraft = true;
  await prompt(worker, "one");
  await eventually(async () => (await cloud.view()).waits.length === 1);
  await quiet();
  await page.shows("Every tab can take a prompt.");
  page.ahead = 61_000;
  await page.shows("Composer not empty");
  await eventually(() => page.document.title.startsWith("(1) "), "the count in the title");
  assert.equal(page.find("Clear"), null, "there is no way around it");
  const later = await Page.open(t, cloud, { path: "/tabs", ahead: 61_000 });
  await later.shows("Composer not empty");
  worker.deleteDraft();
  await page.hides("Composer not empty");
  await got(worker, "one");
});

test("clearing a dirty tab says that it deletes a draft too, and a failure is shown", async t => {
  const run = await team(t);
  const { worker: cloud, crew: [worker] } = run;
  await lose(run, worker, "one");
  const [{ key, seen }] = await eventually(async () => {
    const { unresolved } = await cloud.view();
    return unresolved.length === 1 && unresolved;
  });
  await cloud.post("/api/settle", { ...key, action: "read", seen });
  const page = await Page.open(t, cloud, { path: "/tabs" });
  const clear = async () => {
    await page.press("Clear");
    await page.shows("also a draft that someone has typed there");
    const boxes = page.document.querySelectorAll("input[type=checkbox]");
    assert.equal(boxes.length, 1, "only that nothing is about to start");
    boxes[0].click();
    await page.press("Clear");
  };
  worker.isStubborn = true;
  await clear();
  await page.shows("could not empty the composer");
  worker.isStubborn = false;
  await clear();
  await page.shows("Every tab can take a prompt.");
});

test("a held tab is cleared by naming its hold, once the person has said both things", async t => {
  const { worker: cloud, onod, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud, { path: "/tabs" });
  await page.shows("Every tab can take a prompt.");
  hold(onod, worker, "hold-7");
  await page.shows("hold-7");
  await page.press("Clear");
  await page.shows("Lifts hold hold-7");
  const boxes = () => [...page.document.querySelectorAll("input[type=checkbox]")];
  assert.equal(boxes().length, 2);
  assert.equal(page.find("Clear", page.row("hold-7")).disabled, true);
  boxes()[0].click();
  await quiet();
  assert.equal(page.find("Clear", page.row("hold-7")).disabled, true, "one of two is not enough");
  boxes()[1].click();
  await page.press("Clear");
  await page.shows("Every tab can take a prompt.");
  assert.equal(worker.hold, null);
  assert.deepEqual(page.requests.find(({ path }) => path === "/api/clear").body, { session: worker.session, hold: "hold-7" });
});

test("a question about one hold does not carry over to the next one", async t => {
  const { worker: cloud, onod, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud, { path: "/tabs" });
  hold(onod, worker, "hold-1");
  await page.press("Clear");
  await page.shows("Lifts hold hold-1");
  onod.say({ type: "tab_holds", host: "mac", holds: [{ state: "held", key: { session: worker.session, hold: "hold-2" } }] });
  await page.shows("hold-2");
  await page.hides("Lifts hold");
  assert.equal(page.document.querySelectorAll("input[type=checkbox]").length, 0);
});

test("a submitted tab is stuck after a minute here, and only then can be cleared", async t => {
  const { worker: cloud, onod, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud, { path: "/tabs" });
  await page.shows("Live");
  submit(onod, worker, "att-9");
  await page.shows("att-9");
  await page.shows("Normal for a moment.");
  assert.equal(page.find("Clear").disabled, true);
  assert.doesNotMatch(page.document.title, /^\(/);
  page.ahead = 61_000;
  await page.shows("over a minute ago");
  assert.ok(page.row("att-9").querySelector(".stuck"));
  await eventually(() => page.document.title.startsWith("(1) "), "the count in the title");
  await page.press("Clear");
  for (const box of page.document.querySelectorAll("input[type=checkbox]")) box.click();
  await page.press("Clear");
  await page.shows("Every tab can take a prompt.");
  assert.deepEqual(page.requests.find(({ path }) => path === "/api/clear").body, { session: worker.session, attempt: "att-9", state: "submitted" });
});

test("correcting the clock neither ends the stuck minute early nor starts it again", async t => {
  const { worker: cloud, onod, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud, { path: "/tabs" });
  await page.shows("Live");
  submit(onod, worker);
  await page.shows("Normal for a moment.");
  page.corrected = 60_000;
  // Long enough for the page to look at the clock again.
  await new Promise(resolve => setTimeout(resolve, 1_200));
  assert.equal(page.find("Clear").disabled, true, "no minute has passed");
  page.corrected = -500_000;
  page.ahead = 60_000;
  await page.shows("over a minute ago");
  assert.equal(page.find("Clear").disabled, false);
});

test("a promotion being confirmed does not follow its session into another project", async t => {
  const { worker: cloud, crew: [worker] } = await team(t);
  const move = async name => {
    const { project } = await cloud.tool("projects_create", { name });
    return () => cloud.tool("projects_move", { sessions: [worker.agentId], projectId: project.id });
  };
  const [toFirst, toSecond] = [await move("First"), await move("Second")];
  await toFirst();
  const page = await Page.open(t, cloud, { path: `/sessions/${encodeURIComponent(worker.agentId)}` });
  await page.press("Promote worker1");
  await page.shows("becomes the orchestrator of First");
  await toSecond();
  await eventually(() => /Project\s*Second/.test(page.document.querySelector(".about").textContent));
  assert.doesNotMatch(page.text, /becomes the orchestrator of/);
  await page.press("Promote worker1");
  await page.shows("becomes the orchestrator of Second");
  assert.ok(page.requests.every(({ body }) => body?.params.name !== "projects_orchestrate"));
});

test("with storage blocked it still connects, and only forgets the token on a reload", async t => {
  const { worker: cloud } = await team(t);
  const page = await Page.open(t, cloud, { isStorageBlocked: true });
  await page.shows("Connect to your ono worker");
  page.type(page.document.querySelector("[name=endpoint]"), ENDPOINT);
  page.type(page.document.querySelector("[name=token]"), VIEWER);
  await page.press("Connect");
  await page.shows("Live");
  await page.press("Disconnect");
  await page.shows("Connect to your ono worker");
});

test("the inbox shows what is blocked and offers no decision about it", async t => {
  const { worker: cloud, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud, { path: "/inbox" });
  await page.shows("No agent is waiting");
  worker.work();
  worker.block(null, "Run rm -rf build?");
  worker.block("sub-1", "Edit file?");
  await page.shows("Run rm -rf build?");
  await page.shows("subagent sub-1");
  await page.shows("Approving from here is not possible yet.");
  assert.equal(page.document.querySelectorAll("main button").length, 0);
  worker.unblock(null);
  await page.hides("Run rm -rf build?");
});

test("a question is answered from its form", async t => {
  const cloud = await Worker.start(t);
  await cloud.host();
  const answer = cloud.tool("elicitation_create", {
    message: "Which one?", requestedSchema: {
      type: "object", required: ["why", "size"],
      properties: { why: { type: "string" }, size: { type: "string", enum: ["small", "large"] }, isUrgent: { type: "boolean" } },
    },
  });
  const page = await Page.open(t, cloud, { path: "/inbox" });
  await page.shows("Which one?");
  page.type(page.document.querySelector("main input[type=text]"), "tested");
  page.type(page.document.querySelector("main select"), "large");
  await page.press("Send");
  assert.deepEqual(await answer, { action: "accept", content: { why: "tested", size: "large", isUrgent: false } });
  await page.shows("No agent is waiting");

  const second = cloud.tool("elicitation_create", { message: "Really?" });
  await page.shows("Really?");
  await page.press("Decline");
  assert.deepEqual(await second, { action: "decline" });
});

test("while the worker is gone nothing can be decided; it reconnects by itself and shows how things are now", async t => {
  const { worker: cloud, onod, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud, { path: "/tabs" });
  hold(onod, worker, "hold-1");
  await page.shows("hold-1");
  page.isOffline = true;
  await cloud.restart();
  await page.shows("Not connected");
  await page.shows("You see how things were at");
  await page.shows("hold-1");
  assert.equal(page.find("Clear").disabled, true);
  // It changes while nobody is looking.
  worker.hold = null;
  onod.disconnect();
  await cloud.connect(onod);
  page.isOffline = false;
  await eventually(() => page.text.includes("Live") && page.text.includes("Every tab can take a prompt."), "the current state", 20_000);
});

test("a page that is left closes its stream, and one that comes back opens a new one", async t => {
  const { worker: cloud } = await team(t);
  const page = await Page.open(t, cloud);
  await page.shows("Live");
  const { window } = page.dom;
  const streams = () => page.requests.map(({ signal }) => signal.aborted);
  window.dispatchEvent(new window.Event("pagehide"));
  await quiet();
  assert.deepEqual(streams(), [true], "browsers allow few connections, and keep pages for the back button");
  window.dispatchEvent(new window.Event("pageshow"));
  await eventually(() => streams().length === 2);
  await page.shows("Live");
  assert.deepEqual(streams(), [true, false]);
});

test("it works from the keyboard: sections, rows, a decision, and back", async t => {
  const run = await team(t);
  const { worker: cloud, crew: [worker] } = run;
  await lose(run, worker, "one");
  const page = await Page.open(t, cloud);
  await page.shows("boss");
  page.key("3");
  await page.shows("nothing shows whether the agent got them");
  page.key("j");
  assert.equal(page.document.activeElement, page.row("sent"));
  page.key("r");
  await page.shows("It is not typed again.");
  assert.equal(page.document.activeElement.textContent, "Read", "the focus is on what confirms it");
  page.key("Escape");
  await page.hides("It is not typed again.");
  page.key("/");
  const filter = await eventually(() => page.document.activeElement?.matches("[data-filter]") && page.document.activeElement);
  page.key("3");
  assert.equal(page.dom.window.location.pathname, "/sessions", "typing is not a shortcut");
  page.type(filter, "worker1");
  await eventually(() => page.document.querySelectorAll("[data-row]").length === 1);
  page.key("Escape");
  page.key("j");
  assert.equal(page.document.activeElement, page.row("worker1"));
  page.key("?");
  await page.shows("Next or previous row");
});

test("the sessions list shows the group or split each tab opened in", async t => {
  const { worker: cloud, project, boss } = await team(t);
  const page = await Page.open(t, cloud, { path: "/sessions" });
  await page.shows("boss");
  for (const [name, placement] of [["custom", { group: "Builds" }], ["beside", { splitWith: boss.agentId }]]) {
    await cloud.tool("agents_create", {
      idempotencyKey: `open-${name}`, harness: "codex", workspace: "file://mac/w", projectId: project.id, name, placement,
    });
  }
  await page.shows("beside");
  const heading = name => page.row(name).closest("section").querySelector("h2").textContent;
  assert.match(heading("boss"), /Group Ono/);
  assert.match(heading("custom"), /Group Builds/);
  assert.ok(heading("beside").includes(`Split with ${boss.session}`));
  page.row("custom").click();
  await eventually(() => page.document.querySelector("article")?.textContent.includes("Group Builds"));
});

test("an agent started by hand is adopted from its row, with another name, a project and the vacant role", async t => {
  const { worker: cloud, onod, project, boss } = await team(t, 0);
  const page = await Page.open(t, cloud, { path: "/sessions" });
  await page.shows("boss");
  assert.equal(page.document.querySelector("[aria-label='Started by hand']"), null);
  const tab = onod.start("s1", "🔥 Fix login");
  await page.shows("Started by hand");
  await page.shows(/🔥 Fix login.*Claude Code on mac, \/w/);
  const form = () => page.document.querySelector("form");
  const field = name => form().querySelector(`[name=${name}]`);
  await page.press("Adopt");
  await eventually(form);
  assert.equal(field("name").value, "Fix login");
  page.type(field("project"), project.id);
  assert.equal(field("orchestrator"), null, "the project has an orchestrator");
  boss.end();
  await eventually(() => field("orchestrator"), "the vacant role to be offered");
  field("orchestrator").click();
  page.type(field("name"), "Lead");
  assert.equal(page.requests.some(({ path }) => path === "/mcp"), false, "nothing is sent before confirming");
  await page.press("Adopt", form);
  await page.hides("Started by hand");
  // The tab gets its name a moment after the page has its next view.
  await eventually(() => tab.label === "🔥 Lead", "the tab's new name");
  const { projects: [{ orchestrator }], sessions } = await cloud.view();
  assert.deepEqual([orchestrator, sessions.find(({ id }) => id === "s1").name], ["s1", "Lead"]);
  const { body } = page.requests.find(({ path }) => path === "/mcp");
  assert.deepEqual(body.params, { name: "agents_adopt",
    arguments: { agentId: "mac:s1", name: "Lead", projectId: project.id, orchestrator: true } });
});

test("an adoption that was refused or lost says so and can be sent again, without a name that nobody touched", async t => {
  const { worker: cloud, onod } = await team(t, 0);
  onod.start("s1", "Fix login");
  const page = await Page.open(t, cloud, { path: "/sessions" });
  const form = () => page.document.querySelector("form");
  const name = () => form().querySelector("[name=name]");
  await page.press("Adopt");
  await eventually(form);
  page.type(name(), "x".repeat(81));
  await page.press("Adopt", form);
  await page.shows(/name .*80/);
  page.isOffline = true;
  await page.press("Adopt", form);
  await page.shows("No answer from the worker");
  page.isOffline = false;
  page.type(name(), "Fix login");
  await page.press("Adopt", form);
  await page.hides("Started by hand");
  const { body } = page.requests.findLast(({ path }) => path === "/mcp");
  assert.deepEqual(body.params.arguments, { agentId: "mac:s1" });
});
