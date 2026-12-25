// Drives `Tab` of specs/adoption-and-rename.spock through the shipped `onod::names` (examples/rename.rs) and the shipped ono-otp, with the
// messages that they send each other. spock test starts it with a model and, for a control, the rule to break.
//
// Rex, the person and both connections are simulated here. What the spec keeps only for its properties is not observed, nor is what `onod` does
// not have on file (`seen`, `waits`, `buried`): a wrong one shows in what it does next.
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { patch } from "../../../packages/ono-otp/drive/mutations.mjs";

const all = { ACTS: 3, LOSSES: 2, MOVES: 0 };
const models = {
  driven_renames: all,
  driven_corrections: { ...all, LOSSES: 0 },
  driven_losses: all,
  // The tools take any short text for an emoji, and these are none for Unicode. An agent without one would not get them from its tab.
  driven_symbols: { ...all, LOSSES: 0, emojis: ["⚙", "WIP", "🔥🔥"] },
  driven_moves: { ...all, MOVES: 1 },
  driven_from_an_adoption: { ...all, isAdopted: true },
  driven_beside_an_older_onod: all,
  driven_beside_an_older_worker: all,
};
// In ono-otp: [source file, expression that occurs once, replacement]. Those in onod are in mutant.mjs.
const inWorker = {
  an_older_worker: ["host", "...readRename(label, session)", "...readLabel(label)"],
  the_emoji_goes_with_a_rename: ["label", "?? label, emoji: kept }", "?? label, emoji: \"\" }"],
  a_cleared_label_keeps_the_emoji: ["label", "if (label === null || shown === \"\") return readLabel(label);", "if (label === null) return { name: \"\", emoji: kept };"],
  only_the_agent_keeps_the_emoji: ["host", "  draft.name(id);\n}\n\nfunction hostResult", "  draft.send(id, { type: \"name\", session: id, label, taken: count });\n}\n\nfunction hostResult"],
  the_emoji_is_added_again: ["label", "label === emoji ? \"\" : label.startsWith(`${emoji} `) ? label.slice(emoji.length).trim() : null", "null"],
};
const [model, fault] = process.argv.slice(2);
const size = models[model];
if (!size) throw new Error("unknown model " + model);
if (inWorker[fault]) patch(fault, inWorker[fault]);
if (fault === "an_older_worker") patch("its import", ["host", "import { readRename }", "import { readLabel }"]);
const { World, HOST } = await import("../../../packages/ono-otp/drive/world.ts");
const { labelOf } = await import("../../../packages/ono-otp/src/label.ts");

// ─── onod ────────────────────────────────────────────────────────────────────

const [command, ...args] = fault && !inWorker[fault] ? ["node", "crates/onod/drive/mutant.mjs", "rename", fault]
  : ["cargo", "run", "-q", "--locked", "-p", "onod", "--example", "rename"];
const host = spawn(command, args, { stdio: ["pipe", "pipe", "inherit"] });
const lines = createInterface({ input: host.stdout })[Symbol.asyncIterator]();
async function ask(op, more = {}) {
  host.stdin.write(JSON.stringify({ op, ...more }) + "\n");
  const { value, done } = await lines.next();
  if (done) throw new Error("onod's example has ended");
  return JSON.parse(value);
}

// ─── Names ───────────────────────────────────────────────────────────────────

let emoji, LABELS;
function callIt(text) {
  emoji = text;
  LABELS = { Default: null, X: `${emoji} x`, Y: `${emoji} y`, Z: `${emoji} z`, BareZ: "z", Other: "Another window's" };
}
/** Only a broken rule makes a label that is none of these. The spec has a name for one that should never be there. */
const nameOf = label => Object.keys(LABELS).find(name => LABELS[name] === label) ?? "Title";
const some = value => value === null ? "None" : { Some: value };
const set = values => [...new Set(values.map(value => JSON.stringify(value)))].sort().map(value => JSON.parse(value));
const numberOf = id => Number(id.split(":")[1]);

// ─── One run ─────────────────────────────────────────────────────────────────


