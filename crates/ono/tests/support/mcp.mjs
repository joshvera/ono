// An MCP server on stdio with one tool, `wait`, whose call lasts until there is the file
// that it is given. Beside that one, it makes a file `.offered` once it has named its tool.
import { existsSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";

const file = process.argv[2];
const answer = (id, result) => console.log(JSON.stringify({ jsonrpc: "2.0", id, result }));

const input = createInterface({ input: process.stdin });
input.on("line", async (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  if (method === "initialize") {
    const serverInfo = { name: "slow", version: "1" };
    return answer(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo });
  }
  if (method === "tools/list") {
    const wait = { name: "wait", description: "Waits.", inputSchema: { type: "object", properties: {} } };
    answer(id, { tools: [wait] });
    return writeFileSync(`${file}.offered`, "");
  }
  if (method === "tools/call") {
    while (!existsSync(file)) await sleep(20);
    return answer(id, { content: [{ type: "text", text: "It is there." }] });
  }
  answer(id, {});
});
// It ends with Claude Code, also during a call.
input.on("close", () => process.exit(0));
