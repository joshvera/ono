// spock test starts this with a model name and, for a control, the rule to break.
import { createInterface } from "node:readline";
import { breakRule, limitWorkers, quietStuck } from "./mutations.mjs";
import { alarms, failures, prompts, sizes, waits } from "./sizes.mjs";

const [model, broken] = process.argv.slice(2);
if (broken) breakRule(broken);
const size = sizes[model];
if (size) limitWorkers(size.room);
if (waits[model]) quietStuck();
// Loaded after the hook, so that the broken rule is in every module.
const { fixtures } = await import("./fixtures.ts");
const make = model === "supervision" || model === "once" ? (await import("./supervision.mjs"))[model]
  : size ? await import("./wakes.mjs").then(({ wakes }) => () => wakes(size))
  : model === "one_copy" ? (await import("./copies.mjs")).oneCopy
  : model === "role_instructions" ? await import("./role-instructions.mjs").then(({ roleInstructions }) => () => roleInstructions({ texts: 2 }))
  : alarms[model] ? await import("./role-timer.mjs").then(({ roleTimer }) => () => roleTimer(alarms[model]))
  : prompts[model] ? await import("./stuck.mjs").then(({ stuckPrompt }) => () => stuckPrompt(prompts[model]))
  : waits[model] ? await import("./waiting.mjs").then(({ waitingPrompts }) => () => waitingPrompts(waits[model]))
  : failures[model] ? await import("./causes.mjs").then(({ failureCauses }) => () => failureCauses(failures[model])) : fixtures[model];
if (!make) throw new Error(`unknown model ${model}`);

let fixture = make();
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.op === "quit") break;
  let outcome;
  if (request.op === "reset") fixture = make();
  else outcome = fixture.step(request.action.split("::").pop(), request.args) ? "took" : "refused";
  console.log(JSON.stringify({ outcome, state: fixture.snapshot() }));
}
