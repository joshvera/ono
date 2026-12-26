import assert from "node:assert/strict";
import test from "node:test";
import { callTool, toolDefinitions } from "../src/index.ts";
import { withDigest } from "ono-otp/request";
import { Stub } from "./stub.ts";

async function raw(otp, name, args = {}) {
  const outcome = await callTool(otp, { name, arguments: args });
  assert.equal(outcome.ok, true, JSON.stringify(outcome));
  assert.equal(outcome.result.content[0].text, JSON.stringify(outcome.result.structuredContent));
  return outcome.result;
}
async function ok(otp, name, args) {
  const result = await raw(otp, name, args);
  assert.equal(result.isError, undefined, JSON.stringify(result.structuredContent));
  return result.structuredContent;
}
async function refused(otp, name, args) {
  const result = await raw(otp, name, args);
  assert.equal(result.isError, true, `${name} accepted ${JSON.stringify(args)}`);
  const { code, retry } = result.structuredContent.error;
  return [code, retry];
}
const mutations = (otp) => otp.calls.filter(({ name }) => !/_(adoptable|list|get|usage|history|models|submission|supervisions)$/.test(name));
const last = (otp, name) => otp.calls.findLast((call) => call.name === name)?.args;

function account() {
  const otp = new Stub();
  otp.project({ id: "p1", name: "Ono", icon: "orbit", instructions: "Keep builds green.", orchestratorInstructions: "Merge.", workerInstructions: "Push.", pinned: true, orchestrator: { session: "boss" } });
  otp.add({ id: "boss", emoji: "🧭" }, "p1");
  otp.add({ id: "w1", harness: "codex", workspace: "file://mac/work" }, "p1");
  otp.add({ id: "loose" });
  return otp;
}
const ref = (id) => ({ id: `mac:${id}`, host: "mac", hostId: "mac", sessionId: id });

test("serves exactly the tools the RFD keeps", () => {
  assert.deepEqual(toolDefinitions.map(({ name }) => name).sort(), [
    "agents_adopt", "agents_adoptable", "agents_cancel", "agents_configure", "agents_create", "agents_delete", "agents_get", "agents_history", "agents_list",
    "agents_models", "agents_prompt", "agents_submission", "agents_supervise", "agents_supervisions", "agents_unsupervise",
    "agents_update", "agents_wake", "elicitation_create", "hosts_list", "projects_create", "projects_get",
    "projects_list", "projects_move", "projects_orchestrate", "projects_timer_cancel", "projects_timer_set",
    "projects_update", "projects_usage",
  ]);
});

test("malformed calls are JSON-RPC errors, not tool results", async () => {
  for (const params of [null, {}, { name: 1 }, { name: "timers_list" }, { name: "agents_list", arguments: [] }]) {
    const outcome = await callTool(new Stub(), params);
    assert.equal(outcome.ok, false);
    assert.equal(outcome.error.code, -32602);
  }
});

test("hosts_list keeps Axo's names for what ono-otp knows", async () => {
  assert.deepEqual(await ok(new Stub(), "hosts_list"), { hosts: [
    { name: "mac", hostId: "mac", online: true, workspacePrefix: "file://mac/" },
    { name: "linux", hostId: "linux", online: false, workspacePrefix: "file://linux/" },
  ] });
});

test("an agent has Axo's shape, address, harness name and workspace URI", async () => {
  assert.deepEqual(await ok(account(), "agents_get", { agentId: "mac:boss" }), { agent: {
    id: "mac:boss", sessionId: "mac:boss", createdAt: 1, name: "boss", emoji: "🧭", harness: "claude-code", status: "idle", workspace: "file://mac/work",
    requested: { model: null, effort: null },
  } });
});

test("status follows the lifecycle state", async () => {
  const ended = { type: "ended", reason: "normal", stranded: false, evidence: null };
  const cases = [
    [{ sequence: 0, ready: false }, "starting"],
    [{ ready: false, activeTurn: "t" }, "working"],
    [{ ready: true, activeTurn: "stale" }, "idle"],
    [{ ready: false }, "idle"],
    [{ ready: false, activeTurn: "t", blocks: new Map([[null, { on: "permission", eventId: "e" }]]) }, "input_required"],
    [{ ready: false, ended }, "unavailable"],
    [{ ended, archived: true }, "archived"],
  ];
  for (const [fields, status] of cases) {
    const otp = new Stub();
    otp.add({ id: "s", ...fields });
    assert.equal((await ok(otp, "agents_get", { agentId: "mac:s" })).agent.status, status);
  }
});

test("an address naming the wrong host never reaches the session", async () => {
  const otp = account();
  for (const agentId of ["linux:w1", "w1", "mac:", "mac:nobody", 7, "a b:c"]) {
    assert.deepEqual(await refused(otp, "agents_prompt", { agentId, requestId: "request-1", text: "x" }), ["unknownAgent", "never"]);
  }
  assert.deepEqual(await refused(otp, "agents_get", {}), ["unknownAgent", "never"]);
  assert.deepEqual(mutations(otp), []);
});

test("agents_list hides archived agents unless asked, and passes the cursor on", async () => {
  const otp = account();
  otp.add({ id: "old", archived: true });
  assert.deepEqual((await ok(otp, "agents_list")).agents.map(({ id }) => id), ["mac:boss", "mac:w1", "mac:loose"]);
  assert.equal((await ok(otp, "agents_list", { status: ["archived"] })).agents.some(({ id }) => id === "mac:old"), true);
  const page = await ok(otp, "agents_list", { projectId: "p1", limit: 1 });
  assert.equal(page.agents.length, 1);
  assert.deepEqual((await ok(otp, "agents_list", { projectId: "p1", limit: 1, cursor: page.nextCursor })),
    { agents: [(await ok(otp, "agents_get", { agentId: "mac:w1" })).agent] });
});

