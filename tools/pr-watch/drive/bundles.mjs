// `spock test` starts this to replay specs/pr-bundles.spock against the real pr-watch: what it finds on GitHub, its message, its state
// file, and its client of ono-worker. Only gh and the network are made up. The arguments are the model and, if one rule is to be
// broken in the code, the name of a mutation.
//
// What is written down and what was sent are read back from there. The history that only the properties use is written down here,
// from those, as the spec writes it down.
import { createInterface } from "node:readline";
import { breakRule } from "./mutations.mjs";

const CAP = 2;
const TRIES = 2;
/** The bounds of the spec's models, so that what one of them does not do is refused here too. */
const SIZES = { bundles: { commits: 1, heads: 2 }, broken_branch: { commits: 2, heads: 1 } };
const [model, broken] = process.argv.slice(2);
if (!Object.hasOwn(SIZES, model)) throw new Error(`unknown model ${model}`);
const size = SIZES[model];
if (broken) breakRule(broken);
// Loaded after the hook, so that the broken rule is in every module.
const { MINUTE, REPO, sha } = await import("../test/support/hub.mjs");
const { Desk } = await import("../test/support/runs.mjs");
const { setup } = await import("../test/support/watch.mjs");
const { connect } = await import("../src/ono.ts");

const HOUR = 60 * MINUTE;
const NUMBERS = { One: 7, Two: 8 };
/** Two notices always fit, and three never do. */
const LONGEST = 470;

const key = notice => JSON.stringify(notice);
const has = (notices, one) => notices.some(other => key(other) === key(one));
const without = (notices, others) => notices.filter(one => !has(others, one));
const rank = notice => ["Broken", "Fails", "Passes"].indexOf(Object.keys(notice)[0]);
const sameSet = (a, b) => without(a, b).length === 0 && without(b, a).length === 0;

