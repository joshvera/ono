// `spock test` starts this to replay specs/pr-watch.spock against the real watcher, with the GitHub of the tests in place
// of `gh`. With the name of a mutation, it replays a copy of the code with that rule broken.
//
// What the state file has and what was sent are read back from the real code. The history that only the properties use is
// written down here, from those, as the spec writes it down.
import { createHash } from "node:crypto";
import { createInterface } from "node:readline";
import { breakRule } from "./mutations.mjs";

const [model, broken] = process.argv.slice(2);
/** The bounds of the spec's models, so that what one of them does not do is refused here too. */
const SIZES = {
  gate: { heads: 2, required: ["Absent", "Running", "Passed", "Skipped", "Failed"], optional: ["Absent", "Running", "Passed"],
    mutable: ["Pass", "Unverified"], comments: 0, others: false, merge: false },
  failures: { heads: 1, required: ["Absent", "Passed", "Failed"], optional: ["Absent", "Passed", "Failed"],
    mutable: [], comments: 0, others: false, merge: false },
  muted_checks: { heads: 1, required: ["Absent", "Passed", "Failed"], optional: ["Absent", "Passed"],
    mutable: ["Fail", "PassAfter", "Missing", "Unverified"], comments: 0, others: false, merge: false },
  muted_others: { heads: 2, required: ["Absent", "Passed"], optional: ["Absent", "Passed"],
    mutable: ["Conflicting", "Activity", "Merged"], comments: 2, others: true, merge: true },
};
if (!Object.hasOwn(SIZES, model)) throw new Error(`unknown model ${model}`);
const size = SIZES[model];
if (broken) breakRule(broken);
// Loaded after the hook, so that the broken rule is in every module.
const { MINUTE, REPO, sha } = await import("../test/support/hub.mjs");
const { setup } = await import("../test/support/watch.mjs");

const NUMBER = 7;
const KINDS = {
  Pass: "checks-pass", Fail: "checks-fail", PassAfter: "checks-pass-after", Missing: "checks-missing", Unverified: "checks-unverified",
  Conflicting: "conflicting", Activity: "activity", Merged: "merged",
};
const CONCLUSIONS = { Passed: "SUCCESS", Skipped: "SKIPPED", Failed: "FAILURE", Running: "" };

/** As the code names a set of failed checks. */
const digest = names => createHash("sha256")
  .update(JSON.stringify(names.map(name => JSON.stringify(["CI", name])).sort())).digest("hex").slice(0, 8);
const FAILING = { [digest(["required"])]: "OfRequired", [digest(["optional"])]: "OfOptional", [digest(["optional", "required"])]: "OfBoth" };

/** An event of the spec from the name that the code has for it. */
function eventOf(name) {
  const [, kind, set] = /^checks-(fail|pass-after|missing|unverified)(?:-([0-9a-f]{8}))?$/.exec(name) ?? [];
  if (kind === "fail" || kind === "pass-after") return { [kind === "fail" ? "Fails" : "PassesAfter"]: FAILING[set] };
  if (kind !== undefined) return { [kind === "missing" ? "IsMissing" : "IsUnverified"]: set === undefined ? null : { Some: FAILING[set] } };
  if (name.startsWith("activity-")) return "Comments";
  return { "checks-pass": "Passes", conflicting: "Conflicts", merged: "IsMerged" }[name];
}
const kindOf = event => {
  const name = typeof event === "string" ? event : Object.keys(event)[0];
  return { Passes: "Pass", Fails: "Fail", PassesAfter: "PassAfter", IsMissing: "Missing", IsUnverified: "Unverified", Conflicts: "Conflicting", Comments: "Activity", IsMerged: "Merged" }[name];
};
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