test("bad arguments are refused before anything changes", async () => {
  const otp = account();
  const create = { idempotencyKey: "create-01", harness: "pi" };
  const prompt = { agentId: "mac:w1", requestId: "request-1", text: "x" };
  const cases = [
    ["agents_list", { limit: 0 }, "limitExceeded"], ["agents_list", { limit: 101 }, "limitExceeded"],
    ["agents_list", { limit: 1.5 }, "unsupported"], ["agents_list", { status: [] }, "unsupported"],
    ["agents_list", { status: ["busy"] }, "unsupported"], ["agents_list", { extra: 1 }, "unsupported"],
    ["agents_create", { harness: "pi" }, "unsupported"], ["agents_create", { ...create, idempotencyKey: "short" }, "unsupported"],
    ["agents_create", { ...create, harness: "opencode" }, "unsupported"], ["agents_create", { idempotencyKey: "create-01" }, "unsupported"],
    ["agents_create", { ...create, rexSession: "x" }, "unsupported"], ["agents_create", { ...create, superviseOnce: false }, "unsupported"],
    ["agents_create", { ...create, supervisor: null, superviseOn: ["failed"] }, "unsupported"],
    ["agents_create", { ...create, placement: {} }, "unsupported"],
    ["agents_create", { ...create, placement: { group: "g", splitWith: "mac:w1" } }, "unsupported"],
    ["agents_create", { ...create, placement: { splitWith: "mac:nobody" } }, "unknownAgent"],
    ["agents_create", { ...create, workspace: "file:///work" }, "unsupported"],
    ["agents_create", { ...create, workspace: "file://nowhere/work" }, "agentUnavailable"],
    ["agents_create", { ...create, prompt: "" }, "unsupported"],
    ...["ultra", "off", "none", "minimal", "persistent", "High", "", null, 3]
      .map((effort) => ["agents_create", { ...create, effort }, "unsupported"]),
    ["agents_prompt", { ...prompt, text: "" }, "unsupported"], ["agents_prompt", { ...prompt, text: "x".repeat(100_001) }, "limitExceeded"],
    ["agents_prompt", { ...prompt, delivery: "now" }, "unsupported"],
    ["agents_delete", { agentId: "mac:w1" }, "unsupported"], ["agents_delete", { agentId: "mac:w1", mode: "drop" }, "unsupported"],
    ["agents_supervise", { supervisor: "mac:w1", worker: "mac:w1" }, "unsupported"],
    ["agents_unsupervise", { supervisor: "mac:boss" }, "unsupported"],
    ["agents_history", { agentId: "mac:w1", format: "raw" }, "unsupported"],
    ["agents_update", { agentId: "mac:w1" }, "invalid_argument"], ["agents_update", { agentId: "mac:w1", icon: "x" }, "unsupported"],
    ["agents_configure", { agentId: "mac:w1", modelId: "opus" }, "invalid_argument"], ["agents_configure", { agentId: "mac:w1" }, "invalid_argument"],
    ["projects_get", {}, "invalid_argument"], ["projects_create", { name: " " }, "invalid_argument"],
    ["projects_create", { name: "x", icon: "star" }, "invalid_argument"], ["projects_create", { name: "x", placement: { group: "g" } }, "invalid_argument"],
    ["projects_update", { projectId: "p1", revision: 0 }, "invalid_argument"], ["projects_update", { projectId: "p1", pinned: "yes" }, "invalid_argument"],
    ["projects_move", { projectId: "p1", sessions: [] }, "invalid_argument"], ["projects_move", { sessions: ["mac:w1"] }, "invalid_argument"],
    ["projects_move", { projectId: "p1", sessions: ["w1"] }, "invalid_argument"], ["projects_move", { projectId: "p1", sessions: ["mac:w1", "mac/w1"] }, "invalid_argument"],
    ["projects_move", { projectId: "p1", sessions: ["nowhere:w1"] }, "invalid_argument"], ["projects_move", { projectId: "p1", sessions: ["linux:w1"] }, "not_found"],
    ["projects_move", { projectId: "p1", sessions: ["mac:w1"], revision: -1 }, "invalid_argument"],
    ["projects_usage", { projectId: "p1", sessions: Array(9).fill("mac:w1") }, "invalid_argument"],
    ["elicitation_create", { message: " " }, "invalid_argument"], ["elicitation_create", { message: "m", extra: 1 }, "invalid_argument"],
    ["elicitation_create", { message: "m", mode: "url" }, "invalid_argument"], ["elicitation_create", { message: "m", timeoutMs: 999 }, "invalid_argument"],
    ["elicitation_create", { message: "m", mode: "form", url: "https://a.example" }, "invalid_argument"],
    ["elicitation_create", { message: "m", url: "https://a.example", requestedSchema: {} }, "invalid_argument"],
    ...["http://a.example", "https:a.example", "https://u:p@a.example", "https://a.example/\nx", "javascript:alert(1)"]
      .map((url) => ["elicitation_create", { message: "m", url }, "invalid_argument"]),
  ];
  for (const [name, args, code] of cases) {
    assert.deepEqual(await refused(otp, name, args), [code, "never"], `${name} ${JSON.stringify(args).slice(0, 120)}`);
  }
  assert.deepEqual(mutations(otp), []);
});

test("an unknown argument is named together with the allowed ones", async () => {
  const { structuredContent } = await raw(new Stub(), "projects_list", { archived: true });
  assert.deepEqual(structuredContent, { error: {
    code: "invalid_argument", retry: "never",
    message: "Unknown argument(s) for projects_list: archived. Allowed arguments: includeArchived.",
  } });
});

test("agents_create passes prompt and placement on, and reports the role's supervision", async () => {
  const otp = account();
  const args = { idempotencyKey: "create-01", harness: "claude-code", projectId: "p1", name: "lane", workspace: "file://mac:/work/x", prompt: "Review", placement: { splitWith: "mac:boss" } };
  const created = await ok(otp, "agents_create", args);
  assert.deepEqual(created, {
    created: true, agent: { createdAt: 1, id: "mac:new-1", sessionId: "mac:new-1", name: "lane", harness: "claude-code", status: "starting", workspace: "file://mac/work/x", requested: { model: null, effort: null } },
    supervision: { createdAt: 1, updatedAt: 1, id: "sup-new-1", supervisor: "mac:boss", worker: "mac:new-1", on: ["completed", "blocked", "failed", "silent"], delivery: "followUp", once: false },
    projectId: "p1", projectFiled: true,
  });
  assert.deepEqual(last(otp, "agents_create"), await withDigest({ ...args, harness: "claude", workspace: "file://mac/work/x", placement: { splitWith: "boss" } }));
  assert.equal((await ok(otp, "agents_create", args)).agent.id, "mac:new-1");
});

