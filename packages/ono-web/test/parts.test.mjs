// The boundaries: events, views, credentials, addresses and forms.
import assert from "node:assert/strict";
import { test } from "node:test";
import { collect, inputName, parseForm } from "../src/form.ts";
import { parseRoute, pathOf } from "../src/route.ts";
import { checkCredentials, loadCredentials, storeCredentials } from "../src/settings.ts";
import { EventParser } from "../src/sse.ts";
import { parseView } from "../src/wire.ts";
import { project, session, stop, submitted, view, wait } from "./support/views.mjs";

test("events are the same however the text is cut", () => {
  const text = "event: view\ndata: {\"a\":1}\n\n: still here\n\nevent: view\r\ndata: x\r\ndata: y\r\n\r\ndata:z\n\n";
  const expected = [{ event: "view", data: "{\"a\":1}" }, { event: "view", data: "x\ny" }, { event: "message", data: "z" }];
  for (let size = 1; size <= text.length; size++) {
    const parser = new EventParser();
    const found = [];
    for (let at = 0; at < text.length; at += size) found.push(...parser.push(text.slice(at, at + size)));
    assert.deepEqual(found, expected, `pieces of ${size}`);
  }
  assert.deepEqual(new EventParser().push("event: view\ndata: half\n"), [], "an event without its end does not count");
});

const full = view({
  projects: [project("p", { placement: { group: "g" }, harness: "codex", vacancyReason: "moved" }), project("q", { placement: { splitWith: "s" } })],
  sessions: [session("s", { ended: { reason: "crashed", stranded: true } })],
  approvals: [{ session: "s", agentId: "mac:s", record: null, on: "Bash", eventId: "e" }],
  questions: [
    { request: "1", host: "mac", session: null, askedAt: 1, title: null, message: "?", mode: "form", requestedSchema: null },
    { request: "2", host: "mac", session: "s", askedAt: 1, title: "T", message: "?", mode: "url", url: "https://x.test" },
  ],
  unresolved: [{
    message: "m", text: "t", createdAt: 1, from: { type: "signal", worker: "s", kind: "failed" }, agentId: "mac:s", startedAt: 2,
    key: { message: "m", session: "s", attempt: "a" }, seen: 7, hasTurnSince: true,
  }, {
    message: "w", text: "t", createdAt: 1, from: { type: "wake", workers: ["s", "gone"] }, agentId: "mac:s", startedAt: 2,
    key: { message: "w", session: "s", attempt: "b" }, seen: 7, hasTurnSince: false,
  }],
  uncleared: [submitted("a"), submitted("b", { states: ["held"], clear: { session: "s", hold: "h" } }),
    submitted("c", { states: ["dirty", "held"], clear: { session: "s", attempt: "c", state: "dirty", hold: "h" }, failed: true })],
  waits: [wait(), wait({ reason: "typing" })],
  stops: [stop(), stop({ result: null })],
  retained: [{ message: "m", text: "t", createdAt: 1, from: { type: "prompt" }, expiresAt: 3 }],
});

test("a view is read whole, and fields from a newer worker are dropped", () => {
  assert.deepEqual(parseView({ ...full, later: 1, hosts: [{ id: "mac", online: true, later: 1 }] }, "view"), full);
});

test("sessions from older workers fall back to the project default", () => {
  const { placement, ...legacy } = session("s");
  assert.equal(parseView(view({ sessions: [legacy] }), "view").sessions[0].placement, null);
});

test("an older worker lists nothing to adopt, and an agent need not have a folder", () => {
  const { adoptable, ...older } = view();
  assert.deepEqual(parseView(older, "view").adoptable, []);
  const agent = { agentId: "mac:s1", host: "mac", harness: "codex", workspace: null, name: "", emoji: "" };
  assert.deepEqual(parseView(view({ adoptable: [agent] }), "view").adoptable, [agent]);
});

test("a view that does not fit is refused, with the place", () => {
  const bad = [
    [{ sessions: [session("s", { placement: { splitWith: 42 } })] }, /placement\.splitWith must be a string/],
    [{ sessions: [session("s", { status: "sleeping" })] }, /view\.sessions\[0\]\.status must be one of starting/],
    [{ sessions: [session("s", { status: "toString" })] }, /status/],
    [{ uncleared: [submitted("a", { clear: { session: "s" } })] }, /uncleared\[0\]\.clear must name/],
    [{ hosts: null }, /view\.hosts must be a list/],
    [{ projects: [project("p", { orchestrator: undefined })] }, /orchestrator must be a string/],
  ];
  for (const [part, message] of bad) assert.throws(() => parseView({ ...full, ...part }, "view"), message);
});

const memory = () => {
  const items = new Map();
  return { getItem: key => items.get(key) ?? null, setItem: (key, value) => items.set(key, value), removeItem: key => items.delete(key), items };
};