async function begin(seed) {
  const { emojis = ["🔥"] } = size;
  callIt(emojis[seed % emojis.length]);
  const { ACTS, LOSSES, MOVES } = size;
  const counts = { acts: 0, losses: 0, moves: 0 };
  // Rex.
  const rex = { group: 1, window: 1, name: "X", revision: 0 };
  let isUp = true, events = [], answer = null, request = null, stray = [];
  // The wire to the worker.
  let isOnline = true, up = [], down = [];

  // ─── ono-worker ───
  const world = new World();
  const features = ["effort", "names", "adopt"];
  const hear = () => {
    for (const effect of world.effects) if (effect.type === "name" && isOnline) down.push({ label: effect.label, taken: effect.taken });
  };
  const send = input => {
    world.must(input);
    hear();
  };
  const connect = () => send({ type: "connection", host: { id: HOST, online: true, features } });
  connect();
  let session, known;
  const agent = () => world.state.sessions.get(session);
  const accept = () => {
    for (const { request: id } of world.state.pendingHostCommands.values()) {
      world.must({ type: "host_result", request: id, session, result: { type: "ok" } });
    }
  };
  if (size.isAdopted) {
    // All of the spec's first states get their turn.
    const [label, name, isEarly] = [seed & 1 ? "X" : "Z", seed & 2 ? "X" : "Y", (seed & 4) !== 0];
    session = "s";
    world.must({ type: "found", host: HOST, agents: [{ session, harness: "claude", workspace: null, label: LABELS.X }] });
    send({ type: "command", command: { name: "agents_adopt", args: { host: HOST, agentId: session, ...(name === "Y" && { name: "y" }) } } });
    accept();
    // Without a name there is nothing to say, so the spec's message repeats what is known.
    down = isEarly ? [] : [{ label: labelOf(agent()), taken: 0 }];
    known = await ask("adopted", { agreed: LABELS.X, early: isEarly ? { label: LABELS[name] } : null });
    rex.name = label;
    isUp = false;
    counts.acts = label === "X" ? 0 : 1;
  } else {
    world.command({ name: "agents_create", args: { idempotencyKey: "k", harness: "claude", workspace: "file://h/w", name: "x", emoji } });
    session = [...world.state.sessions.keys()][0];
    accept();
    known = await ask("opened", { label: LABELS.X });
    known = await ask("found", { at: at() });
  }

  // ─── Rex ───
  function at(place = rex) {
    return { session: "session:" + place.group, window: "window:" + place.window, label: LABELS[place.name], revision: place.revision };
  }
  const tell = (moved, isPersons) => {
    if (isUp) events.push({ moved, isPersons, at: { ...rex } });
  };
  const relabel = (name, isPersons) => {
    if (rex.name === name) return;
    rex.name = name;
    rex.revision += 1;
    tell(false, isPersons);
  };
  const finds = write => write.window === rex.window && write.group === rex.group;
  const carryOut = write => {
    if (finds(write)) relabel(write.name, false);
  };

  /** onod's answer. What it reports goes out at once. */
  const onod = async (op, more) => {
    known = await ask(op, more);
    if (isOnline) up.push(...known.renames.map(([count, label]) => ({ count, label })));
    return known;
  };

  const steps = {
    a_person_renames_the_tab(name) {
      if (!["Default", "Y", "Z", "BareZ"].includes(name) || name === rex.name || counts.acts >= ACTS) return false;
      counts.acts += 1;
      relabel(name, true);
    },
    ono_renames_the_agent(name) {
      if (!["Y", "Z"].includes(name) || name === nameOf(labelOf(agent())) || counts.acts >= ACTS) return false;
      counts.acts += 1;
      send({ type: "command", command: { name: "agents_update", args: { agentId: session, name: name.toLowerCase(), emoji } } });
    },
    the_pane_moves(name) {
      if (!["Default", "Other"].includes(name) || counts.moves >= MOVES || rex.window !== 1) return false;
      Object.assign(rex, { window: 2, name, revision: rex.revision + 1 });
      counts.moves += 1;
      tell(true, false);
    },
    the_window_moves() {
      if (counts.moves >= MOVES) return false;
      Object.assign(rex, { group: 2, revision: 0 });
      counts.moves += 1;
      tell(true, false);
    },
    // Nothing takes a title for a name, and there is no message for it.
    a_program_sets_its_title: () => false,
    rex_takes_the_request() {
      if (!request) return false;
      const write = request;
      request = null;
      carryOut(write);
      // The window that the pane has left can still be there, or not.
      const refused = write.group !== rex.group || (!finds(write) && counts.acts % 2 === 0);
      answer = { revision: rex.revision, refused };
    },
    rex_takes_a_stray() {
      if (!stray.length) return false;
      carryOut(stray.shift());
    },
    a_stray_is_dropped() {
      if (!stray.length) return false;
      stray.shift();
    },
    async onod_hears_an_event() {
      if (!isUp || !events.length || known.stored.writing) return false;
      const event = events.shift();
      await (event.moved ? onod("moved", { at: at() }) : onod("labeled", { at: at(event.at) }));
    },
    async onod_writes_the_name() {
      if (!isUp) return false;
      const { write } = await onod("write");
      if (!write) return false;
      request = { group: numberOf(write.session), window: numberOf(write.window), name: nameOf(write.label) };
    },
    /** `onod` has them all while it waits, and may not compare them yet. */
    async onod_gets_the_answer_after_the_events() {
      if (!isUp || !answer || !events.length || events.some(({ moved }) => moved)) return false;
      for (const event of events.splice(0)) await onod("labeled", { at: at(event.at) });
      if (known.renames.length) throw new Error("onod did not wait for the answer");
      await steps.onod_gets_the_answer();
    },
    async onod_gets_the_answer() {
      if (!isUp || !answer) return false;
      const { revision, refused } = answer;
      answer = null;
      await (refused ? onod("refused") : onod("answered", { revision }));
    },
    async onod_hears_the_name() {
      if (!isOnline || !down.length) return false;
      await onod("told", down.shift());
    },
    async rex_is_lost() {
      if (!isUp || counts.losses >= LOSSES) return false;
      counts.losses += 1;
      isUp = false;
      events = [];
      answer = null;
      if (request) stray = set([...stray, request]);
      request = null;
      await onod("restarted_without_rex");
    },
    async rex_is_back() {
      if (isUp) return false;
      isUp = true;
      await onod("found", { at: at() });
    },
    async lost_writes_are_forgotten() {
      if (!known.lost.length || stray.length || !isUp || events.length) return false;
      await onod("five_minutes_pass");
    },
    the_rename_arrives() {
      if (!isOnline || !up.length) return false;
      send({ type: "renamed", session, ...up.shift() });
    },
    the_worker_is_lost() {
      if (!isOnline || counts.losses >= LOSSES) return false;
      counts.losses += 1;
      isOnline = false;
      up = [];
      down = [];
      world.must({ type: "connection", host: { id: HOST, online: false } });
    },
    the_worker_is_back() {
      if (isOnline) return false;
      isOnline = true;
      connect();
      // Only the last one is on file.
      if (known.untaken) up.push({ count: known.untaken[0], label: known.untaken[1] });
    },
  };

  const writeOf = ({ group, window, name }) => ({ group, window, name });
  return {
    step: async (action, given) => await steps[action](...given) !== false,
    snapshot() {
      const { stored } = known;
      const window = stored.window ? { group: numberOf(stored.window.session), window: numberOf(stored.window.id) } : { group: 1, window: 1 };
      return {
        ...{ group: rex.group, window: rex.window, label: rex.name, revision: rex.revision },
        request: some(request && writeOf(request)), stray: set(stray.map(writeOf)), rex: isUp,
        events: events.map(({ moved, isPersons, at: { name, revision } }) => ({ moved, name, revision, by_a_person: isPersons })),
        answer: some(answer),
        known_group: window.group, known_window: window.window, holds: stored.holds === "yes",
        agreed: nameOf(stored.agreed), wanted: nameOf(stored.wanted),
        writing: some(stored.writing && { ...window, name: nameOf(stored.writing.label) }),
        lost: set(known.lost.map(nameOf)), renames: stored.renames, untaken: stored.untaken, is_theirs: stored.is_theirs,
        counted: stored.stage === "known", read: stored.stage === "known",
        worker: isOnline, up: up.map(({ count, label }) => ({ count, name: nameOf(label) })),
        down: down.map(({ label, taken }) => ({ name: nameOf(label), taken })),
        name: nameOf(labelOf(agent())), taken: agent().renamesTaken,
        acts: counts.acts, losses: counts.losses, moves: counts.moves,
      };
    },
  };
}

let run = await begin(0);
for await (const line of createInterface({ input: process.stdin })) {
  const message = JSON.parse(line);
  if (message.op === "quit") break;
  let outcome;
  if (message.op === "reset") run = await begin(message.seed ?? 0);
  else outcome = await run.step(message.action.split("::").pop(), message.args) ? "took" : "refused";
  console.log(JSON.stringify({ outcome, state: run.snapshot() }));
}
host.stdin.end();