test("agents_create passes an effort on, and agents_get and agents_list show what was requested", async () => {
  const otp = account();
  for (const [n, effort] of ["low", "medium", "high", "xhigh", "max"].entries()) {
    const args = { idempotencyKey: `create-0${n}`, harness: "pi", model: "fake/one", effort };
    const { agent } = await ok(otp, "agents_create", args);
    assert.deepEqual(last(otp, "agents_create"), await withDigest(args));
    const requested = { model: "fake/one", effort };
    assert.deepEqual((await ok(otp, "agents_get", { agentId: agent.id })).agent.requested, requested);
    assert.deepEqual((await ok(otp, "agents_list")).agents.find(({ id }) => id === agent.id).requested, requested);
  }
});

test("the descriptions say that a model may lack a level and that a wake keeps model and effort", () => {
  const tool = (name) => toolDefinitions.find((one) => one.name === name);
  const { effort } = tool("agents_create").inputSchema.properties;
  assert.deepEqual(effort.enum, ["low", "medium", "high", "xhigh", "max"]);
  assert.match(effort.description, /may not have every level/);
  assert.match(tool("agents_wake").description, /requested model and effort again/);
});

test("agents_create resolves an explicit supervisor, an opt-out and a resumed session", async () => {
  const otp = account();
  const base = { idempotencyKey: "create-01", harness: "pi" };
  const explicit = await ok(otp, "agents_create", { ...base, supervisor: "mac:loose", superviseOn: ["failed"], placement: { group: " lanes " } });
  assert.equal(explicit.supervision.supervisor, "mac:loose");
  assert.deepEqual(explicit.supervision.on, ["failed"]);
  assert.deepEqual(last(otp, "agents_create").placement, { group: "lanes" });
  const alone = await ok(otp, "agents_create", { ...base, idempotencyKey: "create-02", projectId: "p1", supervisor: null, sessionId: "mac:w1" });
  assert.equal("supervision" in alone, false);
  assert.equal(last(otp, "agents_create").supervisor, null);
  assert.equal(last(otp, "agents_create").sessionId, "w1");
});

test("workspace accepts Axo's spellings", async () => {
  const spellings = { "file://mac/a b": "file://mac/a b", "file://mac:/a": "file://mac/a", "file://mac": "file://mac", "mac:/a": "file://mac/a", mac: "file://mac", "/a": "/a" };
  for (const [given, sent] of Object.entries(spellings)) {
    const otp = new Stub();
    await ok(otp, "agents_create", { idempotencyKey: "create-01", harness: "pi", workspace: given });
    assert.equal(last(otp, "agents_create").workspace, sent);
  }
});

test("a failed read after agents_create does not hide the new agent", async () => {
  const otp = account();
  otp.intercept = (name) => { if (name === "agents_supervisions") throw new Error("connection lost"); return null; };
  const created = await ok(otp, "agents_create", { idempotencyKey: "create-01", projectId: "p1" });
  assert.equal(created.agent.id, "mac:new-1");
  assert.equal(typeof created.supervisionError, "string");
});

test("agents_prompt defaults to followUp and reports a queued submission", async () => {
  const otp = account();
  const { submission } = await ok(otp, "agents_prompt", { agentId: "mac:w1", requestId: "request-1", text: "go" });
  assert.deepEqual(submission, { quiet: false, id: "mac:request-1", agentId: "mac:w1", requestId: "request-1", delivery: "followUp", createdAt: 1, updatedAt: 1, state: "queued" });
  assert.deepEqual(last(otp, "agents_prompt"), await withDigest({ quiet: false, agentId: "w1", requestId: "request-1", text: "go", delivery: "followUp" }));
});

test("agents_prompt says which turn a prompt waits for and how many go first, or null", async () => {
  const otp = account();
  otp.add({ id: "w1", ready: false, activeTurn: "w1:7" });
  const send = async (agentId, requestId) => (await ok(otp, "agents_prompt", { agentId, requestId, text: "go" })).waitsBehind;
  assert.deepEqual(await send("mac:w1", "request-1"), { turnId: "w1:7", ahead: 0 });
  assert.deepEqual(await send("mac:w1", "request-2"), { turnId: "w1:7", ahead: 1 });
  otp.add({ id: "w2", ready: true, activeTurn: null });
  assert.equal(await send("mac:w2", "request-3"), null);
});

test("a refused turn and a full mailbox are busy and safe to retry", async () => {
  const otp = account();
  otp.add({ id: "w1", ready: false });
  const prompt = { agentId: "mac:w1", requestId: "request-1", text: "go" };
  const { structuredContent } = await raw(otp, "agents_prompt", { ...prompt, delivery: "turn" });
  assert.deepEqual(structuredContent.error.data, { state: "working" });
  assert.equal(structuredContent.error.code, "busy");
  otp.mailboxLimit = 0;
  assert.deepEqual(await refused(otp, "agents_prompt", prompt), ["busy", "safe"]);
});

test("each submission status maps to an Axo state, and unconfirmed says so", async () => {
  const key = { message: "m", session: "w1", attempt: "a" };
  const cases = [
    [{ status: "queued" }, "queued"], [{ status: "cancelled" }, "cancelled"], [{ status: "delivered", key, turn: null }, "running", "not_linked"],
    [{ status: "delivered", key, turn: "t" }, "running"],
    [{ status: "delivered", key, turn: "t", outcome: "completed" }, "completed"],
    [{ status: "delivered", key, turn: null, outcome: "unknown" }, "failed", "unknown"],
    [{ status: "delivered", key, turn: "t", outcome: "interrupted" }, "failed", "interrupted"],
    [{ status: "delivered", key, turn: "t", outcome: "errored" }, "failed", "errored"],
    [{ status: "busy", state: "held" }, "failed", "busy"], [{ status: "unconfirmed", key }, "running", "unconfirmed"],
  ];
  for (const [fields, state, error] of cases) {
    const otp = account();
    otp.submissions.set(JSON.stringify(["w1", "m"]), {
      id: "m", agentId: "w1", requestId: "m", delivery: "followUp", createdAt: 1, updatedAt: 1, outcome: null, ...fields,
    });
    for (const submissionId of ["mac:m", "m"]) {
      const { submission } = await ok(otp, "agents_submission", { agentId: "mac:w1", submissionId });
      assert.equal(submission.id, "mac:m");
      assert.equal(submission.state, state);
      assert.equal(submission.error?.code, error);
      if (state === "failed" && fields.status === "delivered") {
        assert.equal(submission.error.message, "the prompt was taken; do not resend blindly");
      }
    }
    assert.deepEqual(await refused(otp, "agents_submission", { agentId: "mac:w1", submissionId: "linux:m" }), ["unknownSubmission", "never"]);
  }
});

