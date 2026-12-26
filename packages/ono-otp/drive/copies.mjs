import { World } from "./world.ts";

const MOST = 3;
const QUEUE = 3;
const TURNS = { queued: "Asked", busy: "Busy", delivered: "Delivered" };
const MAIL = { queued: "Waiting", delivered: "Read" };
const some = value => value === null ? "None" : { Some: value };

/**
 * The tab, onod and the connection belong to the driver. The rest is read from ono-otp's state, and what it sends from its effects.
 */
export function oneCopy() {
  const w = new World();
  // No time goes by, so an alarm finds nothing due and only asks again.
  w.tick = 0;
  w.online();
  const session = w.open(null);
  const keys = {};
  let works = true, typing = null, up = true, unsaid = false, crossed = false;
  let down = [], words = [], events = 0;
  const taken = new Set();

  const submission = name => [...w.state.submissions.values()].find(({ requestId }) => requestId === name);
  const pending = name => w.state.inFlight.find(({ mail }) => mail.source.requestId === name);
  const nameOf = ({ message }) => ["Now", "Later"].find(name => w.state.inFlight.some(({ key, mail }) =>
    key.message === message && mail.source.requestId === name) || keys[name]?.message === message);
  const wasAsked = () => pending("Now")?.asked === true;

  const input = value => {
    // A new connection has no answer to come, so nothing can be sent before it.
    const isEarly = wasAsked() && value.type !== "connection";
    const isKnown = pending("Later") !== undefined && pending("Later").refused !== true;
    w.must(value);
    for (const effect of w.effects) {
      if (effect.type === "confirm") down.push({ order: "Confirm", name: nameOf(effect.key) });
      if (effect.type !== "deliver") continue;
      const { text: _text, ...key } = effect.delivery;
      const name = nameOf(key);
      keys[name] ??= key;
      if (keys[name].attempt !== key.attempt) throw new Error("another attempt");
      down.push({ order: "Deliver", name });
      // An answer to the turn ends the wait, and what goes out with it is not early.
      if (name === "Later" && isEarly && !isKnown && wasAsked()) crossed = true;
    }
  };
  const prompt = (name, delivery) => input({
    type: "command", command: { name: "agents_prompt", args: { agentId: session, requestId: name, text: name, delivery } },
  });
  const isOpen = () => !works && typing === null;
  const isFull = () => words.length >= QUEUE;
  const isJammed = () => down.length >= MOST;
  const says = (word, value) => {
    if (up) words.push({ word, value });
    else unsaid ||= word === "Ready";
  };
  const answers = (word, name, result) => says({ [word]: name }, { type: "reply", key: keys[name], result });

  const steps = {
    agent_works() {
      if (works) return false;
      works = true;
    },
    agent_rests() {
      if (!works || isFull()) return false;
      works = false;
      if (isOpen()) says("Ready");
    },
    prompt_is_taken() {
      if (typing === null || works || isFull()) return false;
      const name = typing;
      typing = null;
      taken.add(name);
      works = true;
      says({ Submitted: name }, { type: "tab_hold", state: "submitted", key: { session, attempt: keys[name].attempt } });
    },
    // The order of Log::deliver in onod: the receipt, then the slot, then the program.
    onod_answers() {
      if (!up || down.length === 0 || isFull()) return false;
      const { order, name } = down.shift();
      if (order === "Confirm") {
        says({ Confirmed: [name, isOpen()] }, { type: "confirmed", key: keys[name], gateOpen: isOpen() });
      } else if (taken.has(name)) answers("Took", name, { type: "delivered" });
      else if (typing !== null) answers("Typing", name, { type: "busy", state: "typing" });
      else if (works) answers("Refused", name, { type: "busy", state: "working" });
      else {
        typing = name;
        answers("Typing", name, { type: "busy", state: "typing" });
      }
    },
    connection_breaks() {
      if (!up) return false;
      up = false;
      unsaid ||= words.some(({ word }) => word === "Ready");
      down = [];
      words = [];
      input({ type: "connection", host: { id: "h", online: false } });
    },
    reconnects() {
      if (up) return false;
      up = true;
      if (unsaid) says("Ready");
      unsaid = false;
      input({ type: "connection", host: { id: "h", online: true } });
    },
    turn_comes() {
      if (submission("Now") || !up || isJammed()) return false;
      prompt("Now", "turn");
    },
    other_prompt_comes() {
      if (submission("Later") || isJammed()) return false;
      prompt("Later", "followUp");
    },
    alarm_comes() {
      if (w.state.inFlight.length === 0 || isJammed()) return false;
      input({ type: "alarm" });
    },
    ono_otp_hears() {
      if (!up || words.length === 0 || isJammed()) return false;
      const { word, value } = words.shift();
      input(word === "Ready" ? { type: "event", event: w.event(session, `e${++events}`, { type: "ready" }) } : value);
    },
  };

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      return steps[action](...args) !== false;
    },
    snapshot() {
      const turn = submission("Now")?.status, mail = submission("Later")?.status;
      return {
        works, typing: some(typing), taken: [...taken], up, unsaid, crossed,
        down: down.map(({ order, name }) => ({ [order]: name })), words: words.map(({ word }) => word),
        turn: turn === undefined ? "Unsent" : TURNS[turn] ?? turn, mail: mail === undefined ? "Unwritten" : MAIL[mail] ?? mail,
        flight: w.state.inFlight.map(({ mail }) => mail.source.requestId),
        asked: wasAsked(), refused: pending("Later")?.refused === true, ready: w.state.sessions.get(session).ready,
        confirming: w.state.pendingConfirmations.map(nameOf),
      };
    },
  };
}
