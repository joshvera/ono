// onod's connection for transcripts, as a test plays it: it keeps every request until the test answers.
import assert from "node:assert/strict";
import { eventually, tokenOf } from "./worker.mjs";

export class Transcripts {
  asked = [];
  closes = [];
  #socket;

  /** Both may read once this returns, if it gets an agent of the host to try it with. Without `readers` it says nothing yet. */
  static async open(cloud, agentId = null, { host = "mac", account = "vera", readers = { viewer: true, mcp: true } } = {}) {
    const response = await cloud.fetch(`/api/hosts/${host}/history`, {
      token: tokenOf(account, "host", host), headers: { upgrade: "websocket" },
    });
    assert.equal(response.status, 101);
    const transcripts = new Transcripts(response.webSocket, readers);
    if (agentId !== null) await heard(args => cloud.refused("agents_history", { agentId, ...args }, account), "staleCursor");
    return transcripts;
  }

  constructor(socket, readers) {
    this.#socket = socket;
    socket.addEventListener("message", ({ data }) => this.asked.push(JSON.parse(data)));
    socket.addEventListener("close", ({ code }) => this.closes.push(code));
    socket.accept?.();
    if (readers) this.hello(readers);
  }

  say(reply) {
    this.#socket.send(typeof reply === "string" ? reply : JSON.stringify(reply));
  }
  hello({ viewer, mcp }) {
    this.say({ type: "hello", viewer, mcp });
  }
  close() {
    this.#socket.close(1000, "");
  }
  /** The request that comes after the first `count`. */
  request(count = 0) {
    return eventually(() => this.asked[count], "a request for a transcript");
  }
  page({ id }, items, more = {}) {
    this.say({ type: "page", id, items, cursor: null, partial: false, ...more });
  }
  refuse({ id }, reason) {
    this.say({ type: "refuse", id, reason });
  }
}

/**
 * Waits until the worker has taken a hello in. It looks at who may read before it looks at the cursor, and
 * asks no host with this one.
 */
export const heard = (refused, code) => eventually(async () => await refused({ cursor: "x".repeat(513) }) === code, `a read to be ${code}`);

export const said = (id, kind, text, more = {}) => ({ id, turn: null, message: null, kind, text, truncated: false, ...more });