test("agents_cancel reports stopped only for removed mail or a confirmed stop", async () => {
  const key = { message: "m", session: "w1", attempt: "a" };
  const cases = [
    [{ status: "queued" }, true, "cancelled"], [{ status: "unconfirmed", key }, false, "unconfirmed"],
    [{ status: "delivered", key, turn: null }, false, "not_linked"], [{ status: "delivered", key, turn: "t" }, true, "sent"],
  ];
  for (const [fields, stopped, status] of cases) {
    const otp = account();
    otp.submissions.set(JSON.stringify(["w1", "m"]), {
      id: "m", agentId: "w1", requestId: "m", delivery: "followUp", createdAt: 1, updatedAt: 1, outcome: null, ...fields,
    });
    const result = await ok(otp, "agents_cancel", { agentId: "mac:w1", submissionId: "mac:m" });
    assert.deepEqual([result.stopped, result.status, result.submission.id], [stopped, status, "mac:m"]);
  }
  assert.deepEqual(await ok(account(), "agents_cancel", { agentId: "mac:w1" }), { stopped: false, status: "already_over" });
});

test("agents_history names what is proven, and each problem has its code", async () => {
  const otp = account();
  const known = { turnId: null, submissionId: null };
  otp.history = { cursor: "older", partial: true, items: [
    { id: "1", turnId: "t", submissionId: "m", kind: "user", text: "hi", truncated: false },
    { id: "2", ...known, kind: "assistant", text: "yo", truncated: true }, { id: "3", ...known, kind: "tool", name: "Bash", status: "ok" },
  ] };
  assert.deepEqual(await ok(otp, "agents_history", { agentId: "mac:w1", turnId: "t" }), {
    items: [
      { id: "1", turnId: "t", submissionId: "mac:m", kind: "user", text: "hi" }, { id: "2", kind: "assistant", text: "yo", truncated: true },
      { id: "3", kind: "tool", name: "Bash", status: "ok" },
    ], nextCursor: "older", partial: true,
  });
  assert.deepEqual(last(otp, "agents_history"), { from: "end", limit: 50, agentId: "w1", turnId: "t" });
  // As a supervision message has it.
  await ok(otp, "agents_history", { agentId: "mac:w1", turnId: "21" });
  assert.equal(last(otp, "agents_history").turnId, "w1:21");
  otp.history = { cursor: null, partial: false, items: [] };
  assert.deepEqual(await ok(otp, "agents_history", { agentId: "mac:w1" }), { items: [] });
  const codes = {
    offline: ["agentUnavailable", "safe"], unconnected: ["agentUnavailable", "safe"], timeout: ["agentUnavailable", "safe"], busy: ["busy", "afterBackoff"],
    pending: ["historyPending", "afterBackoff"], turn_unmapped: ["turnUnmapped", "never"], stale_cursor: ["staleCursor", "never"],
    denied: ["forbidden", "never"], unsupported: ["unsupported", "never"], too_large: ["limitExceeded", "never"],
  };
  for (const [reason, code] of Object.entries(codes)) {
    otp.intercept = name => name === "agents_history" ? { code: "history", reason } : null;
    assert.deepEqual(await refused(otp, "agents_history", { agentId: "mac:w1" }), code, reason);
  }
});

test("agents_delete protects the orchestrator, then archives or erases others", async () => {
  const otp = account();
  assert.deepEqual(await refused(otp, "agents_delete", { agentId: "mac:boss", mode: "archive" }), ["forbidden", "never"]);
  assert.equal((await ok(otp, "agents_delete", { agentId: "mac:w1", mode: "archive", projectId: "p1" })).agent.status, "archived");
  assert.equal(last(otp, "agents_delete").projectId, "p1");
  assert.deepEqual(await ok(otp, "agents_delete", { agentId: "mac:loose", mode: "erase" }), {});
});

test("supervision links round-trip, and unknown agents match nothing", async () => {
  const otp = account();
  const { supervision } = await ok(otp, "agents_supervise", { supervisor: "mac:boss", worker: "mac:w1", once: true });
  assert.deepEqual(supervision, { createdAt: 1, updatedAt: 1, id: "sup-1", supervisor: "mac:boss", worker: "mac:w1", on: ["completed", "blocked", "failed", "silent"], delivery: "followUp", once: true });
  assert.deepEqual(await ok(otp, "agents_supervisions", { supervisor: "mac:boss" }), { supervisions: [supervision] });
  assert.deepEqual(await ok(otp, "agents_supervisions", { worker: "mac:nobody" }), { supervisions: [] });
  assert.deepEqual(await ok(otp, "agents_unsupervise", { supervisor: "mac:nobody", worker: "mac:w1" }), { removed: false });
  assert.deepEqual(await ok(otp, "agents_unsupervise", { supervisionId: "sup-1" }), { removed: true, supervisionId: "sup-1" });
  assert.deepEqual(await ok(otp, "agents_unsupervise", { supervisor: "mac:boss", worker: "mac:w1" }), { removed: false });
});

test("a link to a vacant role names no session", async () => {
  const otp = account();
  otp.project({ id: "empty" });
  otp.supervisions.set("s", { id: "s", worker: "w1", target: { orchestratorOf: "empty" } });
  assert.equal((await ok(otp, "agents_supervisions")).supervisions[0].supervisor, "vacant");
});

