// `spock test` starts this to replay specs/run-watch.spock against the real run-watch: its files on disk, what `add` does,
// and its client of ono-worker. Only gh and the network are made up. The arguments are the model and, if one rule is to be
// broken in the code, the name of a mutation.
//
// What is written down and what was sent are read back from there. `blind`, `late` and `wrong` are the spec's history.
import { createInterface } from "node:readline";
import { breakRule } from "./mutations.mjs";

const PATIENCE = 2;
const RUN = 7;
const [model, broken] = process.argv.slice(2);
if (model !== "runs" && model !== "reading") throw new Error(`unknown model ${model}`);
/** What the smaller model leaves out is refused here too. */
const LEFT_OUT = new Set(model === "runs" ? [] : [
  "job_fails", "rerun", "set_reachable", "leave", "cancel", "look_without_calls", "look_and_lose_the_answer", "look_and_cancel",
]);
if (broken) breakRule(broken);
// Loaded after the hook, so that the broken rule is in every module.
const { AGENT, setup } = await import("../test/support/runs.mjs");

const PHASES = {
  Going: { conclusion: null, jobs: [null, null] },
  Failing: { conclusion: null, jobs: ["failure", null] },
  Passed: { conclusion: "success", jobs: ["success", "success"] },
  Failed: { conclusion: "failure", jobs: ["failure", "success"] },
};
const UNTIL = { A: "end", B: "failure" };

function newsIn(text) {
  const found = Object.entries({
    EndsWell: "ended: success.", EndsBadly: "ended: failure.", JobFailed: "a job has failed", CannotRead: "could not be read",
  }).filter(([, words]) => text.includes(words));
  if (found.length !== 1) throw new Error(`no news in: ${text}`);
  return found[0][0];
}
const some = value => value === undefined ? null : { Some: value };

async function world() {
  const it = setup({ patience: PATIENCE });
  const { hub, desk, requests } = it;
  hub.attempt(RUN, PHASES.Going);
  // `add` wants to know that pr-watch runs.
  await it.look();
  const phases = ["Going"];
  let readable = true, looked = false, late = false, wrong = false;
  /** By name: the ID and attempt of its request, whether it was cancelled, and for how many looks its run could not be read. */
  const asked = {};

  const promptsOf = id => desk.prompts.filter(({ requestId }) => requestId.split(":")[1] === id);
  const isOpen = async which => asked[which] !== undefined && await requests.has(asked[which].id);
  const newsOf = (which, phase) => ({ Failing: which === "B" ? "JobFailed" : undefined, Passed: "EndsWell", Failed: "EndsBadly" })[phase];

  async function request(which, misses) {
    const one = asked[which];
    if (one === undefined) return { stage: "Unasked", attempt: 1, misses: 0, blind: 0, taken: null, told: 0, heard: null };
    const open = await isOpen(which);
    const got = promptsOf(one.id).map(({ text }) => newsIn(text));
    return {
      stage: open ? "Open" : one.cancelled ? "Cancelled" : "Closed", attempt: one.attempt,
      misses: open ? Math.min(misses.get(one.id) ?? 0, PATIENCE) : 0, blind: open ? one.blind : 0,
      taken: open ? some(got.at(-1)) : null, told: Math.min(got.length, 2), heard: some(got.at(-1)),
    };
  }

  async function snapshot() {
    const { misses } = await requests.looks();
    return {
      attempts: phases.length, first: phases[0], second: phases[1] ?? "Going", readable, reachable: desk.reachable, present: desk.live.has(AGENT),
      a: await request("A", misses), b: await request("B", misses), looked, late, wrong,
    };
  }

  async function look() {
    const open = [];
    for (const which of ["A", "B"]) if (await isOpen(which)) open.push(which);
    const counts = Object.fromEntries(open.map(which => [which, promptsOf(asked[which].id).length]));
    for (const which of open) asked[which].blind = readable ? 0 : Math.min(asked[which].blind + 1, PATIENCE);
    await it.look();
    for (const which of open) {
      const { id, attempt, blind, cancelled } = asked[which];
      for (const { text } of promptsOf(id).slice(counts[which])) {
        const news = newsIn(text);
        late ||= cancelled;
        wrong ||= news === "CannotRead" ? blind < PATIENCE : news !== newsOf(which, phases[attempt - 1]);
      }
    }
  }

  const change = phase => { phases[phases.length - 1] = phase; hub.changeRun(RUN, PHASES[phase]); };
  const now = () => phases.at(-1);

  /** False if it cannot be done now. Then nothing may have changed. */
  async function act(action, argument) {
    switch (action) {
      case "job_fails": return now() === "Going" && (change("Failing"), true);
      case "ends": return ["Going", "Failing"].includes(now()) && (change(argument ? "Passed" : "Failed"), true);
      case "rerun":
        if (phases.length > 1 || !["Passed", "Failed"].includes(now())) return false;
        phases.push("Going");
        hub.attempt(RUN, PHASES.Going);
        return true;
      case "set_readable":
        if (argument === readable) return false;
        readable = argument;
        hub.runError = readable ? null : "gh failed (1): no network";
        return true;
      case "set_reachable": return argument !== desk.reachable && (desk.reachable = argument, true);
      case "leave": return desk.live.delete(AGENT);
      case "ask": {
        if (asked[argument] !== undefined) return false;
        // Whether it may is for the real code to say.
        const answer = await it.ask(RUN, { until: UNTIL[argument] }).catch(() => ({}));
        if (answer.request === undefined) return false;
        const { id, attempt } = answer.request;
        asked[argument] = { id, attempt, cancelled: false, blind: 0 };
        return true;
      }
      case "cancel":
        if (asked[argument] === undefined || !await requests.remove(asked[argument].id)) return false;
        asked[argument].cancelled = true;
        return true;
      case "restart": it.restart(); return true;
      case "look": await look(); return true;
      case "look_without_calls":
        hub.remaining = 999;
        await it.look();
        hub.remaining = 4_000;
        return true;
      case "look_and_lose_the_answer": {
        if (!desk.reachable || !await isOpen(argument)) return false;
        const { id, attempt, blind } = asked[argument];
        if (readable ? newsOf(argument, phases[attempt - 1]) === undefined : blind + 1 < PATIENCE) return false;
        desk.loses = id;
        await look();
        desk.loses = null;
        return true;
      }
      case "look_and_cancel": {
        if (!await isOpen(argument)) return false;
        const { gh } = it;
        it.gh = async args => {
          try {
            return await gh(args);
          } finally {
            if (args[1] !== "rate_limit") {
              await requests.remove(asked[argument].id);
              asked[argument].cancelled = true;
            }
          }
        };
        await look();
        it.gh = gh;
        return true;
      }
      default: throw new Error(`unknown action ${action}`);
    }
  }

  async function step(action, [argument]) {
    if (LEFT_OUT.has(action) || (model === "reading" && action === "ask" && argument === "B")) return false;
    if (!await act(action, argument)) return false;
    looked = action === "look" && desk.reachable;
    return true;
  }
  return { step, snapshot, dispose: it.dispose };
}

let fixture = await world();
process.on("exit", () => fixture.dispose());
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.op === "quit") break;
  let outcome;
  if (request.op === "reset") {
    fixture.dispose();
    fixture = await world();
  } else outcome = await fixture.step(request.action.split("::").pop(), request.args ?? []) ? "took" : "refused";
  console.log(JSON.stringify({ outcome, state: await fixture.snapshot() }));
}