async function world() {
  const it = setup({ passWhenRequired: true, maxWakesPerHour: 1_000_000 });
  const { hub } = it;
  await it.watcher.poll();
  hub.open(NUMBER);
  hub.require("main", { rules: ["required"] });
  await it.watcher.poll();

  const absent = () => ({ result: "Absent", completedAt: null });
  let head = 1, comments = 0, conflicts = false, merged = false, isProtected = true, readable = true, looked = false;
  const checks = { required: absent(), optional: absent() };
  let sent = [], doubted = false;
  const history = {
    certain: [], muted_away: [], muted_comments: 0, muted_conflict: false, early: false, hasty: false, told_old: false, late_missing: false,
  };

  const isFresh = ({ completedAt }) => completedAt !== null && hub.now - completedAt < 30 * MINUTE;
  const check = one => ({ result: one.result, is_fresh: isFresh(one) });
  const iso = at => new Date(at).toISOString();
  const report = () => hub.change(NUMBER, {
    statusCheckRollup: Object.entries(checks).filter(([, { result }]) => result !== "Absent").map(([name, { result, completedAt }]) => ({
      __typename: "CheckRun", name, workflowName: "CI", status: result === "Running" ? "IN_PROGRESS" : "COMPLETED",
      conclusion: CONCLUSIONS[result], startedAt: iso((completedAt ?? hub.now) - MINUTE),
      completedAt: completedAt === null ? "0001-01-01T00:00:00Z" : iso(completedAt),
    })),
  });

  /** The state file, in the words of the spec. */
  function written() {
    const pr = JSON.parse(it.saved).repos[REPO].prs[NUMBER];
    const known = Array.from({ length: size.heads }, (_, n) => n + 1).find(n => sha(n) === pr.headSha);
    const failure = pr.announced.findLast(name => name.startsWith("checks-fail-"));
    return {
      known, announced: pr.announced.map(eventOf),
      failure: failure === undefined ? null : { Some: eventOf(failure).Fails },
      seen_comments: pr.trusted + pr.outsiders, seen_conflicts: pr.mergeable === "CONFLICTING", seen_merged: pr.state === "MERGED",
    };
  }

  const snapshot = () => ({
    head, required: check(checks.required), optional: check(checks.optional), comments, conflicts, merged,
    protected: isProtected, readable, waits: it.passWhenRequired,
    muted: Object.keys(KINDS).filter(kind => it.mute.includes(KINDS[kind])),
    ...written(), sent, doubted, looked, ...history,
  });

  /** One poll, and what it shows of what has happened. */
  async function look() {
    const before = written();
    const wasMerged = before.seen_merged;
    // Nothing of the old head is told when the new one is looked at.
    const told = before.known === head ? before.announced : [];
    const failure = before.known === head && before.failure !== null ? before.failure.Some : null;
    const passEvent = failure === null ? "Passes" : { PassesAfter: failure };
    const isOld = !isFresh(checks.required) && !isFresh(checks.optional);
    const hasRequired = checks.required.result === "Passed" || checks.required.result === "Skipped";
    const count = it.ono.prompts.length;
    const logged = it.log.length;

    await it.watcher.poll();

    const after = written();
    const prompts = it.ono.prompts.slice(count);
    // All that is sent at once is one message.
    const lines = prompts.flatMap(({ text }) => text.split("\n").filter(one => one.includes(`#${NUMBER} at `)));
    sent = it.log.slice(logged).filter(({ result }) => result === "delivered").map(({ event }) => eventOf(event));
    if (lines.length !== sent.length) throw new Error("the log does not say what was sent");
    doubted = lines.some(line => line.includes("could not be read"));
    looked = true;
    if (!merged && after.known !== before.known) history.certain = [];

    for (const [index, event] of sent.entries()) {
      const doubt = lines[index].includes("could not be read");
      const wasMuted = event === "Conflicts" ? history.muted_conflict
        : event === "Comments" ? comments <= history.muted_comments
        : history.muted_away.some(([at, one]) => at === head && same(one, event));
      // A failure in the same poll is no pass, so what was the name of the pass before it holds.
      const isPass = same(event, passEvent);
      if (isPass && !doubt) history.certain.push(event);
      history.early ||= isPass && it.passWhenRequired && isProtected && !hasRequired;
      history.hasty ||= (doubt || kindOf(event) === "Missing") && !isOld;
      history.told_old ||= wasMuted;
      history.late_missing ||= kindOf(event) === "Missing" && told.some(one => same(one, passEvent));
    }

    // What is written down without a prompt was muted. A broken copy that writes nothing down shows as a divergence.
    const quiet = event => it.mute.includes(KINDS[kindOf(event)]) && !sent.some(one => same(one, event));
    const away = [];
    if (!wasMerged && merged) {
      if (quiet("IsMerged")) away.push("IsMerged");
    } else if (!wasMerged) {
      const known = after.known === before.known ? before.announced : [];
      away.push(...after.announced.filter(event => event !== "Conflicts" && !known.some(one => same(one, event)) && quiet(event)));
      if (after.seen_comments > before.seen_comments && quiet("Comments")) history.muted_comments = after.seen_comments;
      if (!conflicts) history.muted_conflict = false;
      else if (!before.seen_conflicts && after.seen_conflicts && quiet("Conflicts")) history.muted_conflict = true;
    }
    for (const event of away) {
      // Without a prompt there is no text to see a doubt in, only the name.
      if (same(event, passEvent)) history.certain.push(event);
      if (!history.muted_away.some(([at, one]) => at === head && same(one, event))) history.muted_away.push([head, event]);
    }
  }

  async function step(action, [argument]) {
    if (action === "look") {
      await look();
      return true;
    }
    const change = {
      push: () => !merged && head < size.heads && (() => {
        head += 1;
        Object.assign(checks, { required: absent(), optional: absent() });
        hub.push(NUMBER, head);
      }),
      set_required: () => setCheck("required"),
      set_optional: () => setCheck("optional"),
      time_passes: () => (isFresh(checks.required) || isFresh(checks.optional)) && (() => { hub.now += 30 * MINUTE; }),
      comment: () => size.others && !merged && comments < size.comments && (() => { comments += 1; hub.comment(NUMBER, "joshvera"); }),
      set_conflicts: () => size.others && !merged && argument !== conflicts && (() => {
        conflicts = argument;
        hub.change(NUMBER, { mergeable: argument ? "CONFLICTING" : "MERGEABLE" });
      }),
      merge: () => size.merge && !merged && (() => { merged = true; hub.change(NUMBER, { state: "MERGED" }); }),
      set_protected: () => argument !== isProtected && (() => {
        isProtected = argument;
        hub.require("main", { rules: argument ? ["required"] : [] });
      }),
      set_readable: () => argument !== readable && (() => {
        readable = argument;
        hub.branchError = argument ? null : "gh failed (1): HTTP 403";
      }),
      set_waits: () => argument !== it.passWhenRequired && (() => { it.passWhenRequired = argument; it.restart(); }),
      mute: () => size.mutable.includes(argument) && !it.mute.includes(KINDS[argument]) && (() => { it.mute = [...it.mute, KINDS[argument]]; it.restart(); }),
      unmute: () => it.mute.includes(KINDS[argument]) && (() => { it.mute = it.mute.filter(one => one !== KINDS[argument]); it.restart(); }),
    }[action]?.();
    if (!change) return false;
    change();
    [sent, doubted, looked] = [[], false, false];
    return true;

    function setCheck(name) {
      return !merged && size[name].includes(argument) && argument !== checks[name].result && (() => {
        const hasEnded = argument !== "Absent" && argument !== "Running";
        // Long enough ago that all green has lasted.
        checks[name] = { result: argument, completedAt: hasEnded ? hub.now - MINUTE : null };
        report();
      });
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
