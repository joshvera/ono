// The shipped Worker in workerd, on this machine only, with its storage on disk so that a test can stop and start it.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { Miniflare, Response } from "miniflare";
import { CF_ACCESS, Signer, TEAM } from "./cloudflare-access.mjs";
import { Onod } from "./onod.ts";

/** plugins: esbuild's, for a drive that breaks a rule. */
export async function bundled(entry, plugins = []) {
  const { outputFiles: [{ text }] } = await build({
    entryPoints: [fileURLToPath(new URL(entry, import.meta.url))],
    bundle: true, format: "esm", target: "es2023", write: false, external: ["cloudflare:workers"], plugins,
  });
  return text;
}
const shipped = await bundled("../../src/index.ts");

const URL_BASE = "http://worker.test";
export const WEB = "https://web.test";

const GRANTS = [
  { account: "vera", role: "mcp" },
  { account: "vera", role: "viewer" },
  { account: "vera", role: "host", host: "mac" },
  { account: "vera", role: "host", host: "linux" },
  { account: "other", role: "mcp" },
  { account: "other", role: "viewer" },
  { account: "other", role: "host", host: "mac" },
];
export const tokenOf = (account, role, host = "") => `token-${account}-${role}-${host}`;
const sha256 = text => createHash("sha256").update(text).digest("hex");
const accessOf = grants => JSON.stringify(grants.map(grant => ({ ...grant, sha256: sha256(tokenOf(grant.account, grant.role, grant.host)) })));
/** For accounts of the caller's own, each with one host. */
export const accessFor = accounts => accessOf(accounts.flatMap(account =>
  [{ account, role: "mcp" }, { account, role: "viewer" }, { account, role: "host", host: "mac" }]));
const ACCESS = accessOf(GRANTS);

/** Looks again until `look` returns something other than undefined, null or false. */
export async function eventually(look, what = "the expected state", ms = 5_000) {
  const end = Date.now() + ms;
  while (true) {
    const found = await look();
    if (found !== undefined && found !== null && found !== false) return found;
    if (Date.now() > end) assert.fail(`waited ${ms} ms for ${what}`);
    await new Promise(resolve => setTimeout(resolve, 10));
  }
}

export const acknowledged = onod => eventually(() => onod.unacknowledged.length === 0, "every event to be acknowledged");

export class Worker {
  /** What signs for Cloudflare Access unless a test says otherwise. */
  static signer = new Signer("key-1");
  /** The keys that Access lists, or a status to answer with instead. */
  certs = [Worker.signer.jwk];
  /** Every address that the worker itself asked. */
  asked = [];

  /** speed: how many seconds pass for the worker in each real one. See fast.mjs. */
  static async start(t, { cfAccess = CF_ACCESS, speed = null, access = ACCESS, script = shipped } = {}) {
    const worker = new Worker();
    worker.#cfAccess = cfAccess;
    worker.#access = access;
    worker.#script = script;
    if (speed !== null) {
      worker.#script = await bundled("./fast.mjs");
      worker.#clock = JSON.stringify({ start: Date.now(), speed });
    }
    worker.directory = await mkdtemp(join(tmpdir(), "ono-worker-"));
    await worker.#boot();
    t.after(async () => {
      await worker.#flare.dispose();
      await rm(worker.directory, { recursive: true, force: true });
    });
    return worker;
  }

  #flare;
  #cfAccess;
  #access = ACCESS;
  #script = shipped;
  #clock = null;
  #calls = 0;

