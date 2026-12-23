import { completed, World } from "#drive/world";

export { completed };
export const DAY = 86_400_000;

/** A world whose clock and mailbox limit a test can set. */
export class Account extends World {
  /** A project with an orchestrator and one worker, all on host h. */
  static team() {
    const account = new Account();
    account.online();
    const project = account.project("Ono");
    const orchestrator = account.open(project);
    const worker = account.open(project);
    account.promote(project, orchestrator);
    return Object.assign(account, { projectId: project, orchestrator, worker });
  }

  events = 0;
  tell(session, event) {
    const id = `ev${++this.events}`;
    this.hears(session, id, event);
    return id;
  }
  ready(session) { return this.tell(session, { type: "ready" }); }
  end(session, reason = "normal", stranded = false) {
    return this.tell(session, { type: "ended", reason, stranded, evidence: null });
  }
  prompt(agentId, requestId, delivery) {
    return this.send({ type: "command", command: {
      name: "agents_prompt", args: { agentId, requestId, text: requestId, ...(delivery ? { delivery } : {}) },
    } });
  }
  run(name, args) { return this.send({ type: "command", command: { name, args } }); }
  answer(key, result) { this.must({ type: "reply", key, result }); }
  busy(key, state) { this.answer(key, { type: "busy", state }); }
  offline() { this.must({ type: "connection", host: { id: "h", online: false } }); }

  sent(type) { return this.effects.filter(effect => effect.type === type); }
  /** The one delivery this input caused, as a key and its text. */
  delivery() {
    const all = this.sent("deliver");
    if (all.length !== 1) throw new Error(`expected one delivery, got ${all.length}`);
    const { text, ...key } = all[0].delivery;
    return { key, text };
  }
  status(id) { return [...this.state.submissions.values()].find(s => s.id === id)?.status; }
  texts() { return this.state.mailbox.map(({ text }) => text.split("\n")[0]); }
}