test("a token is only sent over https, or to this machine", () => {
  const endpointOf = typed => {
    const checked = checkCredentials(typed, " secret ");
    return checked.ok ? checked.value.endpoint : checked.field;
  };
  assert.equal(endpointOf("https://ono.example.com/"), "https://ono.example.com");
  assert.equal(endpointOf(" ono.example.com "), "https://ono.example.com");
  assert.equal(endpointOf("http://localhost:8787"), "http://localhost:8787");
  for (const bad of ["", "http://ono.example.com", "http://localhost.evil.test", "javascript:alert(1)", "ftp://x", "https://u:p@x.test",
    "https://x.test/path", "https://x.test/?token=1"]) assert.equal(endpointOf(bad), "endpoint", bad);
  for (const token of ["two words", "naïve"]) assert.equal(checkCredentials("https://x.test", token).field, "token");
  assert.equal(checkCredentials("https://x.test", " secret ").value.token, "secret");
  assert.doesNotMatch(JSON.stringify(checkCredentials("tok en", "secret")), /tok en|secret/, "no message repeats what was typed");
});

test("credentials come back from storage, and damaged or blocked storage only asks again", () => {
  const storage = memory();
  const credentials = { endpoint: "https://x.test", token: "secret" };
  assert.equal(loadCredentials(() => storage), null);
  storeCredentials(() => storage, credentials);
  assert.deepEqual(loadCredentials(() => storage), credentials);
  storeCredentials(() => storage, null);
  assert.equal(storage.items.size, 0);
  for (const damaged of ["{", "[]", '{"endpoint":"http://evil.test","token":"secret"}']) {
    assert.equal(loadCredentials(() => ({ getItem: () => damaged })), null);
  }
  const blocked = () => { throw new Error("blocked"); };
  for (const open of [blocked, () => ({ getItem: blocked, setItem: blocked, removeItem: blocked })]) {
    assert.equal(loadCredentials(open), null);
    storeCredentials(open, credentials);
    storeCredentials(open, null);
  }
});

test("addresses round-trip, and unknown ones show the projects", () => {
  assert.deepEqual(parseRoute(pathOf("sessions", "mac:a/b")), { section: "sessions", agentId: "mac:a/b" });
  assert.deepEqual(parseRoute("/tabs"), { section: "tabs", agentId: null });
  assert.deepEqual(parseRoute("/"), { section: "projects", agentId: null });
  assert.deepEqual(parseRoute("/what/ever"), { section: "projects", agentId: null });
  assert.equal(parseRoute("/sessions/%zz").agentId, "%zz");
});

const schema = {
  type: "object", required: ["why", "size", "tags"],
  properties: {
    why: { type: "string", title: "Why?", minLength: 2 }, size: { type: "string", enum: ["s", "m"] },
    tags: { type: "array", items: { anyOf: [{ const: "x", title: "X" }, { const: "y" }] }, maxItems: 1 },
    count: { type: "integer", minimum: 1 }, isUrgent: { type: "boolean" }, note: { type: "string" },
    at: { type: "string", format: "date-time" }, ["__proto__"]: { type: "string" },
  },
};
const answers = entries => {
  const data = new FormData();
  for (const [index, value] of entries) data.append(inputName(index), value);
  return data;
};

test("a form becomes typed content, without the optional fields left empty", () => {
  const fields = parseForm(schema);
  assert.deepEqual(fields.map(({ kind, label, required }) => [kind, label, required]), [
    ["text", "Why?", true], ["choice", "size", true], ["choices", "tags", true], ["number", "count", false],
    ["boolean", "isUrgent", false], ["text", "note", false], ["text", "at", false],
    ["text", "__proto__", false],
  ]);
  const { content } = collect(fields, answers([[0, "tested"], [1, "m"], [2, "x"], [3, "3"], [5, ""], [6, "2026-01-02T03:04"]]));
  assert.deepEqual(content, {
    why: "tested", size: "m", tags: ["x"], count: 3, isUrgent: false, at: new Date("2026-01-02T03:04").toISOString(),
  });
});

test("a form with something missing or too much is not sent", () => {
  const fields = parseForm(schema);
  assert.match(collect(fields, answers([[1, "m"], [2, "x"]])).reason, /Why\? is required/);
  assert.match(collect(fields, answers([[0, "ok"], [1, "m"]])).reason, /choose at least 1/);
  assert.match(collect(fields, answers([[0, "ok"], [1, "m"], [2, "x"], [2, "y"]])).reason, /choose at most 1/);
});

test("no schema is a plain yes or no, and one that cannot be drawn is not half drawn", () => {
  assert.deepEqual(parseForm(null), []);
  assert.equal(parseForm({ properties: { a: { type: "string" }, b: { type: "object" } } }), null);
  assert.equal(parseForm({}), null);
});
