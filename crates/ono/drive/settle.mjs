// Drives "ono settle", onod and the shipped ono-worker in workerd through specs/settle.spock. spock test starts it with a model and,
// for a control, the rule to break.
//
// The driver has the wire between onod and the worker, and says when a message arrives. Rex and the agents' tabs are those of the worker's
// tests (test/support/onod.ts), on the same connection. An administrator is played by examples/settle.rs. No sudo runs, and /etc is not read.
import { spawn } from "node:child_process";
import { chmodSync, existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { Onod } from "../../../packages/ono-worker/test/support/onod.ts";
import { accessFor, bundled, eventually, tokenOf, Worker } from "../../../packages/ono-worker/test/support/worker.mjs";

const all = { losses: 1, agent: false, printed: false, others: false, turn: false, older: false, late: false, impatience: false, sudoAsks: true };
const models = {
  driven_run: { ...all, losses: 2, older: true },
  driven_with_losses: { ...all, losses: 2 },
  driven_with_another_attempt: { ...all, agent: true },
  driven_with_an_older_worker: { ...all, late: true },
  driven_beside_an_agent: { ...all, agent: true },
  driven_in_two_terminals: { ...all, losses: 0, printed: true, turn: true },
  driven_beside_ono_web: { ...all, others: true, turn: true },
  driven_given_up: { ...all, older: true, impatience: true },
  driven_without_a_password: { ...all, losses: 0, agent: true, printed: true, impatience: true, sudoAsks: false },
};
// [source file, expression that occurs once, replacement]
const broken = {
  an_old_approval_settles_the_next_attempt: ["ono-otp/src/host.ts",
    "const pending = draft.next.unresolved.find(other => sameKey(other.key, key));",
    "const pending = draft.next.unresolved.find(other => other.key.session === key.session);"],
  a_second_use_is_a_yes: ["ono-worker/src/account.ts", 'settle }).ok ? null : "Nobody has', 'settle }).ok ? null : null && "Nobody has'],
  the_token_of_agents_settles: ["ono-worker/src/account.ts",
    'if (principal.role !== "viewer") return refuse({ code: "forbidden" }, 403);', ""],
};

const [model, fault] = process.argv.slice(2);
const size = models[model];
if (!size) throw new Error("unknown model " + model);
const inWorker = broken[fault];

const breaking = ([path, before, after]) => ({
  name: "break-a-rule",
  setup(build) {
    let isBroken = false;
    build.onLoad({ filter: /\.ts$/ }, ({ path: found }) => {
      if (!found.endsWith("/" + path)) return undefined;
      const source = readFileSync(found, "utf8");
      if (source.split(before).length !== 2) throw new Error("stale mutation " + fault);
      isBroken = true;
      return { contents: source.replace(before, () => after), loader: "ts" };
    });
    build.onEnd(() => {
      if (!isBroken) throw new Error("nothing was broken for " + fault);
    });
  },
});
const script = await bundled("../../src/index.ts", inWorker ? [breaking(inWorker)] : []);

// ─── The programs ────────────────────────────────────────────────────────────

const [command, ...args] = fault && !inWorker ? ["node", "crates/onod/drive/mutant.mjs", "settle", fault, "daemon"]
  : ["cargo", "run", "-q", "--locked", "-p", "ono", "--example", "settle", "--", "daemon"];
const host = spawn(command, args, { stdio: ["pipe", "pipe", "inherit"] });
host.on("exit", code => {
  if (code !== 0) throw new Error("onod's example ended with " + code);
});
let heard = () => {};
createInterface({ input: host.stdout }).on("line", line => heard(JSON.parse(line)));
const order = (op, more = {}) => host.stdin.write(JSON.stringify({ op, ...more }) + "\n");

const cleanups = [];
// Each run has an account of its own.
const ACCOUNTS = 1_000;
let worker, accounts = [];
async function nextAccount() {
  if (!accounts.length) {
    for (const cleanup of cleanups.splice(0)) await cleanup();
    accounts = Array.from({ length: ACCOUNTS }, (_, n) => "a" + n);
    worker = await Worker.start({ after: cleanup => cleanups.push(cleanup) }, { access: accessFor(accounts), script });
  }
  return accounts.pop();
}

// ─── One run ─────────────────────────────────────────────────────────────────

const ANSWERS = { Read: "--read", Resend: "--retry", Release: "--release" };
const ACTIONS = { read: "Read", resend: "Resend", release: "Release" };
const BEFORE_A_HELLO = ["hello_comes", "hello_is_late", "ono_settle", "agent_asks_onod", "connection_breaks"];
const some = value => value === null ? "None" : { Some: value };
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
/** Whether it came to that in time. If not, the state shows it. */
async function until(look, ms = 2_000) {
  for (const end = Date.now() + ms; Date.now() < end; await pause(1)) if (look()) return true;
  return false;
}

/** How long somebody is watched who has to go on waiting. */
const QUIET = 250;

/** What "ono settle" said, or onod to an agent. */
function saidIn(text) {
  const found = [
    [/^settled: /m, "Done"], [/Nobody has to decide about this prompt any more/, "Refused"], [/there is no prompt to/, "NoPrompt"],
    [/Nothing is settled yet/, "NeedsApproval"], [/no administrator approved it/, "NoPassword"],
    [/sudo asks for no password here/, "SudoAsksNobody"], [/is too old to settle a prompt/, "TooOld"],
    [/onod is not connected to a worker/, "NotConnected"], [/it is not known whether the prompt was settled/, "NotKnown"],
    [/the connection to the worker broke/, "Broke"], [/the approval cannot be used/, "NotApproved"],
  ].find(([words]) => words.test(text));
  if (!found) throw new Error("ono said something else: " + text);
  return found[1];
}

let runs = 0;
async function begin() {
  const account = await nextAccount();
  const viewer = tokenOf(account, "viewer");
  const tabs = new Onod("mac");
  const view = () => worker.view(account);

  // What the driver has seen, and what is on the wire. A question has its message, and the worker's answer once there is one.
  let place, link = "Up", version = "New", losses = 0, turn = false, features = "";
  let isConnected = false, connectedAt = 0, hello = null, list = null, ofRun = null, ofAgent = null, stray = null, expecting = "run";
  let run = null, agent = { waits: false, said: null }, printed = null;
  const answers = new Map();

  runs += 1;
  heard = message => {
    // An onod that has ended can still say something.
    if (message.run !== runs) return;
    switch (message.type) {
      case "started": place = message; return;
      case "connected": isConnected = true; features = message.features; return;
      case "disconnected": isConnected = false; return;
      case "answered": {
        const { type, message: error } = message.response;
        agent = { waits: false, said: type === "done" ? "Done" : type === "not_approved" ? "NotApproved" : saidIn(error) };
        ofAgent = null;
        return;
      }
      case "said": {
        const asked = message.message;
        if (asked.type === "ask_unresolved") list = { asked, answer: null };
        // The rest is about tabs, which this onod does not have.
        if (asked.type !== "decide") return;
        const question = { asked, answer: null, file: approval() };
        if (expecting === "agent" && agent.waits && !ofAgent) ofAgent = question;
        else if (run && run.code === null && !ofRun) ofRun = question;
        else stray = question;
      }
    }
  };

  // ─── The worker, with two prompts that nobody could confirm ───
  await worker.connect(tabs, account);
  const open = async (name, text) => {
    const { agent: { id } } = await worker.tool("agents_create", {
      idempotencyKey: "create-" + name, harness: "claude-code", workspace: "file://mac/w", name,
    }, account);
    const tab = tabs.tab(id.slice(id.indexOf(":") + 1));
    tab.takes = false;
    tab.ready();
    await worker.tool("agents_prompt", { agentId: id, requestId: "prompt-" + name, text }, account);
    await eventually(() => tab.pasted.length === 1, "the prompt");
    return tab;
  };
  order("reset");
  const [builder, checker] = await Promise.all([open("builder", "build it"), open("checker", "check it")]);
  /** onod gives up on what it pasted. */
  const giveUp = async tab => {
    const { key } = tab.gate;
    tabs.receipts.set(key.attempt, "unconfirmed");
    tab.gate = { state: "unconfirmed", key };
    tabs.say({ type: "unresolved", key });
    await eventually(async () => (await view()).unresolved.some(({ key: { attempt } }) => attempt === key.attempt), "the question");
    return key;
  };
  const keys = { First: await giveUp(builder), Again: null, Other: await giveUp(checker) };
  const seenAtFirst = new Map((await view()).unresolved.map(({ key, seen }) => [key.session, seen]));
  const tabOf = attempt => attempt === "Other" ? checker : builder;

  // ─── Names ───
  const MESSAGES = { Build: keys.First.message, Check: keys.Other.message };
  const SESSIONS = { Builder: builder.session, Checker: checker.session };
  const idOf = attempt => keys[attempt]?.attempt ?? "there-is-none-yet";
  const nameIn = (names, id) => Object.keys(names).find(name => names[name] === id) ?? id;
  const attemptOf = id => Object.keys(keys).find(name => idOf(name) === id) ?? id;
  const seenOf = (session, sequence) => sequence > seenAtFirst.get(session) ? 1 : 0;
  const decisionOf = ({ message, session, attempt, action }) => ({
    message: nameIn(MESSAGES, message), session: nameIn(SESSIONS, session), attempt: attemptOf(attempt), answer: ACTIONS[action],
  });
  /** See "likely" in the spec. */
  const isLikely = asked => {
    const file = approval();
    if (file) return Object.keys(asked).filter(part => asked[part] !== file.decision[part]).length <= 1;
    return (asked.attempt === "Other") === (asked.message === "Check") && (asked.attempt === "Other") === (asked.session === "Checker");
  };
  /** Who approved it, and what they were shown, is history. The driver knows: it played them. */
  const historyOf = (decision, file) => ({
    is_persons: file?.by === "Root" && JSON.stringify(file.decision) === JSON.stringify(decision), saw: file?.seen ?? 0,
  });
  const questionOf = question => {
    const decision = decisionOf(question.asked.decision);
    return {
      decision, seen: seenOf(question.asked.decision.session, question.asked.decision.seen),
      place: question.answer ? "Answered" : "Sent", is_settled: question.answer !== null && question.answer.error === null,
      ...historyOf(decision, question.file),
    };
  };
  /** onod has it, and it is on no wire. */
  const waiting = decision => {
    const file = approval();
    return { decision, seen: file?.seen ?? 0, place: "Waits", is_settled: false, ...historyOf(decision, file) };
  };

  // ─── The wire ───
  /** The tabs hear what is about them. The rest waits here until a step lets it through. */
  const plugIn = async () => {
    const { status, socket } = await worker.socket("mac", tokenOf(account, "host", "mac"), features);
    if (status !== 101) throw new Error("the worker refused onod: " + status);
    socket.accept();
    socket.addEventListener("message", ({ data }) => {
      const message = JSON.parse(data);
      if (message.type === "hello") hello = message;
      if (message.type === "unresolved_list" || message.type === "decide_result") answers.set(message.request, message);
    });
    wire = socket;
    tabs.connected(socket);
    await eventually(() => hello !== null, "the worker's hello");
  };
  let wire = null;
  const tell = message => order("tell", { text: JSON.stringify(message) });
  const toWorker = async question => {
    wire.send(JSON.stringify(question.asked));
    question.answer = await eventually(() => answers.get(question.asked.request), "the worker's answer");
  };
  /** Everybody who waits is answered, or their question is on the wire. */
  const isSettledDown = () => (!run || run.code !== null || run.atPassword || (run.isListing ? list !== null : ofRun !== null))
    && (!isRunning() || run.isListing || shownAttempt() !== undefined)
    && (!agent.waits || ofAgent !== null);
  const greet = async () => {
    const known = version === "New" ? hello.features : hello.features.filter(feature => feature !== "settle");
    // "ono settle" can only have asked for its list yet.
    expecting = "agent";
    tell({ ...hello, features: known });
    link = "Up";
    await until(isSettledDown);
  };
  const connect = async () => {
    hello = null;
    order("accept");
    await eventually(() => isConnected, "onod to connect", 10_000);
    await plugIn();
  };

  // ─── "ono settle" ───
  const start = (session, answer, prints) => {
    const mine = { session, answer, prints, isListing: true, atPassword: false, found: null, out: "", code: null, said: null };
    const child = spawn(place.program, [
      "ono", place.state, place.file, size.sudoAsks ? "asks" : "nothing", SESSIONS[session], ANSWERS[answer], ...(prints ? ["--no-sudo"] : []),
    ], { stdio: ["pipe", "pipe", "pipe"] });
    mine.child = child;
    let errors = "";
    child.stdin.on("error", () => {});
    child.stdout.on("data", data => { mine.out += data; });
    child.stderr.on("data", data => {
      errors += data;
      if (errors.includes("PASSWORD\n")) {
        errors = errors.replace("PASSWORD\n", "");
        mine.atPassword = true;
      }
    });
    child.on("close", code => {
      if (run !== mine) return;
      mine.said = saidIn(mine.out + errors);
      if ((mine.said === "Done") !== (code === 0) || (mine.said === "NeedsApproval") !== (code === 2)) {
        throw new Error(mine.said + " with exit code " + code);
      }
      if (mine.said === "NeedsApproval") printed = /^sudo -k (.*)$/m.exec(mine.out)[1];
      mine.code = code;
      list = ofRun = null;
    });
    return mine;
  };
  /** The attempt is the one on the person's screen. */
  const shownAttempt = () => /^ {2}attempt {2}(\S+)$/m.exec(run.out)?.[1];
  const isRunning = () => run !== null && run.code === null;
  const moves = async () => { await until(isSettledDown); };

  // ─── The approval ───
  const contentOf = text => {
    const { seen, ...decision } = JSON.parse(text);
    return { decision: decisionOf(decision), seen: seenOf(decision.session, seen) };
  };
  const approval = () => {
    if (!existsSync(place.file)) return null;
    const isRoots = (statSync(place.file).mode & 0o022) === 0;
    return { ...contentOf(readFileSync(place.file, "utf8")), by: !isRoots ? "Anybody" : size.sudoAsks ? "Root" : "RootForNothing" };
  };
  const writeFile = (attempt, answer, mode) => {
    const key = keys[attempt];
    const action = Object.keys(ACTIONS).find(name => ACTIONS[name] === answer);
    writeFileSync(place.file, JSON.stringify({ ...key, action, seen: seenAtFirst.get(key.session) }));
    chmodSync(place.file, mode);
  };
  const actionOf = answer => Object.keys(ACTIONS).find(name => ACTIONS[name] === answer);

  // ─── What the worker has ───
  const fates = async () => {
    const { unresolved } = await view();
    const sent = tabs.heard.filter(({ type }) => type === "settle").map(({ settle }) => settle);
    const settled = [...sent, ...await worker.stored("pendingSettles", account)];
    const fate = name => {
      if (keys[name] === null) return "Unborn";
      const { attempt } = keys[name];
      if (unresolved.some(({ key }) => key.attempt === attempt)) return "Undecided";
      const found = settled.find(settle => settle.attempt === attempt);
      return found ? { Settled: ACTIONS[found.action] } : "Taken";
    };
    return { first: fate("First"), again: fate("Again"), other: fate("Other") };
  };
  const carried = async () => {
    const mail = (await worker.stored("mailbox", account)).find(({ message }) => message === MESSAGES.Build);
    return mail?.seen ? seenOf(mail.seen.session, mail.seen.sequence) : null;
  };
  const undecided = async attempt => keys[attempt]
    && (await view()).unresolved.find(({ key }) => key.attempt === keys[attempt].attempt);

  tabs.disconnect();
  // The first time, it is compiled before that.
  if (!await until(() => place !== undefined, 600_000)) throw new Error("onod's example does not start");
  await connect();
  await greet();

  const steps = {
    async ono_settle(session, answer, prints) {
      if (isRunning() || (prints && !size.printed)) return false;
      list = ofRun = null;
      expecting = "run";
      run = start(session, answer, prints);
      // Before a hello there is nothing to see of it.
      if (link === "Greeting") await until(() => run.code !== null, QUIET);
      else await moves();
    },
    async run_hears_the_list() {
      if (!isRunning() || !run.isListing || !list?.answer) return false;
      const { prompts } = list.answer;
      run.found = prompts[0] ? { attempt: attemptOf(prompts[0].key.attempt), seen: seenOf(prompts[0].key.session, prompts[0].seen) } : null;
      run.isListing = false;
      expecting = "run";
      tell(list.answer);
      await moves();
    },
    async person_gives_the_password() {
      if (!size.sudoAsks || !isRunning() || !run.atPassword) return false;
      expecting = "run";
      run.atPassword = false;
      run.child.stdin.write("yes\n");
      await moves();
    },
    async nobody_gives_the_password() {
      if (!size.sudoAsks || !isRunning() || !run.atPassword) return false;
      run.atPassword = false;
      run.child.stdin.write("no\n");
      await moves();
    },
    async person_runs_what_was_printed() {
      if (!size.sudoAsks || printed === null) return false;
      const line = printed;
      printed = null;
      // As it was printed, but for the sudo in front.
      const shell = spawn("/bin/sh", ["-c", line], { stdio: "ignore" });
      const code = await new Promise(resolve => shell.on("exit", resolve));
      if (code !== 0) throw new Error("the printed command failed: " + line);
    },
    async agent_asks_onod(message, session, attempt, answer) {
      if (!size.agent || agent.waits || !isLikely({ message, session, attempt, answer })) return false;
      const settle = { message: MESSAGES[message], session: SESSIONS[session], attempt: idOf(attempt), action: actionOf(answer) };
      agent = { waits: true, said: null, asked: decisionOf(settle) };
      ofAgent = null;
      expecting = "agent";
      order("ask", { settle });
      if (link === "Greeting") await until(() => !agent.waits, QUIET);
      else await moves();
    },
    agent_leaves_a_file(attempt, answer) {
      if (!size.agent || existsSync(place.file) || !keys[attempt]) return false;
      writeFile(attempt, answer, 0o666);
    },
    agent_uses_sudo(attempt, answer) {
      if (!size.agent || size.sudoAsks || existsSync(place.file) || !keys[attempt]) return false;
      writeFile(attempt, answer, 0o644);
    },
    async agent_tries_the_api(attempt, answer) {
      if (!size.others || !await undecided(attempt)) return false;
      for (const token of [tokenOf(account, "mcp"), tokenOf(account, "host", "mac")]) {
        await worker.post("/api/settle", { ...keys[attempt], action: actionOf(answer) }, token);
      }
    },
    async person_decides_in_ono_web(attempt, answer) {
      const entry = size.others && await undecided(attempt);
      if (!entry) return false;
      await worker.post("/api/settle", { ...entry.key, action: actionOf(answer), seen: entry.seen }, viewer);
    },
    async agent_had_it(attempt) {
      if (!size.others || link === "Down" || !await undecided(attempt)) return false;
      tabOf(attempt).takeLate(keys[attempt]);
      await eventually(async () => !await undecided(attempt), "the late prompt to count");
    },
    async turn_runs() {
      if (!size.turn || link === "Down" || turn || keys.Again) return false;
      turn = true;
      builder.work();
      builder.finish();
      await eventually(() => tabs.unacknowledged.length === 0, "the turn to be stored");
    },
    async build_is_sent_again() {
      const { first } = await fates();
      if (link === "Down" || keys.Again || !["Resend", "Release"].includes(first.Settled)) return false;
      const { clear } = await eventually(async () => (await view()).uncleared.find(({ clear }) => clear.session === builder.session), "the held tab");
      await worker.post("/api/clear", clear, viewer);
      await eventually(() => builder.pasted.length === 2, "the second attempt");
      keys.Again = await giveUp(builder);
    },
    async hello_comes() {
      if (link !== "Greeting") return false;
      await greet();
    },
    async hello_is_late() {
      if (link !== "Greeting" || !size.late) return false;
      // onod's two seconds, and a little.
      await pause(connectedAt + 2_100 - Date.now());
      link = "Quiet";
      await until(isSettledDown);
    },
    async connects(next) {
      if (link !== "Down" || !(next === "New" || (next === "Old" && size.older) || (next === "Older" && size.late))) return false;
      expecting = run && run.code === null ? "run" : "agent";
      version = next;
      await connect();
      connectedAt = Date.now();
      link = "Greeting";
    },
    async connection_breaks() {
      if (link === "Down" || losses >= size.losses) return false;
      losses += 1;
      link = "Down";
      list = ofRun = ofAgent = stray = null;
      order("break");
      tabs.disconnect();
      await eventually(() => !isConnected, "the connection to break");
      // Whoever had a question is told.
      await until(() => (!isRunning() || run.atPassword) && !agent.waits, 1_500);
      await eventually(async () => !(await view()).hosts[0].online, "the worker to notice");
    },
    async worker_lists() {
      if (!isRunning() || !run.isListing || !list || list.answer) return false;
      await toWorker(list);
    },
    async worker_hears_the_run() {
      if (!isRunning() || !ofRun || ofRun.answer) return false;
      await toWorker(ofRun);
    },
    async worker_hears_the_agent() {
      if (!ofAgent || ofAgent.answer) return false;
      await toWorker(ofAgent);
    },
    async worker_hears_a_stray() {
      if (!stray) return false;
      const question = stray;
      await toWorker(question);
      stray = null;
      tell(question.answer);
    },
    async run_hears_the_answer() {
      if (!isRunning() || !ofRun?.answer) return false;
      const { answer } = ofRun;
      tell(answer);
      await until(() => run.code !== null);
    },
    async agent_hears_the_answer() {
      if (!ofAgent?.answer) return false;
      tell(ofAgent.answer);
      await until(() => !agent.waits);
    },
    async run_is_stopped() {
      if (!size.impatience || stray || !isRunning()) return false;
      const { child } = run;
      if (ofRun && !ofRun.answer) stray = ofRun;
      run = list = ofRun = null;
      const isGone = new Promise(resolve => child.on("close", resolve));
      child.kill("SIGKILL");
      await isGone;
    },
  };

  const shownDecision = attempt => decisionOf({ ...keys[attempt], action: actionOf(run.answer) });
  const runNow = () => {
    const rest = { stage: "Idle", session: "Builder", answer: "Read", prints: false, list: "None", shown: "None", question: "None", said: "None" };
    if (run === null) return rest;
    if (run.code !== null) return { ...rest, stage: "Over", said: some(run.said) };
    const { session, answer, prints } = run;
    const now = { ...rest, session, answer, prints };
    if (run.isListing) {
      const [first] = list?.answer?.prompts ?? [];
      const found = first ? { attempt: attemptOf(first.key.attempt), seen: seenOf(first.key.session, first.seen) } : null;
      return { ...now, stage: "Lists", list: some({ place: list === null ? "Waits" : list.answer ? "Answered" : "Sent", found: some(found) }) };
    }
    const attempt = attemptOf(shownAttempt());
    const shown = some({ attempt, seen: run.found?.seen ?? 0 });
    return run.atPassword ? { ...now, stage: "AtPassword", shown } : { ...now, stage: "Asks", shown, question: some(ofRun ? questionOf(ofRun) : waiting(shownDecision(attempt))) };
  };

  return {
    async step(action, args) {
      if (!steps[action]) throw new Error("unknown action " + action);
      if (link === "Greeting" && !BEFORE_A_HELLO.includes(action)) return false;
      return await steps[action](...args) !== false;
    },
    async snapshot() {
      return {
        ...await fates(), turn, carried: some(await carried()),
        link: link === "Down" ? "Down" : { [link]: version }, losses,
        file: some(approval()),
        // The text is the last word of the command.
        printed: some(printed === null ? null : contentOf(/'(\{.*\})'$/.exec(printed)[1])),
        run: runNow(),
        agent: { question: agent.waits ? some(ofAgent ? questionOf(ofAgent) : waiting(agent.asked)) : "None", said: some(agent.said) },
        stray: some(stray === null ? null : questionOf(stray)),
      };
    },
    end() {
      if (isRunning()) run.child.kill("SIGKILL");
      run = null;
      tabs.disconnect();
    },
  };
}

let now = null;
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.op === "quit") break;
  let outcome;
  if (request.op === "reset") {
    now?.end();
    now = await begin();
  } else outcome = await now.step(request.action.split("::").pop(), request.args) ? "took" : "refused";
  console.log(JSON.stringify({ outcome, state: await now.snapshot() }));
}
now?.end();
host.stdin.end();
for (const cleanup of cleanups) await cleanup();
