import { createInterface } from "node:readline";
import { Tab } from "./tab.mts";

const fault = process.argv[2];
if (fault && fault !== "--ignore-receipt" && fault !== "--paste-twice") throw new Error(fault);
let tab = new Tab(fault);
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.op === "quit") break;
  if (request.op === "reset") tab = new Tab(fault);
  const outcome = request.op === "reset" ? undefined : tab.step(request.action);
  console.log(JSON.stringify({ outcome, state: tab.snapshot() }));
}