test("a project has Axo's shape, with a vacant role spelled out", async () => {
  const otp = account();
  otp.project({ id: "p2", archived: true });
  otp.intercept = name => { if (name === "agents_list") throw new Error("split snapshot"); return null; };
  const ono = { id: "p1", name: "Ono", icon: "orbit", instructions: "Keep builds green.", orchestratorInstructions: "Merge.", workerInstructions: "Push.", pinned: true, archived: false, silentAfterMinutes: 30, orchestrator: ref("boss"), sessions: [ref("boss"), ref("w1")] };
  const empty = { id: "p2", name: "p2", icon: "folder", instructions: "", orchestratorInstructions: "", workerInstructions: "", pinned: false, archived: true, silentAfterMinutes: 30, orchestrator: "vacant", sessions: [] };
  assert.deepEqual(await ok(otp, "projects_list"), { revision: 0, projects: [ono, empty] });
  assert.deepEqual(await ok(otp, "projects_list", { includeArchived: false }), { revision: 0, projects: [ono] });
  assert.deepEqual(await ok(otp, "projects_get", { name: " ono " }), { revision: 0, project: ono, timers: [] });
  assert.deepEqual(await ok(otp, "projects_get", { projectId: "p1", name: "ONO" }), { revision: 0, project: ono, timers: [] });
  assert.deepEqual(await refused(otp, "projects_get", { projectId: "p1", name: "other" }), ["not_found", "never"]);
});

test("projects_create, move, orchestrate and update resolve every selector form", async () => {
  const otp = account();
  const { project } = await ok(otp, "projects_create", { name: "New", sessions: ["mac/loose"] });
  assert.deepEqual([project.icon, project.pinned, project.orchestrator, project.sessions], ["folder", false, "vacant", [ref("loose")]]);
  const moved = await ok(otp, "projects_move", { projectId: project.id, sessions: [{ hostId: "mac", sessionId: "w1" }] });
  assert.deepEqual(moved.moved, [ref("w1")]);
  assert.deepEqual(moved.project.sessions, [ref("w1"), ref("loose")]);
  const led = await ok(otp, "projects_orchestrate", { projectId: project.id, session: "mac:w1" });
  assert.deepEqual(led.project.orchestrator, ref("w1"));
  assert.equal((await ok(otp, "projects_update", { projectId: project.id, archived: true })).project.archived, true);
  assert.deepEqual(await ok(otp, "projects_move", { projectId: null, sessions: ["mac:loose"] }), { project: null, moved: [ref("loose")] });
});

test("a project says after how long a worker counts as silent, or never", async () => {
  const otp = account();
  const { project } = await ok(otp, "projects_create", { name: "New", silentAfterMinutes: 5 });
  assert.equal(project.silentAfterMinutes, 5);
  const update = silentAfterMinutes => ok(otp, "projects_update", { projectId: project.id, silentAfterMinutes });
  assert.equal((await update(1440)).project.silentAfterMinutes, 1440);
  assert.equal((await update(null)).project.silentAfterMinutes, null);
  for (const silentAfterMinutes of [4, 1441, 7.5, "30"]) {
    assert.deepEqual(await refused(otp, "projects_update", { projectId: project.id, silentAfterMinutes }), ["invalid_argument", "never"]);
  }
});

test("a project takes instructions for one role beside those for all, and shows each as it is", async () => {
  const otp = account();
  const texts = ({ project: { instructions, orchestratorInstructions, workerInstructions } }) =>
    [instructions, orchestratorInstructions, workerInstructions];
  const made = await ok(otp, "projects_create", { name: "New", orchestratorInstructions: "Merge." });
  assert.deepEqual(texts(made), ["", "Merge.", ""]);
  const update = fields => ok(otp, "projects_update", { projectId: made.project.id, ...fields });
  assert.deepEqual(texts(await update({ workerInstructions: "Push." })), ["", "Merge.", "Push."]);
  assert.deepEqual(texts(await update({ instructions: "Be brief." })), ["Be brief.", "Merge.", "Push."]);
  assert.deepEqual(texts(await update({ orchestratorInstructions: "" })), ["Be brief.", "", "Push."]);
  assert.deepEqual(texts(await ok(otp, "projects_get", { projectId: made.project.id })), ["Be brief.", "", "Push."]);
  for (const field of ["orchestratorInstructions", "workerInstructions"]) {
    for (const wrong of ["x".repeat(32_769), 7, null]) {
      assert.deepEqual(await refused(otp, "projects_update", { projectId: made.project.id, [field]: wrong }), ["invalid_argument", "never"]);
    }
  }
});

test("a timer is set, shown and cancelled by its name", async () => {
  const otp = account();
  const timer = { projectId: "p1", name: "ci", minutes: 10_080, note: "Look at the build.\nThen merge." };
  const shown = { name: "ci", note: timer.note, dueAt: 10_080 * 60_000 };
  assert.deepEqual(await ok(otp, "projects_timer_set", timer), { timer: shown, replaced: false });
  assert.deepEqual((await ok(otp, "projects_get", { projectId: "p1" })).timers, [{ ...shown, state: "running" }]);
  assert.equal((await ok(otp, "projects_timer_set", { ...timer, minutes: 1 })).replaced, true);
  assert.deepEqual(await ok(otp, "projects_timer_cancel", { projectId: "p1", name: "ci" }), { status: "cancelled" });
  assert.deepEqual(await ok(otp, "projects_timer_cancel", { projectId: "p1", name: "ci" }), { status: "not_found" });
  assert.deepEqual(await refused(otp, "projects_timer_cancel", { projectId: "nobody", name: "ci" }), ["not_found", "never"]);
  const calls = otp.calls.length;
  for (const wrong of [
    { minutes: 0 }, { minutes: 1.5 }, { minutes: 10_081 }, { note: "" }, { note: " \n" }, { note: "x".repeat(2001) }, { name: "" }, { name: " " },
  ]) {
    assert.deepEqual(await refused(otp, "projects_timer_set", { ...timer, ...wrong }), ["invalid_argument", "never"], JSON.stringify(wrong));
  }
  assert.equal(otp.calls.length, calls, "nothing was sent");
});

test("a stale revision is a conflict that names the current one", async () => {
  const otp = account();
  otp.revision = 4;
  const { structuredContent } = await raw(otp, "projects_update", { projectId: "p1", pinned: false, revision: 3 });
  const { message: _message, ...error } = structuredContent.error;
  assert.deepEqual(error, { code: "conflict", retry: "safe", details: { currentRevision: 4 } });
});

