import { World } from "./world.ts";

const MOST = 2;
const QUEUE = 3;
const TURNS = { queued: "Asked", busy: "Busy", delivered: "Delivered" };

/** The tab, onod and the connection belong to the driver. The turn, whether it was asked about and whether the tab is ready are ono-otp's. */
export function oneCopy() {
  const w = new World();
  // No time goes by, so an alarm finds nothing due and only asks again.
  w.tick = 0;
  w.online();
  const session = w.open(null);
  let works = false, other = false, typed = false, taken = false, up = true;
  let down = 0, words = [], events = 0, key = null;

  const input = value => {
    w.must(value);
    for (const effect of w.effects) {
      if (effect.type !== "deliver") continue;
      down += 1;
      const { message, attempt } = effect.delivery;
      key ??= { message, session, attempt };
      if (key.attempt !== attempt) throw new Error("another attempt");
    }
  };
  const turn = () => {
    const status = [...w.state.submissions.values()][0]?.status;
    return status === undefined ? "Unsent" : TURNS[status] ?? status;
  };
  const isAtRest = () => !works && !other && !typed;
  const isFull = () => words.length >= QUEUE;
  const says = (word, value) => { if (up) words.push({ word, value }); };
  const isSubmitted = attempt => says("Submitted", { type: "tab_hold", state: "submitted", key: { session, attempt } });
  const answers = (word, result) => says(word, { type: "reply", key, result });

  const steps = {
    agent_works() {
      if (!isAtRest()) return false;
      works = true;
    },
    agent_rests() {
      if (!works || isFull()) return false;
      works = false;
      says("Ready");
    },
    other_is_typed() {
      if (!isAtRest()) return false;
      other = true;
    },
    other_is_taken() {
      if (!other || isFull()) return false;
      other = false;
      works = true;
      isSubmitted("other");
    },
    turn_is_taken() {
      if (!typed || taken || isFull()) return false;
      taken = true;
      isSubmitted(key.attempt);
    },
    // The order of Log::deliver in onod.
    onod_answers() {
      if (!up || down === 0 || isFull()) return false;
      down -= 1;
      if (taken) answers("Took", { type: "delivered" });
      else if (works) answers("Refused", { type: "busy", state: "working" });
      else {
        typed ||= !other;
        answers("Typing", { type: "busy", state: "typing" });
      }
    },
    connection_breaks() {
      if (!up) return false;
      up = false;
      down = 0;
      words = [];
      input({ type: "connection", host: { id: "h", online: false } });
    },
    reconnects() {
      if (up) return false;
      up = true;
      input({ type: "connection", host: { id: "h", online: true } });
    },
    prompt_comes() {
      if (turn() !== "Unsent" || !up) return false;
      input({ type: "command", command: { name: "agents_prompt", args: { agentId: session, requestId: "r", text: "r", delivery: "turn" } } });
    },
    alarm_comes() {
      if (turn() !== "Asked" || down >= MOST) return false;
      input({ type: "alarm" });
    },
    ono_otp_hears() {
      if (!up || words.length === 0 || down >= MOST) return false;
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
      return {
        works, other, typed, taken, up, down, words: words.map(({ word }) => word), turn: turn(),
        asked: w.state.inFlight[0]?.asked === true, ready: w.state.sessions.get(session).ready,
      };
    },
  };
}
