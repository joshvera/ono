import { empty, parseState, writeState } from "../../src/state.ts";
import { watcher } from "../../src/watch.ts";
import { Hub, REPO } from "./hub.mjs";

/** An ono-worker that takes everything. What the real one does is tested in delivery.test.mjs. */
class Taker {
  prompts = [];
  orchestrator = async () => "mac:boss";
  prompt = async (agentId, requestId, text) => {
    this.prompts.push({ agentId, requestId, text });
    return "delivered";
  };
}

let ids = 0;

/** A watcher whose state is only what was last saved, so restart() is a new process. */
export function setup({ hub = new Hub(), ono = new Taker(), maxWakesPerHour = 30, trustedActors = ["joshvera"], projectId = "p1", defaultBranch = false, hostWatch = null, mute = [], passWhenRequired = false, limits, /** More repositories, each with its project. GitHub shows the same pull requests in all. */ others = {} } = {}) {
  const it = {
    hub, ono, log: [], said: [], /** Of host-watch, in seconds, or null. */ beat: null, saved: writeState(empty()), trustedActors, projectId, defaultBranch, mute, passWhenRequired, fine: null, watcher: null,
    restart(saved = it.saved) {
      it.watcher = watcher(
        { maxWakesPerHour, hostWatch, repos: new Map(Object.entries({ [REPO]: it.projectId, ...others }).map(([name, project]) => [name, {
          projectId: project, trustedActors: new Set(it.trustedActors), defaultBranch: it.defaultBranch, mute: new Set(it.mute), passWhenRequired: it.passWhenRequired,
        }])) },
        parseState(saved, "state"),
        {
          gh: hub.gh, ono, heartbeat: async () => it.beat, now: () => hub.now, say: line => it.said.push(line),
          save: async state => { it.saved = writeState(state); },
          log: async entry => { it.log.push(entry); }, newId: () => `test-${++ids}`,
        },
        limits,
      );
    },
    /** A minute later. Returns the notices of the message that was taken, each as "<pr> <event>". */
    async poll() {
      hub.now += 60_000;
      const before = it.log.length;
      it.fine = await it.watcher.poll();
      return it.log.slice(before).filter(({ result }) => result === "delivered").map(({ notice }) => {
        const [, , , number, , event] = notice.split(":");
        return `${number} ${event}`;
      });
    },
  };
  it.restart();
  return it;
}