test("projects_usage totals the rows it returns", async () => {
  const otp = account();
  otp.usage.set("boss", 100).set("w1", 65);
  assert.deepEqual(await ok(otp, "projects_usage", { projectId: "p1" }), {
    projectId: "p1", rows: [{ ...ref("boss"), usage: { totalTokens: 100 } }, { ...ref("w1"), usage: { totalTokens: 65 } }],
    totals: { sessions: 2, totalTokens: 165 },
  });
  assert.equal((await ok(otp, "projects_usage", { projectId: "p1", sessions: ["mac:w1"] })).totals.totalTokens, 65);
});

test("extension tools keep Axo's results", async () => {
  const otp = account();
  assert.equal((await ok(otp, "agents_update", { agentId: "mac:w1", name: "renamed" })).agent.name, "renamed");
  assert.equal((await ok(otp, "agents_wake", { agentId: "mac:w1" })).agent.id, "mac:new-1");
  assert.deepEqual(await ok(otp, "agents_models", { agentId: "mac:w1" }), { harness: "codex", models: [{ id: "opus", provider: "anthropic" }] });
  assert.equal((await ok(otp, "agents_models")).harness, "pi");
  assert.deepEqual(last(otp, "agents_models"), { host: "mac", harness: "pi" });
  const applied = { provider: "anthropic", modelId: "opus", thinkingLevel: "high" };
  assert.deepEqual((await ok(otp, "agents_configure", { agentId: "mac:w1", ...applied })).applied, applied);
});

test("elicitation_create asks on the session's machine, or the only one online", async () => {
  const otp = account();
  assert.deepEqual(await ok(otp, "elicitation_create", { message: "ok?", timeoutMs: 0, sessionId: "mac:w1" }), { action: "accept", content: { yes: true } });
  assert.deepEqual(last(otp, "elicitation_create"), { message: "ok?", timeoutMs: 0, mode: "form", host: "mac", sessionId: "w1" });
  assert.deepEqual(await ok(otp, "elicitation_create", { message: "go", url: "https://a.example/x" }), { action: "decline" });
  assert.deepEqual(await refused(otp, "elicitation_create", { message: "m", host: "linux" }), ["target_unavailable", "afterBackoff"]);
  otp.hosts = [{ id: "mac", online: true }, { id: "linux", online: true }];
  assert.deepEqual(await refused(otp, "elicitation_create", { message: "m" }), ["invalid_argument", "never"]);
});

test("a wake that the machine's onod is too old for is unsupported, not a bad argument", async () => {
  const otp = account();
  otp.intercept = called => (called === "agents_wake" ? { code: "unsupported", reason: "r" } : null);
  assert.deepEqual(await refused(otp, "agents_wake", { agentId: "mac:w1" }), ["unsupported", "never"]);
});

test("every ono-otp error has a code and retry hint in each tool family", async () => {
  const key = { session: "w1", attempt: "a" };
  const errors = [
    ...["already_exists", "archived", "not_a_member", "session_in_other_project", "forbidden", "idempotencyConflict"]
      .map(code => [{ code }, ...Array(3).fill([code, "never"])]),
    [{ code: "not_found", resource: "host", id: "h" }, ["agentUnavailable", "never"], ["invalid_argument", "never"], ["invalid_argument", "never"]],
    [{ code: "not_found", resource: "project", id: "p" }, ["unsupported", "never"], ["not_found", "never"], ["invalid_argument", "never"]],
    [{ code: "not_found", resource: "session", id: "s" }, ["unknownAgent", "never"], ["not_found", "never"], ["unknownAgent", "never"]],
    [{ code: "not_found", resource: "submission", id: "s" }, ["unknownSubmission", "never"], ["unknownSubmission", "never"], ["unknownSubmission", "never"]],
    [{ code: "not_found", resource: "supervision", id: "s" }, ["unsupported", "never"], ["invalid_argument", "never"], ["invalid_argument", "never"]],
    [{ code: "orchestrator_protected", session: "s" }, ["forbidden", "never"], ["forbidden", "never"], ["forbidden", "never"]],
    [{ code: "session_ended", session: "s" }, ["agentUnavailable", "never"], ["unavailable", "never"], ["agentUnavailable", "never"]],
    [{ code: "host_offline", session: "s" }, ["agentUnavailable", "safe"], ["unavailable", "safe"], ["unknownAgent", "never"]],
    [{ code: "too_many_timers", limit: 20 }, ...Array(3).fill(["too_many_timers", "never"])],
    [{ code: "mailbox_full", target: { session: "s" } }, ["busy", "safe"], ["unavailable", "safe"], ["agentUnavailable", "afterBackoff"]],
    [{ code: "revision_conflict", current: 1 }, ["busy", "safe"], ["conflict", "safe"], ["agentUnavailable", "afterBackoff"]],
    [{ code: "busy", state: "held" }, ["busy", "safe"], ["unavailable", "safe"], ["agentUnavailable", "afterBackoff"]],
    [{ code: "invalid_argument", field: "f", reason: "r" }, ["unsupported", "never"], ["invalid_argument", "never"], ["invalid_argument", "never"]],
    [{ code: "unsupported", reason: "r" }, ["unsupported", "never"], ["invalid_argument", "never"], ["invalid_argument", "never"]],
    [{ code: "unavailable", reason: "r" }, ["agentUnavailable", "safe"], ["unavailable", "safe"], ["agentUnavailable", "afterBackoff"]],
    [{ code: "sequence_gap", session: "s", expected: 1 }, ...Array(3).fill(["internal", "unknown"])],
    [{ code: "stale_attempt", key }, ...Array(3).fill(["internal", "unknown"])],
    [{ code: "stale_clear", key }, ...Array(3).fill(["internal", "unknown"])],
  ];
  const calls = [
    ["agents_delete", { agentId: "mac:w1", mode: "archive" }], ["projects_update", { projectId: "p1", pinned: true }],
    ["agents_update", { agentId: "mac:w1", name: "n" }],
  ];
  for (const [error, ...expected] of errors) {
    for (const [index, [name, args]] of calls.entries()) {
      const otp = account();
      otp.intercept = (called) => (called === name ? error : null);
      assert.deepEqual(await refused(otp, name, args), expected[index], `${name} ${JSON.stringify(error)}`);
    }
  }
});

