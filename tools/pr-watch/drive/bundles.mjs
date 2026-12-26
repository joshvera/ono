// `spock test` starts this to replay specs/pr-bundles.spock against the real pr-watch: what it finds on GitHub, its message, its state
// file, and its client of ono-worker. Only gh, the heartbeat, the clock and the network are made up. The arguments are the model and, if one
// rule is to be broken in the code, the name of a mutation.
//
// What is written down and what was sent are read back from there. The rest of the history follows from that, so the spec works it out itself.
import { createHash } from "node:crypto";
import { createInterface } from "node:readline";
import { breakRule } from "./mutations.mjs";

/** The bounds of the spec's models, so that what one of them does not do is refused here too. */
const BUNDLES = {
  pulls: ["One", "Two"], commits: 1, heads: 2, checks: ["Red", "Green"], reruns: false, conflicts: false, ends: [], comments: 0, outages: 0,
  mutable: [], holdersChange: true, ghFails: false, room: 2, cap: 2,
};
const ONE = { ...BUNDLES, pulls: ["One"], checks: ["Running"], holdersChange: false, ghFails: true, room: 9, cap: 0 };
const RERUNS = { ...ONE, heads: 1, reruns: true };
const SIZES = {
  bundles: BUNDLES,
  broken_branch: { ...BUNDLES, commits: 2, heads: 1 },
  conflicts: { ...ONE, conflicts: true, mutable: ["Conflicting"] },
  ends: { ...ONE, ends: ["Merged", "Closed"], mutable: ["Merge", "Close"] },
  comments: { ...ONE, heads: 0, comments: 3, mutable: ["Activity"] },
  reruns: { ...RERUNS, checks: ["Running", "Red", "Green", "Lacking", "Unreadable"], mutable: ["Pass"] },
  muted_failures: { ...RERUNS, checks: ["Red", "Green", "Lacking"], mutable: ["Fail", "PassAfter"] },
  muted_doubts: { ...RERUNS, commits: 0, checks: ["Red", "Lacking", "Unreadable"], mutable: ["Missing", "Unverified"] },
  silence: { ...ONE, pulls: [], commits: 2, outages: 2 },
  all_kinds: { ...ONE, heads: 1, checks: ["Red", "Green"], conflicts: true, ends: ["Closed"], comments: 1, ghFails: false },
};
const TRIES = 2;
const [model, broken] = process.argv.slice(2);
if (!Object.hasOwn(SIZES, model)) throw new Error(`unknown model ${model}`);
const size = SIZES[model];
if (broken) breakRule(broken);
// Loaded after the hook, so that the broken rule is in every module.
const { Hub, MINUTE, REPO, sha } = await import("../test/support/hub.mjs");
const { Desk } = await import("../test/support/runs.mjs");
const { setup } = await import("../test/support/watch.mjs");
const { connect } = await import("../src/ono.ts");

const HOUR = 60 * MINUTE;
/** Each pull request is in a repository of its own, both of one project. The default branch is that of the first. */
const PLACES = { One: { repo: REPO, number: 7 }, Two: { repo: "example/other", number: 8 } };
/** Two notices always fit, and three never do. */
const LIMITS = { tries: TRIES, ...(size.room === 2 ? { longest: 470 } : {}) };
const KINDS = {
  Fail: "checks-fail", Pass: "checks-pass", PassAfter: "checks-pass-after", Missing: "checks-missing", Unverified: "checks-unverified",
  Conflicting: "conflicting", Activity: "activity", Merge: "merged", Close: "closed",
};
const ENDS = { OPEN: "Open", MERGED: "Merged", CLOSED: "Closed" };
const LONG_AGO = 31 * MINUTE;

const key = notice => JSON.stringify(notice);
const without = (notices, others) => notices.filter(one => !others.some(other => key(other) === key(one)));
const sameSet = (a, b) => without(a, b).length === 0 && without(b, a).length === 0;
/** The first head is the one of the baseline. */
const shaOf = head => sha(head === 0 ? 9 : head);
const headOf = full => Number(full[0]) % 9;
const some = value => value === null || value === undefined ? null : { Some: value };