  async #boot() {
    this.#flare = new Miniflare({
      resourcePersistencePath: this.directory,
      unsafeInspectDurableObjects: true,
      workers: [{ config: {
        name: "ono", compatibilityDate: "2026-12-01",
        manifest: { mainModule: "index.js", modulesRoot: "/", modules: { "index.js": { type: "esm", contents: this.#script } } },
        env: {
          ACCOUNTS: { type: "durable-object", worker: "ono", exportName: "Account" },
          ONO_ACCESS: { type: "text", value: this.#access },
          WEB_ORIGIN: { type: "text", value: WEB },
          ...(this.#clock === null ? {} : { CLOCK: { type: "text", value: this.#clock } }),
          ...(this.#cfAccess === null ? {} : { CF_ACCESS: { type: "text", value: this.#cfAccess } }),
        },
        exports: { Account: { type: "durable-object", storage: "sqlite" } },
      }, dev: { outboundService: { type: "fetcher", handler: request => this.#answerWorker(request) } } }],
    });
    await this.#flare.ready;
  }

  /** The only network that the worker can reach. */
  #answerWorker({ url }) {
    this.asked.push(url);
    if (url !== `https://${TEAM}/cdn-cgi/access/certs`) return new Response(null, { status: 404 });
    return Array.isArray(this.certs) ? Response.json({ keys: this.certs, public_certs: [] }) : new Response(null, { status: this.certs });
  }

  /** The process is gone, with every connection. Only what is on disk comes back. */
  async restart() {
    await this.#flare.dispose();
    await this.#boot();
  }

  /** The object leaves memory. Its connections stay open. */
  hibernate(account = "vera") {
    return this.#flare.unsafeEvictDurableObject("ono", "Account", { name: account, webSockets: "hibernate" });
  }

  /** What the runtime does once it has given up on an alarm: nothing more. Only with a speed. */
  loseAlarm() { return this.fetch("/test/loseAlarm/0"); }
  /** The next so many alarms fail. Only with a speed. */
  failAlarms(count) { return this.fetch(`/test/failAlarms/${count}`); }

  /** The hosts send no more pings, and nothing closes. Only with a speed. */
  stopPings() { return this.fetch("/test/stopPings/0"); }

  /** One field of the stored State, as its rows' JSON. */
  async stored(field, account = "vera") {
    const storage = await this.#flare.unsafeGetDurableObjectStorage("ono", "Account", { name: account });
    const rows = await storage.exec("SELECT value FROM entries WHERE field = ? ORDER BY position", field);
    return rows.map(({ value }) => JSON.parse(value));
  }

  /** Every row that is stored. */
  async everything(account = "vera") {
    const storage = await this.#flare.unsafeGetDurableObjectStorage("ono", "Account", { name: account });
    return storage.exec("SELECT * FROM entries");
  }

  fetch(path, { token, headers, ...init } = {}) {
    return this.#flare.dispatchFetch(URL_BASE + path, {
      ...init, headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...headers },
    });
  }

  async view(account = "vera") {
    const response = await this.fetch("/api/view", { token: tokenOf(account, "viewer") });
    assert.equal(response.status, 200);
    return response.json();
  }

  /** A person's decision in ono-web. Returns the status and the error code, if any. */
  async post(path, body, token = tokenOf("vera", "viewer")) {
    const response = await this.fetch(path, { method: "POST", token, body: JSON.stringify(body) });
    const { error } = await response.json();
    return error ? [response.status, error.code] : [response.status];
  }

  async rpc(method, params, token = tokenOf("vera", "mcp")) {
    const response = await this.fetch("/mcp", {
      method: "POST", token, body: JSON.stringify({ jsonrpc: "2.0", id: ++this.#calls, method, params }),
    });
    assert.equal(response.status, 200);
    return response.json();
  }

  /** A tool call that has to work. */
  async tool(name, args = {}, account = "vera") {
    const { result, error } = await this.rpc("tools/call", { name, arguments: args }, tokenOf(account, "mcp"));
    assert.equal(error, undefined, JSON.stringify(error));
    assert.equal(result.isError, undefined, `${name}: ${JSON.stringify(result.structuredContent)}`);
    return result.structuredContent;
  }

  /** The error code of a tool call that has to be refused. */
  async refused(name, args = {}, account = "vera") {
    const { result } = await this.rpc("tools/call", { name, arguments: args }, tokenOf(account, "mcp"));
    assert.equal(result.isError, true, `${name} was accepted: ${JSON.stringify(result.structuredContent)}`);
    return result.structuredContent.error.code;
  }

  async socket(host, token = tokenOf("vera", "host", host), features = null) {
    const response = await this.fetch(`/api/hosts/${host}/ws`, { token, headers: {
      upgrade: "websocket", ...(features === null ? {} : { "ono-features": features }),
    } });
    return { status: response.status, socket: response.webSocket };
  }

  async connect(onod, account = "vera") {
    const { status, socket } = await this.socket(onod.host, tokenOf(account, "host", onod.host), onod.features);
    assert.equal(status, 101);
    socket.accept();
    onod.connected(socket);
  }

  async disconnect(onod) {
    onod.disconnect();
    await eventually(async () => (await this.view()).hosts.some(({ id, online }) => id === onod.host && !online), "the host to be offline");
  }

  async host(name = "mac") {
    const onod = new Onod(name);
    await this.connect(onod);
    return onod;
  }
}

/** A project with an orchestrator and workers, all at rest on one host. */
export async function team(t, workers = 1, options = {}) {
  const worker = await Worker.start(t, options);
  const onod = await worker.host();
  const { project } = await worker.tool("projects_create", { name: "Ono", instructions: "Keep builds green." });
  const open = async name => {
    const { agent } = await worker.tool("agents_create", {
      idempotencyKey: `create-${name}`, harness: "claude-code", workspace: `file://${onod.host}/w`, name, projectId: project.id,
    });
    const tab = onod.tab(agent.id.slice(agent.id.indexOf(":") + 1));
    tab.ready();
    await eventually(async () => (await worker.tool("agents_get", { agentId: agent.id })).agent.status === "idle", `${name} to be idle`);
    return tab;
  };
  /** A turn that the worker knows of before the next call. The two travel apart. */
  const works = async tab => {
    const turn = tab.work();
    await acknowledged(onod);
    return turn;
  };
  const promote = tab => worker.tool("projects_orchestrate", { projectId: project.id, session: tab.agentId });
  const boss = await open("boss");
  await promote(boss);
  const crew = [];
  for (let n = 1; n <= workers; n++) crew.push(await open(`worker${n}`));
  const vacancy = async () => {
    const found = (await worker.view()).projects.find(({ id }) => id === project.id);
    return found.orchestrator === null ? found.vacancyReason : null;
  };
  let requests = 0;
  const prompt = (tab, text, delivery) => worker.tool("agents_prompt", {
    agentId: tab.agentId, requestId: `request-${++requests}`, text, ...(delivery ? { delivery } : {}),
  }).then(({ submission }) => submission);
  const submission = async (tab, { requestId }) =>
    (await worker.tool("agents_submission", { agentId: tab.agentId, submissionId: requestId })).submission;
  return { worker, onod, project, boss, crew, open, works, promote, vacancy, prompt, submission };
}

const heads = tab => tab.texts.map(text => text.split("\n")[0]);
export const signals = tab => heads(tab).map(text => /^\[Supervision: ([^\]]+)\]/.exec(text)?.[1] ?? text);
export const got = (tab, ...expected) => eventually(
  () => tab.pasted.length >= expected.length, `${expected.length} prompts, got ${JSON.stringify(signals(tab))}`,
).then(() => assert.deepEqual(signals(tab), expected));
/** Long enough for anything still on its way to arrive, to show that nothing does. */
export const quiet = () => new Promise(resolve => setTimeout(resolve, 150));