test("a lost command is unknown, a lost query is safe, and a lost read-back is not a refusal", async () => {
  const losing = (lost) => {
    const otp = account();
    otp.intercept = (name) => { if (name === lost) throw new Error("connection lost"); return null; };
    return otp;
  };
  const prompt = { agentId: "mac:w1", requestId: "request-1", text: "x" };
  assert.deepEqual(await refused(losing("agents_prompt"), "agents_prompt", prompt), ["internal", "unknown"]);
  assert.deepEqual(await refused(losing("agents_get"), "agents_prompt", prompt), ["agentUnavailable", "safe"]);
  assert.deepEqual(await refused(losing("projects_get"), "projects_update", { projectId: "p1", pinned: true }), ["internal", "unknown"]);
});

test("a fault in ono-mcp is not reported as a tool error", async () => {
  const otp = account();
  otp.sessions.set("bad", { id: "bad", host: "mac" });
  await assert.rejects(callTool(otp, { name: "agents_get", arguments: { agentId: "mac:bad" } }), TypeError);
});

test("pagination that never advances fails instead of looping", async () => {
  const otp = account();
  otp.query = async () => ({ ok: true, value: { items: [], cursor: "same" } });
  assert.deepEqual(await refused(otp, "projects_move", { projectId: null, sessions: ["mac:w1"] }), ["internal", "unknown"]);
});

test("agents_create reports only the link it asked for, even when replayed", async () => {
  const args = { idempotencyKey: "create-01", harness: "pi", supervisor: "mac:boss" };
  const otp = account();
  const first = await ok(otp, "agents_create", args);
  const worker = first.agent.id;
  const { supervision: other } = await ok(otp, "agents_supervise", { supervisor: "mac:loose", worker });
  assert.deepEqual((await ok(otp, "agents_create", args)).supervision, first.supervision);
  await ok(otp, "agents_unsupervise", { supervisionId: first.supervision.id });
  const replay = await ok(otp, "agents_create", args);
  assert.equal(JSON.stringify(replay).includes(other.id), false);
  assert.equal(typeof replay.supervisionError, "string");

  const byRole = { idempotencyKey: "create-02", projectId: "p1" };
  const filed = await ok(otp, "agents_create", byRole);
  await ok(otp, "agents_supervise", { supervisor: "mac:loose", worker: filed.agent.id });
  await ok(otp, "agents_unsupervise", { supervisionId: filed.supervision.id });
  assert.equal(typeof (await ok(otp, "agents_create", byRole)).supervisionError, "string");
});

test("agents_supervisions falls back to a bare ID only for an erased session", async () => {
  const otp = account();
  otp.supervisions.set("s", { id: "s", worker: "gone", target: { session: "boss" } });
  assert.equal((await ok(otp, "agents_supervisions")).supervisions[0].worker, "gone");
  otp.intercept = (name) => (name === "agents_get" ? { code: "unavailable", reason: "restarting" } : null);
  assert.deepEqual(await refused(otp, "agents_supervisions"), ["agentUnavailable", "safe"]);
  otp.intercept = (name) => { if (name === "agents_get") throw new Error("connection lost"); return null; };
  assert.deepEqual(await refused(otp, "agents_supervisions"), ["agentUnavailable", "safe"]);
});

test("a form must be flat before anyone is asked", async () => {
  const form = (properties, rest = {}) => ({ type: "object", properties, ...rest });
  const text = { type: "string" };
  const many = (count) => Object.fromEntries(Array.from({ length: count }, (_, index) => [`f${index}`, text]));
  const good = [
    form(many(1)), form(many(16)),
    form({
      env: { type: "string", enum: ["staging", "prod"] }, mail: { type: "string", format: "email" },
      pick: { type: "string", oneOf: [{ const: "a", title: "A" }] }, n: { type: "number" }, i: { type: "integer", minimum: 1 },
      b: { type: "boolean" }, many: { type: "array", items: { type: "string", enum: ["us", "eu"] } },
      titled: { type: "array", items: { anyOf: [{ const: "x", title: "X" }] } },
    }, { required: ["env", "i"] }),
  ];
  const bad = [
    {}, { type: "object" }, { type: "string", properties: { a: text } }, form([]), form({}), form(many(17)),
    form({ nested: form({ a: text }) }), form({ a: "string" }), form({ a: {} }), form({ a: { type: ["string"] } }), form({ a: { type: "null" } }),
    form({ a: { ...text, $ref: "#/x" } }), form({ a: { $ref: "#/x" } }), form({ "": text }), form({ ["k".repeat(65)]: text }), form({ "a\n": text }),
    form({ a: { ...text, enum: [] } }), form({ a: { ...text, enum: [1] } }), form({ a: { ...text, enum: "x" } }),
    form({ a: { ...text, oneOf: [] } }), form({ a: { ...text, oneOf: [{ title: "x" }] } }), form({ a: { ...text, format: "hostname" } }), form({ a: { ...text, format: 1 } }),
    form({ a: { type: "array" } }), form({ a: { type: "array", items: text } }), form({ a: { type: "array", items: { enum: [] } } }),
    form({ a: { type: "array", items: { anyOf: [{ type: "string" }] } } }),
    form({ a: text }, { required: "a" }), form({ a: text }, { required: [1] }), form({ a: text }, { required: ["b"] }), form({ a: text }, { required: ["toString"] }),
  ];
  for (const requestedSchema of good) {
    const otp = account();
    await ok(otp, "elicitation_create", { message: "m", requestedSchema });
    assert.deepEqual(last(otp, "elicitation_create").requestedSchema, requestedSchema);
  }
  const otp = account();
  for (const requestedSchema of bad) {
    assert.deepEqual(await refused(otp, "elicitation_create", { message: "m", requestedSchema }), ["invalid_argument", "never"], JSON.stringify(requestedSchema));
  }
  assert.deepEqual(mutations(otp), []);
});