/** The notices of a message, as the spec has them. */
const noticesIn = text => [...text.matchAll(/default branch at (\d)\d{6}: checks failed|#(\d) at (\d)\d{6}: checks (failed|passed)/g)]
  .map(([, commit, number, head, how]) => commit !== undefined ? { Broken: Number(commit) }
    : { [how === "failed" ? "Fails" : "Passes"]: [Number(number) === NUMBERS.One ? "One" : "Two", Number(head)] });

async function world() {
  const desk = new Desk();
  let holders = 0;
  const comes = () => { desk.holder = `mac:boss${++holders}`; desk.live.add(desk.holder); };
  comes();
  let holder = desk.holder;

  /** What happens to the first message of this look. `stopped` is called when the process would hear the answer. */
  let fate = "Answered", stopped = null, left = null;
  let late = [];
  const idOf = ({ agentId, requestId }) => `${agentId} ${requestId}`;
  const post = async (url, init) => {
    const { id, params: { name, arguments: args } } = JSON.parse(init.body);
    if (name !== "agents_prompt" || left !== null) return desk.post(url, init);
    left = args.text;
    const isThere = desk.taken.has(idOf(args));
    const refuse = (code, retry) => ({ ok: true, status: 200, text: async () => JSON.stringify({
      jsonrpc: "2.0", id, result: { isError: true, structuredContent: { error: { code, message: "no", retry } } },
    }) });
    if (stopped !== null) {
      if (fate === "AnswerLost") await desk.post(url, init);
      stopped();
      return new Promise(() => {});
    }
    switch (fate) {
      case "Answered": return desk.post(url, init);
      case "AnswerLost":
        await desk.post(url, init);
        // As ono-worker says it when it cannot tell.
        return refuse("internal", "unknown");
      case "Delayed":
        if (!isThere) late.push(args);
        throw new Error("the operation timed out");
      case "NeverCame": throw new Error("no network");
      case "Refused": return isThere ? desk.post(url, init) : refuse("busy", "safe");
      default: throw new Error(`unknown fate ${fate}`);
    }
  };

  const it = setup({
    ono: connect(new URL("https://worker.test/mcp"), "token", post), defaultBranch: true, maxWakesPerHour: CAP, limits: { longest: LONGEST, tries: TRIES },
  });
  const { hub } = it;
  hub.land(9);
  hub.commitChecks(9, { a: "SUCCESS" });
  for (const number of Object.values(NUMBERS)) hub.open(number, { headRefOid: sha(9) });
  await it.watcher.poll();

  let brokenCommits = 0;
  const heads = { One: { n: 0, fails: false }, Two: { n: 0, fails: false } };
  let heard = [], hourBegan = 0;
  const history = { lost: false, twice: false, stale: false, disordered: false };

  const isTrue = () => [
    ...Array.from({ length: brokenCommits }, (_, n) => ({ Broken: n + 1 })),
    ...Object.entries(heads).filter(([, { n }]) => n > 0).map(([pull, { n, fails }]) => ({ [fails ? "Fails" : "Passes"]: [pull, n] })),
  ];
  /** The state file, in the words of the spec. */
  function written() {
    const saved = JSON.parse(it.saved);
    const { prs } = saved.repos[REPO];
    const sending = saved.sending.p1;
    // What another agent was sent is nothing to this one.
    const isOurs = sending !== undefined && sending.agentId === holder;
    return {
      told: isTrue().filter(notice => {
        if ("Broken" in notice) return saved.told[REPO].includes(sha(notice.Broken));
        const [pull, n] = Object.values(notice)[0];
        const pr = prs[NUMBERS[pull]];
        return pr.headSha === sha(n) && pr.announced.length > 0;
      }),
      wakes: (saved.wakes.p1 ?? []).filter(at => hub.now - at < HOUR).length,
      tries: isOurs ? sending.tries.map(({ text }) => noticesIn(text)) : [],
      id: isOurs ? idOf(sending) : null,
    };
  }

  function snapshot() {
    const { id, ...state } = written();
    const taken = id === null ? undefined : desk.taken.get(id);
    const waiting = taken === undefined ? late.filter(args => idOf(args) === id).map(({ text }) => noticesIn(text)) : [];
    return {
      broken: brokenCommits, one: heads.One, two: heads.Two, vacant: desk.holder === null, ...state,
      taken: taken === undefined ? null : { Some: noticesIn(taken) },
      late: waiting.filter((one, index) => waiting.findIndex(other => sameSet(one, other)) === index),
      heard, got: Math.min(CAP + 1, desk.prompts.slice(hourBegan).filter(({ agentId }) => agentId === holder).length), ...history,
    };
  }

  /** Writes down what the orchestrator has got since `count`. */
  function hears(count) {
    for (const { text } of desk.prompts.slice(count)) {
      const notices = noticesIn(text);
      history.twice ||= notices.some(one => has(heard, one));
      heard = [...heard, ...without(notices, heard)];
    }
  }

  async function look(how, stops) {
    const before = written();
    const pending = without(isTrue(), before.told);
    const count = desk.prompts.length;
    [fate, left] = [how, null];
    if (stops) {
      const stop = new Promise(resolve => { stopped = resolve; });
      await Promise.race([it.watcher.poll(), stop]);
      stopped = null;
      it.restart();
    } else await it.watcher.poll();
    hears(count);
    if (left !== null) {
      const message = noticesIn(left);
      const isNew = !before.tries.some(one => sameSet(one, message));
      history.stale ||= before.tries.length < TRIES && without(message, pending).length > 0;
      history.disordered ||= isNew && without(pending, message).some(waits => message.some(goes => rank(waits) < rank(goes)));
    }
    history.lost ||= without(written().told, before.told).some(one => !has(heard, one));
  }

  async function step(action, [first, second]) {
    switch (action) {
      case "branch_breaks":
        if (brokenCommits === size.commits) return false;
        hub.land(++brokenCommits);
        hub.commitChecks(brokenCommits, { a: "FAILURE" });
        return true;
      case "push": {
        const head = heads[first];
        if (head.n === size.heads) return false;
        heads[first] = { n: head.n + 1, fails: second };
        hub.push(NUMBERS[first], head.n + 1);
        hub.checks(NUMBERS[first], { a: second ? "FAILURE" : "SUCCESS" });
        return true;
      }
      case "hour_passes": {
        const { wakes, got } = snapshot();
        if (wakes === 0 && got === 0) return false;
        hub.now += HOUR;
        hourBegan = desk.prompts.length;
        return true;
      }
      case "holder_ends":
        if (desk.holder === null) return false;
        desk.holder = null;
        return true;
      case "successor_comes":
        if (desk.holder !== null) return false;
        comes();
        [holder, heard] = [desk.holder, []];
        return true;
      case "comes_late": {
        const { id } = written();
        const found = late.find(args => idOf(args) === id && !desk.taken.has(id) && sameSet(noticesIn(args.text), first));
        if (found === undefined) return false;
        late = late.filter(args => idOf(args) !== id || !sameSet(noticesIn(args.text), first));
        const count = desk.prompts.length;
        await desk.post(null, { body: JSON.stringify({ id: 1, params: { name: "agents_prompt", arguments: found } }) });
        hears(count);
        return true;
      }
      case "look":
        await look(first, false);
        return true;
      case "look_and_stop":
        await look(first ? "AnswerLost" : "NeverCame", true);
        return true;
      default: return false;
    }
  }

  return { step, snapshot };
}

let fixture = await world();
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.op === "quit") break;
  let outcome;
  if (request.op === "reset") fixture = await world();
  else outcome = await fixture.step(request.action.split("::").pop(), request.args ?? []) ? "took" : "refused";
  console.log(JSON.stringify({ outcome, state: fixture.snapshot() }));
}
