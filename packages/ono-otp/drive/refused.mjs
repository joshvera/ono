import { World } from "./world.ts";

// For the spec ono-otp waits two ticks for Rex.
const TICK = 1_500;
/** The spec ends before anything else is due, such as the next look at an attempt that is being typed. */
const FAR = 6 * TICK;
const MOST = 3;
const QUEUE = 3;
const HORIZON = 4;
const some = value => value === null ? "None" : { Some: value };
const WHY = { rex_unavailable: "Rex", working: "Agent" };

/**
 * The tab, onod, the connection and the runtime's alarm belong to the driver. What it has sent, how often it has asked, since when it
 * waits and the times it asks for are ono-otp's.
 */
export function refusedTurn() {
  const w = new World();
  w.tick = 0;
  w.online();
  const session = w.open(null);
  let now = 0, rex = true, works = false, typed = false, taken = false, unread = false, up = true;
  let down = 0, words = [], alarm = null, events = 0, key = null, since = null;

  const pending = () => w.state.inFlight[0];
  const isAsked = () => [...w.state.submissions.values()][0]?.status === "queued";
  const asks = () => pending()?.asks ?? 0;
  const input = (value, fired = false) => {
    w.must(value);
    if (fired) alarm = null;
    for (const effect of w.effects) {
      if (effect.type === "alarm" && effect.at < w.clock + FAR) alarm = Math.min(effect.at, alarm ?? Infinity);
      if (effect.type === "deliver") {
        down += 1;
        const { message, attempt } = effect.delivery;
        key ??= { message, session, attempt };
        if (key.attempt !== attempt) throw new Error("another attempt");
      }
    }
    since = pending()?.rexGoneSince ?? since;
  };
  const says = word => { if (up) words.push(word); };
  const refuses = state => says({ type: "busy", state });

  const steps = {
    time_passes() {
      if (now >= HORIZON || (up && (down > 0 || words.length > 0)) || (unread && rex)) return false;
      if (isAsked() && alarm !== null && alarm <= w.clock) return false;
      now += 1;
      w.clock = now * TICK;
    },
    rex_stops_answering() {
      if (!rex) return false;
      rex = false;
    },
    rex_answers_again() {
      if (rex) return false;
      rex = true;
    },
    agent_works() {
      if (works || typed) return false;
      works = true;
    },
    agent_rests() {
      if (!works || words.length >= QUEUE) return false;
      works = false;
      if (!unread) says("ready");
    },
    agent_takes_it() {
      if (!typed || taken || words.length >= QUEUE) return false;
      taken = true;
      says({ type: "delivered" });
    },
    onod_reads_again() {
      if (!unread || !rex || words.length >= QUEUE) return false;
      unread = false;
      if (!works) says("ready");
    },
    // The order of Log::deliver in onod.
    onod_answers() {
      if (!up || down === 0) return false;
      down -= 1;
      if (taken) says({ type: "delivered" });
      else if (typed) refuses("typing");
      else if (unread) refuses("rex_unavailable");
      else if (works) refuses("working");
      else if (rex) {
        typed = true;
        refuses("typing");
      } else {
        unread = true;
        refuses("rex_unavailable");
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
      if (key || !up) return false;
      input({ type: "command", command: { name: "agents_prompt", args: { agentId: session, requestId: "r", text: "r", delivery: "turn" } } });
    },
    ono_otp_hears() {
      if (!up || words.length === 0 || (words[0] === "ready" && asks() >= MOST)) return false;
      const word = words.shift();
      if (word === "ready") input({ type: "event", event: w.event(session, `e${++events}`, { type: "ready" }) });
      // Only the attempt is answered, so before the prompt there is nothing but `ready`.
      else input({ type: "reply", key, result: word });
    },
    alarm_comes() {
      if (!isAsked() || alarm === null || alarm > w.clock || asks() >= MOST) return false;
      input({ type: "alarm" }, true);
    },
    another_alarm_comes() {
      if (!isAsked() || asks() >= MOST) return false;
      input({ type: "alarm" }, true);
    },
  };

  const turn = () => {
    const found = [...w.state.submissions.values()][0];
    switch (found?.status) {
      case undefined: return "Unsent";
      case "queued": return "Asked";
      case "busy": return { Busy: WHY[found.state] };
      case "delivered": return "Delivered";
      default: return found.status;
    }
  };
  const word = said => said === "ready" ? "Ready" : said.type === "delivered" ? "Took"
    : said.state === "typing" ? "Typing" : { Refused: WHY[said.state] };

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      return steps[action](...args) !== false;
    },
    snapshot() {
      return {
        now, rex, works, typed, taken, unread, up, down, words: words.map(word), turn: turn(), asks: asks(),
        since: some(since === null ? null : since / TICK),
        alarm: some(isAsked() && alarm !== null ? alarm / TICK : null),
      };
    },
  };
}