async function world() {
  const desk = new Desk();
  let holders = 0;
  const comes = () => { desk.holder = `mac:boss${++holders}`; desk.live.add(desk.holder); };
  comes();
  let holder = desk.holder;

  // ─── GitHub and host-watch ─────────────────────────────────────────────────

  const hubs = Object.fromEntries(Object.values(PLACES).map(({ repo }) => [repo, new Hub()]));
  /** The repositories whose pull requests cannot be read at this look. */
  let unread = [];
  const clock = {
    get now() { return hubs[REPO].now; },
    passes(ms) { for (const hub of Object.values(hubs)) hub.now += ms; },
    gh: async args => {
      const words = args.join(" ");
      const repo = Object.keys(hubs).find(one => words.includes(one) || words.includes(`owner=${one.split("/")[0]} -f name=${one.split("/")[1]}`));
      if (args[0] === "pr" && unread.includes(repo)) throw new Error("gh failed (1): no answer");
      if (words.includes("branches/unreadable")) throw new Error("gh failed (1): HTTP 403");
      return hubs[repo].gh(args);
    },
  };
  let brokenCommits = 0;
  const pulls = Object.fromEntries(size.pulls.map(pull => [pull, { head: 0, checks: "Running", conflicts: false, comments: [], written: 0, end: "Open" }]));
  const hubOf = pull => hubs[PLACES[pull].repo];
  const change = (pull, fields) => hubOf(pull).change(PLACES[pull].number, fields);
  function setChecks(pull, checks) {
    const { number } = PLACES[pull];
    pulls[pull].checks = checks;
    change(pull, { baseRefName: { Lacking: "strict", Unreadable: "unreadable" }[checks] ?? "main" });
    const conclusion = { Running: null, Red: "FAILURE" }[checks];
    hubOf(pull).checks(number, { a: conclusion === undefined ? "SUCCESS" : conclusion }, checks === "Lacking" || checks === "Unreadable" ? LONG_AGO : MINUTE);
  }
  /** Which comments an event of activity is about, as the code names them. */
  const byDigest = new Map();
  function setComments(pull, comments) {
    pulls[pull].comments = comments;
    const ids = hubOf(pull).prs.get(PLACES[pull].number).comments.map(({ id }) => id);
    byDigest.set(createHash("sha256").update(JSON.stringify(ids.sort())).digest("hex").slice(0, 8), comments);
  }

  let host = { is: "Beats", outage: 0 };
  /** By outage, how the code names it: when the file was last touched, and when it was first seen to be gone. */
  const byBeat = new Map(), bySince = new Map();
  const beatOf = () => ({
    Beats: () => Math.floor(clock.now / 1_000) + 10_000_000,
    // Always as many minutes ago, so that every outage is told in the same words.
    Stopped: () => Math.floor(clock.now / 1_000) - 600 + host.outage,
    Gone: () => null,
  })[host.is]();

  // ─── ono-worker and the network ────────────────────────────────────────────

  /** What happens to the first message of this look, and to what is asked after it. `stopped` is called when the process would hear the answer. */
  let fate = "Answered", stopped = null, first = null;
  let late = [];
  const idOf = ({ agentId, requestId }) => `${agentId} ${requestId}`;
  const post = async (url, init) => {
    const { id, params: { name, arguments: args } } = JSON.parse(init.body);
    if (name === "projects_get" && fate === "HolderUnknown") throw new Error("no network");
    if (name !== "agents_prompt") return desk.post(url, init);
    const refuse = (code, retry) => ({ ok: true, status: 200, text: async () => JSON.stringify({
      jsonrpc: "2.0", id, result: { isError: true, structuredContent: { error: { code, message: "no", retry } } },
    }) });
    if (first !== null) {
      if (fate === "NoAnswerToTheQuestion") throw new Error("no network");
      return fate === "QuestionRefused" ? refuse("unknownAgent", "never") : desk.post(url, init);
    }
    first = args.text;
    remembers(args);
    const isThere = desk.taken.has(idOf(args));
    if (stopped !== null) {
      if (fate === "AnswerLost") await desk.post(url, init);
      stopped();
      return new Promise(() => {});
    }
    switch (fate) {
      case "AnswerLost":
        await desk.post(url, init);
        // As ono-worker says it when it cannot tell.
        return refuse("internal", "unknown");
      case "Delayed":
        if (!isThere) late.push(args);
        throw new Error("the operation timed out");
      case "NeverCame": throw new Error("no network");
      // It looks for the agent before it looks for the ID.
      case "Refused": return isThere ? refuse("unknownAgent", "never") : refuse("busy", "safe");
      default: return desk.post(url, init);
    }
  };

  const it = setup({
    hub: clock, others: size.pulls.includes("Two") ? { [PLACES.Two.repo]: "p1" } : {},
    ono: connect(new URL("https://worker.test/mcp"), "token", post), defaultBranch: true, passWhenRequired: true,
    hostWatch: { projectId: "p1", heartbeat: "/beat" }, maxWakesPerHour: size.cap === 0 ? 1_000_000 : size.cap, limits: LIMITS,
  });
  hubs[REPO].land(9);
  hubs[REPO].commitChecks(9, { a: "SUCCESS" });
  for (const pull of size.pulls) {
    hubOf(pull).open(PLACES[pull].number, { headRefOid: shaOf(0) });
    hubOf(pull).require("strict", { rules: ["b"] });
  }
  it.beat = beatOf();
  await it.watcher.poll();
  let hourBegan = 0;

  // ─── What the state file and the messages say, in the words of the spec ────

  function eventOf(name) {
    const [, kind, set] = /^checks-(fail|pass-after|pass|missing|unverified)(?:-([0-9a-f]{8}))?$/.exec(name) ?? [];
    if (kind === "fail") return "Fails";
    if (kind === "pass" || kind === "pass-after") return { Passes: kind === "pass-after" };
    if (kind !== undefined) return { [kind === "missing" ? "Lacks" : "CannotTell"]: set !== undefined };
    if (name.startsWith("activity-")) return { Grows: byDigest.get(name.slice("activity-".length)) };
    return { conflicting: "Conflicts", merged: { Ends: "Merged" }, closed: { Ends: "Closed" } }[name];
  }
  const pullOf = repo => Object.keys(PLACES).find(pull => PLACES[pull].repo === repo);
  function noticeOf({ id, event, repo, about, headSha }) {
    if (about === "branch") return { Broken: headOf(headSha) };
    if (about === "pull") return { About: [pullOf(repo), headOf(headSha), eventOf(event)] };
    const [, since, beat] = /^pr-watch:host-watch:(?:missing-(\d+)|(\d+)):silent$/.exec(id);
    return { Silent: beat === undefined ? [bySince.get(Number(since)), true] : [byBeat.get(Number(beat)), false] };
  }
  /** What an agent can tell from a line, to see that a message says what is written down about it. */
  const PATTERNS = {
    Fails: "checks failed", Passes: "checks passed", Lacks: "checks are not complete", CannotTell: "what its base branch requires could not be read",
    Conflicts: "conflicts with its base branch", Grows: "\\d new comments? or reviews?", Ends: "(?:merged|closed without a merge)",
  };
  function patternOf(notice) {
    if ("Broken" in notice) return `default branch at ${shaOf(notice.Broken).slice(0, 7)}: checks failed`;
    if ("Silent" in notice) return notice.Silent[1] ? "host-watch has no heartbeat file" : "host-watch has given no sign of life";
    const [pull, head, event] = notice.About;
    const { repo, number } = PLACES[pull];
    return `${repo}#${number} at ${shaOf(head).slice(0, 7)}: ${PATTERNS[typeof event === "string" ? event : Object.keys(event)[0]]}`;
  }
  /** Empty, which no message is, if the text is about anything else. */
  const agreed = (text, notices) => {
    const lines = text.split("\n").filter(line => / at \d{7}: |host-watch has /.test(line));
    return lines.length === notices.length && notices.every(notice => lines.some(line => new RegExp(patternOf(notice)).test(line))) ? notices : [];
  };

  const readTries = ({ tries }) => tries.map(({ text, notices, ifTaken }) => ({ text, notices: agreed(text, notices.map(noticeOf)), ifTaken }));
  /** What is written down about a message when it is sent, by its ID and words. In other messages the same words can be about something else. */
  const written = new Map();
  const wordsOf = args => `${idOf(args)} ${args.text}`;
  const remembers = args => {
    // The first one, which is what ono-worker has if a broken copy gives two the same words. Or it may not have written it down at all.
    const found = readTries(JSON.parse(it.saved).sending.p1 ?? { tries: [] }).find(({ text }) => text === args.text);
    written.set(wordsOf(args), found?.notices ?? written.get(wordsOf(args)) ?? []);
  };
  const noticesIn = args => written.get(wordsOf(args));

  const knownOf = ({ headSha, announced, mergeable, trusted, outsiders, state }) => ({
    head: headOf(headSha), announced: announced.map(eventOf), conflicts: mergeable === "CONFLICTING", comments: trusted + outsiders, end: ENDS[state],
  });
  const knownIn = prsOf => size.pulls.flatMap(pull => {
    const one = prsOf(PLACES[pull].repo)?.[PLACES[pull].number];
    return one === undefined ? [] : [[pull, knownOf(one)]];
  });
  const silenceOf = silence => some(silence === null ? null : silence === 0 ? 0 : byBeat.get(silence));

  /** The state file. */
  function readState() {
    const saved = JSON.parse(it.saved);
    const sending = saved.sending.p1;
    // What another agent was sent is nothing to this one.
    const isOurs = sending !== undefined && sending.agentId === holder;
    return {
      id: isOurs ? idOf(sending) : null,
      told: Array.from({ length: brokenCommits }, (_, n) => n + 1).filter(commit => saved.told[REPO].includes(sha(commit))),
      known: knownIn(repo => saved.repos[repo]?.prs),
      silence: silenceOf(saved.silence),
      missing: saved.missingSince === null ? 0 : bySince.get(Math.floor(saved.missingSince / 1_000)),
      wakes: size.cap === 0 ? 0 : (saved.wakes.p1 ?? []).filter(at => clock.now - at < HOUR).length,
      tries: isOurs ? readTries(sending).map(({ notices, ifTaken }) => ({
        notices, known: knownIn(repo => ifTaken.prs[repo]), silence: silenceOf(ifTaken.silence),
      })) : [],
    };
  }

  function snapshot() {
    const { id, ...state } = readState();
    const taken = desk.prompts.find(args => idOf(args) === id);
    const waiting = taken === undefined ? late.filter(args => idOf(args) === id).map(noticesIn) : [];
    const heard = desk.prompts.filter(({ agentId }) => agentId === holder);
    return {
      broken: brokenCommits, pulls: Object.entries(pulls), host, muted: Object.keys(KINDS).filter(kind => it.mute.includes(KINDS[kind])),
      vacant: desk.holder === null, ...state,
      taken: taken === undefined ? null : { Some: noticesIn(taken) },
      late: waiting.filter((one, index) => waiting.findIndex(other => sameSet(one, other)) === index),
      heard: heard.flatMap(noticesIn).filter((one, index, all) => all.findIndex(other => key(other) === key(one)) === index),
      got: size.cap === 0 ? 0 : Math.min(size.cap + 1, desk.prompts.slice(hourBegan).filter(({ agentId }) => agentId === holder).length),
    };
  }

  // ─── The steps ─────────────────────────────────────────────────────────────

  async function look(how, withoutReading, stops) {
    [fate, first, unread] = [how, null, withoutReading.map(pull => PLACES[pull].repo)];
    const sawItGone = JSON.parse(it.saved).missingSince !== null;
    if (host.is === "Gone" && !sawItGone) bySince.set(Math.floor(clock.now / 1_000), host.outage);
    if (stops) {
      const stop = new Promise(resolve => { stopped = resolve; });
      await Promise.race([it.watcher.poll(), stop]);
      stopped = null;
      it.restart();
    } else await it.watcher.poll();
    [fate, unread] = ["Answered", []];
    // By the next look it has been gone for long enough. Otherwise the clock stands still.
    if (host.is === "Gone" && !sawItGone) clock.passes(6 * MINUTE);
  }

  function setHost(is, outage) {
    host = { is, outage };
    it.beat = beatOf();
    if (is === "Stopped") byBeat.set(it.beat, outage);
  }

  function mutes(kinds) {
    it.mute = kinds;
    it.restart();
  }

  /** Each returns false if the spec does not allow the step. */
  const steps = {
    branch_breaks() {
      if (brokenCommits === size.commits) return false;
      hubs[REPO].land(++brokenCommits);
      hubs[REPO].commitChecks(brokenCommits, { a: "FAILURE" });
    },
    push(pull, checks) {
      const live = pulls[pull];
      if (live?.end !== "Open" || live.head === size.heads || !size.checks.includes(checks)) return false;
      live.head += 1;
      change(pull, { headRefOid: shaOf(live.head) });
      setChecks(pull, checks);
    },
    checks_change(pull, checks) {
      const live = pulls[pull];
      if (!size.reruns || live?.end !== "Open" || live.head === 0 || live.checks === checks || !size.checks.includes(checks)) return false;
      setChecks(pull, checks);
    },
    set_conflicts(pull, conflicts) {
      const live = pulls[pull];
      if (!size.conflicts || live?.end !== "Open" || live.conflicts === conflicts) return false;
      live.conflicts = conflicts;
      change(pull, { mergeable: conflicts ? "CONFLICTING" : "MERGEABLE" });
    },
    comment(pull) {
      const live = pulls[pull];
      if (live?.end !== "Open" || live.written === size.comments) return false;
      live.written += 1;
      hubOf(pull).comment(PLACES[pull].number, live.written === 3 ? "stranger" : "joshvera");
      setComments(pull, [...live.comments, live.written]);
    },
    uncomment(pull) {
      const live = pulls[pull];
      if (live?.end !== "Open" || live.comments.length === 0) return false;
      hubOf(pull).uncomment(PLACES[pull].number);
      setComments(pull, live.comments.slice(0, -1));
    },
    finish(pull, end) {
      const live = pulls[pull];
      if (live?.end !== "Open" || !size.ends.includes(end)) return false;
      live.end = end;
      change(pull, { state: end.toUpperCase() });
    },
    reopen(pull) {
      if (pulls[pull]?.end !== "Closed") return false;
      pulls[pull].end = "Open";
      change(pull, { state: "OPEN" });
    },
    host_stops() {
      if (host.is !== "Beats" || host.outage === size.outages) return false;
      setHost("Stopped", host.outage + 1);
    },
    heartbeat_goes() {
      if (host.is === "Gone" || (host.is === "Beats" && host.outage === size.outages)) return false;
      setHost("Gone", host.is === "Beats" ? host.outage + 1 : host.outage);
    },
    host_runs() {
      if (host.is === "Beats") return false;
      setHost("Beats", host.outage);
    },
    mute(kind) {
      if (!size.mutable.includes(kind) || it.mute.includes(KINDS[kind])) return false;
      mutes([...it.mute, KINDS[kind]]);
    },
    unmute(kind) {
      if (!it.mute.includes(KINDS[kind])) return false;
      mutes(it.mute.filter(one => one !== KINDS[kind]));
    },
    hour_passes() {
      const { wakes, got } = snapshot();
      if (wakes === 0 && got === 0) return false;
      clock.passes(HOUR);
      hourBegan = desk.prompts.length;
    },
    holder_ends() {
      if (!size.holdersChange || desk.holder === null) return false;
      desk.holder = null;
    },
    successor_comes() {
      if (desk.holder !== null) return false;
      comes();
      holder = desk.holder;
    },
    async comes_late(message) {
      const { id } = readState();
      const isIt = args => idOf(args) === id && sameSet(noticesIn(args), message);
      const found = late.find(isIt);
      if (found === undefined || desk.taken.has(id)) return false;
      late = late.filter(args => !isIt(args));
      await desk.post(null, { body: JSON.stringify({ id: 1, params: { name: "agents_prompt", arguments: found } }) });
    },
    async look(how, withoutReading) {
      if (withoutReading.some(pull => !size.pulls.includes(pull)) || (withoutReading.length > 0 && !size.ghFails)) return false;
      await look(how, withoutReading, false);
    },
    async look_and_stop(arrives) {
      await look(arrives ? "AnswerLost" : "NeverCame", [], true);
    },
  };

  return { step: async (action, args) => Object.hasOwn(steps, action) && await steps[action](...args) !== false, snapshot };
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
