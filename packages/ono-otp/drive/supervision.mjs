import { World, completed } from "./world.ts";

const option = x => x ? { Some: x } : "None";

// Only the harness, in-transit answers and the spec's independent history
// live here. Mailbox groups and the current role come from the transition.
export const once = () => supervision(true);

export function supervision(single = false) {
  const w = new World();
  w.online();
  const project = w.project("p");
  const readers = { R1: w.open(project), R2: w.open(project) };
  w.command({ name: "agents_create", args: { projectId: project, harness: "claude",
    idempotencyKey: "worker", workspace: "file://h/w", superviseOnce: single } });
  const worker = w.response.session.id;
  const [{ request }] = w.state.pendingHostCommands.values();
  w.must({ type: "host_result", session: worker, request, result: { type: "ok" } });
  w.promote(project, readers.R1);
  const holder = () => w.state.projects.get(project).orchestrator.session === readers.R1 ? "R1" : "R2";
  let turn = 0, origin = "Asked", phase = "Idle", has_blocked = false, rest_told = false;
  let key, answer, receipt;
  const linked = () => w.state.origins.has(JSON.stringify([worker, String(turn)]));
  const owed = [], known = [];
  let finished = false, over = false;
  const doubts = () => single ? [...w.state.unplaced.values()].filter(o => o.quiet).map(o => Number(o.requestId)) : [];
  const tell = (kind, event) => {
    const linkedBeforeEnd = linked();
    w.hears(worker, turn + "/" + kind, event);
    if (!finished && !(kind === "Plain" && origin === "Quiet" && linkedBeforeEnd)) owed.push({ turn, kind });
    if (single && kind === "Plain" && origin !== "Quiet") {
      finished = true;
      over ||= linkedBeforeEnd || doubts().length === 0;
    }
  };
  const line = id => {
    const [n, kind] = id.split("/");
    return { turn: Number(n), kind };
  };
  const mailbox = () => w.state.mailbox.map(({ source }) =>
    source.lines?.map(l => line(l.eventId)) ?? [line(source.eventId)]);
  const waits = t => mailbox().flat().some(l => l.turn === t && l.kind === "Plain");
  return {
    step(action, [arg, to, subagent]) {
      switch (action) {
        case "turn_starts":
          if (phase !== "Idle" || turn >= 2) return false;
          turn++;
          origin = arg;
          phase = "Working";
          if (origin !== "Unasked") {
            w.command({ name: "agents_prompt", args: { agentId: worker, requestId: String(turn),
              text: "go", delivery: "turn", quiet: origin === "Quiet" } });
            key = w.state.inFlight[0].key;
            w.must({ type: "reply", key, result: { type: "delivered" } });
          }
          w.hears(worker, String(turn), { type: "working" });
          break;
        case "link_arrives":
          if (phase === "Idle" || linked() || origin === "Unasked") return false;
          w.must({ type: "turn_linked", key, turn: String(turn) });
          break;
        case "turn_ends":
          if (phase !== "Working" || !["Note","Fail","Plain"].includes(arg)) return false;
          tell(arg, { ...completed(String(turn)), asked: arg === "Note", outcome: arg === "Fail" ? "errored" : "completed" });
          phase = "Idle";
          origin = "Asked";
          rest_told = has_blocked = false;
          break;
        case "blocks":
          if (phase !== "Working" || has_blocked) return false;
          tell("Block", { type: "blocked", record: null, on: "permission" });
          has_blocked = true;
          phase = "Blocked";
          break;
        case "person_answers":
          if (phase !== "Blocked") return false;
          w.hears(worker, turn + "/answer", { type: "unblocked", record: null });
          if (owed.at(-1)?.kind === "Block") owed.pop();
          phase = "Working";
          break;
        case "rests":
          if (phase !== "Working" || rest_told) return false;
          phase = "Resting";
          break;
        case "jobs_end":
          if (phase !== "Resting") return false;
          phase = "Working";
          break;
        case "rest_is_reported":
          if (phase !== "Resting" || rest_told) return false;
          tell("Rest", { type: "resting", turn: String(turn) });
          rest_told = true;
          break;
        case "hand_over":
          if (arg === holder()) return false;
          w.promote(project, readers[arg]);
          break;
        case "reads":
          if (answer || receipt || !waits(arg)) return false;
          answer = { turn: arg, to, subagent };
          w.state = { ...w.state, records: new Map([["line", { worker, turn: String(arg), expiresAt: 86400000 }]]) };
          break;
        case "answer_is_lost":
          if (!answer) return false;
          answer = undefined;
          break;
        case "answer_arrives":
          if (!answer) return false;
          if (!arg) {
            receipt = answer;
            if (!answer.subagent && !known.some(k => k.reader === answer.to && k.line.turn === answer.turn))
              known.push({ reader: answer.to, line: { turn: answer.turn, kind: "Plain" } });
          }
          answer = undefined;
          break;
        case "receipt_is_handled":
          if (!receipt) return false;
          if (!receipt.subagent) {
            w.must({ type: "received", session: readers[receipt.to], record: "line" });
            if (receipt.to === holder()) {
              owed.splice(owed.findIndex(l => l.turn === receipt.turn && l.kind === "Plain"), 1);
              for (let i = known.length - 1; i >= 0; i--) if (known[i].line.turn === receipt.turn) known.splice(i, 1);
            }
          }
          receipt = undefined;
          break;
        default: throw new Error(action);
      }
      return true;
    },
    snapshot: () => ({
      phase, turn, origin, linked: linked(), quiet_unplaced: doubts(), has_blocked, rest_told, holder: holder(),
      link: [...w.state.supervisions.values()].some(s => s.worker === worker), finished, over,
      mailbox: mailbox(), attempt: "None", answer: option(answer), receipt: option(receipt), owed, known, untold: false,
    }),
  };
}