test("an offline machine is a target when chosen, and hides the agent when addressed", async () => {
  const otp = account();
  assert.deepEqual(await refused(otp, "agents_models", { host: "linux" }), ["target_unavailable", "afterBackoff"]);
  const lost = { code: "unavailable", reason: "relay lost" };
  otp.intercept = (name) => (name === "agents_models" ? lost : null);
  assert.deepEqual(await refused(otp, "agents_models", { host: "mac" }), ["agentUnavailable", "afterBackoff"]);
  // It went offline between the choice and the call. No agent was named.
  otp.intercept = (name) => (name === "agents_models" ? { code: "host_offline", session: "" } : null);
  assert.deepEqual(await refused(otp, "agents_models", { host: "mac" }), ["target_unavailable", "afterBackoff"]);
  assert.deepEqual(await refused(otp, "agents_models", { agentId: "mac:w1" }), ["unknownAgent", "never"]);
  otp.intercept = () => null;
  otp.hosts = [{ id: "mac", online: false }];
  assert.deepEqual(await refused(otp, "agents_models"), ["target_unavailable", "afterBackoff"]);
  assert.deepEqual(await refused(otp, "elicitation_create", { message: "m", sessionId: "mac:w1" }), ["target_unavailable", "afterBackoff"]);
});

test("MCP retries use the same digest and addressed agent through the real transition", async () => {
  const { empty, transition } = await import("ono-otp/transition");
  const { submission } = await import("ono-otp/queries");
  let state = empty;
  let index = 0;
  function apply(input) {
    const result = transition(state, input, { now: ++index, inputId: String(index), mailboxLimit: 5 });
    if (!result.ok) return result;
    state = result.value.state;
    return { ok: true, value: result.value.response };
  }
  apply({ type: "connection", host: { id: "mac", online: true } });
  const otp = {
    async command(name, args) { return apply({ type: "command", command: { name, args } }); },
    async query(name, args) {
      if (name === "hosts_list") return { ok: true, value: [...state.hosts.values()] };
      if (name === "agents_submission") return submission(state, args.agentId, args.submissionId);
      assert.equal(name, "agents_get");
      return { ok: true, value: state.sessions.get(args.agentId) };
    },
  };
  const create = { idempotencyKey: "create-01", harness: "pi", workspace: "file://mac/work" };
  const first = await ok(otp, "agents_create", create);
  assert.equal(first.created, true);
  assert.equal((await ok(otp, "agents_create", { ...create, workspace: "file://mac:/work" })).created, false);
  assert.deepEqual(await refused(otp, "agents_create", { ...create, name: "other" }), ["idempotencyConflict", "never"]);
  const second = await ok(otp, "agents_create", { ...create, idempotencyKey: "create-02" });
  for (const agentId of [first.agent.id, second.agent.id]) {
    const args = { agentId, requestId: "shared-01", text: "go" };
    const sent = await ok(otp, "agents_prompt", args);
    assert.equal(sent.duplicate, false);
    assert.equal((await ok(otp, "agents_prompt", { ...args, delivery: "followUp" })).duplicate, true);
    assert.deepEqual(await refused(otp, "agents_prompt", { ...args, text: "stop" }), ["idempotencyConflict", "never"]);
    const polled = await ok(otp, "agents_submission", { agentId, submissionId: sent.submission.id });
    assert.deepEqual(polled.submission, sent.submission);
  }
  const pair = { supervisor: first.agent.id, worker: second.agent.id };
  assert.equal((await ok(otp, "agents_supervise", pair)).created, true);
  assert.equal((await ok(otp, "agents_supervise", pair)).created, false);
  assert.deepEqual(await ok(otp, "agents_unsupervise", pair), { removed: true });
  assert.deepEqual(await ok(otp, "agents_unsupervise", pair), { removed: false });
});

// ─── Agents that a person started ────────────────────────────────────────────

function found() {
  const otp = account();
  otp.found = [
    { host: "mac", agents: [{ session: "s1", harness: "claude", workspace: "file://mac/work", label: "🔥 Fix login" }] },
    { host: "linux", agents: [{ session: "s2", harness: "agy", workspace: null, label: null }] },
  ];
  return otp;
}

test("agents_adoptable lists what a person started by machine, named as its tab", async () => {
  assert.deepEqual(await ok(found(), "agents_adoptable"), { hosts: [
    { host: "mac", agents: [{ id: "mac:s1", harness: "claude-code", name: "Fix login", emoji: "🔥", workspace: "file://mac/work" }] },
    { host: "linux", agents: [{ id: "linux:s2", harness: "agy", name: "" }] },
  ] });
});

test("agents_adopt passes on the address and what was given, and shows the supervision", async () => {
  const otp = found();
  const { adopted, agent, supervision } = await ok(otp, "agents_adopt", {
    agentId: "mac:s1", name: "lead", projectId: "p1", superviseOn: ["failed"],
  });
  assert.deepEqual([adopted, agent.id, agent.name], [true, "mac:s1", "lead"]);
  assert.ok(supervision);
  assert.deepEqual(last(otp, "agents_adopt"), { host: "mac", agentId: "s1", name: "lead", projectId: "p1", superviseOn: ["failed"] });
  await ok(otp, "agents_adopt", { agentId: "linux:s2", supervisor: "mac:boss" });
  assert.equal(last(otp, "agents_adopt").supervisor, "boss");
  assert.equal((await ok(otp, "agents_adopt", { agentId: "mac:s1" })).adopted, false);
});

test("agents_adopt refuses what cannot be meant before anything is sent", async () => {
  const otp = found();
  const project = { agentId: "mac:s1", projectId: "p1" };
  for (const args of [
    { agentId: "mac:s1", name: " " }, { agentId: "mac:s1", emoji: "" }, { agentId: "mac:s1", supervisor: "mac:s1" },
    // Nobody would supervise it.
    { agentId: "mac:s1", superviseOnce: true }, { ...project, supervisor: null, superviseOnce: true },
    { ...project, orchestrator: true, superviseOnce: true },
  ]) assert.equal((await refused(otp, "agents_adopt", args))[1], "never");
  assert.deepEqual(await refused(otp, "agents_adopt", { agentId: "s1" }), ["unknownAgent", "never"]);
  assert.deepEqual(mutations(otp), []);
});

test("an agent that ono has already is shown as it is", async () => {
  const otp = found();
  const { structuredContent: { error } } = await raw(otp, "agents_adopt", { agentId: "mac:w1", name: "mine" });
  assert.deepEqual([error.code, error.retry, error.data.agent.id, error.data.projectId], ["already_managed", "never", "mac:w1", "p1"]);
});
