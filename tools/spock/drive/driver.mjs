import { createInterface } from "node:readline";
import { Tab } from "./tab.mts";

const ignoreReceipt = process.argv.includes("--ignore-receipt");
let tab = new Tab(ignoreReceipt);
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.op === "quit") break;
  if (request.op === "reset") tab = new Tab(ignoreReceipt);
  const outcome = request.op === "reset" ? undefined : tab.step(request.action);
  console.log(JSON.stringify({ outcome, state: tab.snapshot() }));
}
