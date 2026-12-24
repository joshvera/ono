// What build:local makes, run as a person runs it: plain workerd, its own config, a port of 127.0.0.1, and storage on disk.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { request } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildLocal } from "../../scripts/build-local.mjs";
import { Onod } from "./onod.ts";
import { Transcripts } from "./transcripts.mjs";

export const TOKENS = { host: "token-host", mcp: "token-mcp" };
const sha256 = text => createHash("sha256").update(text).digest("hex");
const ACCESS = JSON.stringify([
  { account: "vera", role: "host", host: "mac", sha256: sha256(TOKENS.host) }, { account: "vera", role: "mcp", sha256: sha256(TOKENS.mcp) },
]);

/** Free on both addresses of localhost. */
async function freePort() {
  while (true) {
    const [ipv4, ipv6] = [createServer(), createServer()];
    try {
      await once(ipv4.listen(0, "127.0.0.1"), "listening");
      const { port } = ipv4.address();
      await once(ipv6.listen(port, "::1"), "listening");
      return port;
    } catch (error) {
      if (error.code !== "EADDRINUSE") throw error;
    } finally {
      for (const server of [ipv4, ipv6]) if (server.listening) await new Promise(resolve => server.close(resolve));
    }
  }
}

export class Local {
  /** Builds once for all tests of a file. */
  static async build() {
    Local.directory = await mkdtemp(join(tmpdir(), "ono-local-"));
    await buildLocal(Local.directory);
  }

  static clean() {
    return rm(Local.directory, { recursive: true, force: true });
  }

  /** What it wrote to its log, over all starts. */
  log = "";
  /** ONO_PASSKEYS, read at each start. */
  passkeys = "[]";
  port = 0;
  #process = null;

  static async start(t) {
    const local = new Local();
    const directory = await mkdtemp(join(tmpdir(), "ono-local-state-"));
    local.state = join(directory, "data");
    await mkdir(local.state);
    t.after(async () => {
      await local.stop("SIGKILL");
      await rm(directory, { recursive: true, force: true });
    });
    await local.boot();
    return local;
  }

  /** On a free port at first, and on the same one after that. Throws if it does not get both of its addresses. */
  async boot() {
    this.port ||= await freePort();
    const child = spawn(join(Local.directory, "workerd"), [
      "serve", join(Local.directory, "config.capnp"), "-d", `state=${this.state}`, "-s", `ipv4=127.0.0.1:${this.port}`, "-s", `ipv6=[::1]:${this.port}`,
      "--control-fd=3",
    ], { env: { ONO_ACCESS: ACCESS, ONO_PASSKEYS: this.passkeys }, stdio: ["ignore", "pipe", "pipe", "pipe"] });
    this.#process = child;
    for (const stream of [child.stdout, child.stderr]) stream.setEncoding("utf8").on("data", text => { this.log += text; });
    let events = "";
    child.stdio[3].setEncoding("utf8");
    await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", code => reject(new Error(`workerd ended with ${code}: ${this.log}`)));
      child.stdio[3].on("data", text => {
        events += text;
        const listening = events.split("\n").slice(0, -1).map(line => JSON.parse(line)).filter(({ event }) => event === "listen");
        if (listening.length === 2) resolve();
      });
    });
  }

  /** Returns how it ended, or null if it still runs after `patience`. */
  async stop(signal, patience = 10_000) {
    const child = this.#process;
    if (child.exitCode !== null || child.signalCode !== null) return { code: child.exitCode, signal: child.signalCode };
    const ended = once(child, "exit").then(([code, by]) => ({ code, signal: by }));
    child.kill(signal);
    let timer;
    const late = new Promise(resolve => { timer = setTimeout(resolve, patience, null); });
    const result = await Promise.race([ended, late]);
    clearTimeout(timer);
    return result;
  }

  get origin() {
    return `http://localhost:${this.port}`;
  }

  /** With any Host header, which fetch() lets nobody choose. `chunks` is a body without an announced length. */
  ask(path, { method = "GET", address = "127.0.0.1", host = `localhost:${this.port}`, headers = {}, body, chunks } = {}) {
    return new Promise((resolve, reject) => {
      const outgoing = request({ host: address, port: this.port, path, method, headers: {
        host, ...(body === undefined ? {} : { "content-length": Buffer.byteLength(body) }), ...headers,
      } }, response => {
        let text = "";
        response.setEncoding("utf8").on("data", chunk => { text += chunk; }).on("error", reject);
        response.on("end", () => resolve({
          status: response.statusCode, headers: response.headers, text, json: () => JSON.parse(text),
        }));
      });
      outgoing.on("error", reject);
      for (const chunk of chunks ?? []) outgoing.write(chunk);
      outgoing.end(body);
    });
  }

  /** As a browser on this worker's page does it. */
  async signIn(passkey, { origin = this.origin, ...options } = {}) {
    const asked = await this.ask("/api/signin/options", { method: "POST", headers: { origin } });
    assert.equal(asked.status, 200, asked.text);
    return this.ask("/api/signin", { method: "POST", headers: { origin }, body: JSON.stringify(passkey.assert(asked.json().challenge, options)) });
  }

  /** The headers of someone who is signed in. */
  async person(passkey) {
    const answer = await this.signIn(passkey);
    assert.equal(answer.status, 200, answer.text);
    return { cookie: answer.headers["set-cookie"][0].split(";")[0], "ono-session-key": answer.json().key };
  }

  async tool(name, args = {}) {
    const answer = await this.ask("/mcp", {
      method: "POST", headers: { authorization: `Bearer ${TOKENS.mcp}` },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } }),
    });
    const { result } = answer.json();
    assert.equal(result.isError, undefined, answer.text);
    return result.structuredContent;
  }

  /** The host's connection for transcripts. */
  async transcripts() {
    const socket = new WebSocket(`ws://127.0.0.1:${this.port}/api/hosts/mac/history`, { headers: { authorization: `Bearer ${TOKENS.host}` } });
    await once(socket, "open");
    return new Transcripts(socket, { viewer: true, mcp: true });
  }

  async connect(onod = new Onod("mac")) {
    const socket = new WebSocket(`ws://127.0.0.1:${this.port}/api/hosts/${onod.host}/ws`, {
      headers: { authorization: `Bearer ${TOKENS.host}`, "ono-features": onod.features },
    });
    await once(socket, "open");
    onod.connected(socket);
    return onod;
  }
}
