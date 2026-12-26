// Words for the contract's values. Every table is complete, and the parser reads the allowed values from it.
import type { EndReason, Harness, Role, SettleAction, SignalKind, StopResult } from "ono-otp/contract";
import type { SessionStatus } from "ono-otp/queries";
import type { ProjectView, UnclearedView, WaitView } from "ono-worker/view";

export const STATUS: Record<SessionStatus, string> = {
  starting: "Starting", idle: "Idle", working: "Working", input_required: "Input required",
  unavailable: "Unavailable", archived: "Archived",
};

export const HARNESS: Record<Harness, string> = { claude: "Claude Code", codex: "Codex", agy: "agy", pi: "Pi" };
export const ROLE: Record<Role, string> = { orchestrator: "Orchestrator", worker: "Worker" };

export const END: Record<EndReason, string> = {
  normal: "closed", crashed: "crashed", host_rebooted: "lost when its machine restarted",
};

type Vacancy = NonNullable<ProjectView["vacancyReason"]>;
export const VACANCY: Record<Vacancy, string> = {
  normal: "The last orchestrator’s tab was closed.",
  crashed: "The last orchestrator crashed.",
  host_rebooted: "The last orchestrator was lost when its machine restarted.",
  moved: "The last orchestrator was moved to another project.",
};

type TabState = UnclearedView["states"][number];
export const TAB: Record<TabState, { label: string; explain: string }> = {
  held: { label: "Held", explain: "A prompt was interrupted, so its text may be back in the composer." },
  dirty: { label: "Dirty", explain: "Text we typed may still be in the composer. The tab frees itself once a turn has run in it, or the message was settled as read, and the composer is empty." },
  submitted: { label: "Submitted", explain: "The agent took a prompt but shows no turn yet." },
};

export const WAIT: Record<WaitView["reason"], { label: string; explain: string }> = {
  composer: {
    label: "Composer not empty",
    explain: "Messages wait because the composer is not empty, or onod cannot read it. Send or delete what is there, or close the menu. If the composer is empty, the agent may draw it in a way that onod does not know yet.",
  },
  typing: {
    label: "Waits for the agent",
    explain: "A message is being typed, but the agent works or asks something. Look at the tab.",
  },
};

export const STOP: Record<StopResult, string> = {
  sent: "Esc was sent, but the turn is still open. It is not sent again.",
  uncertain: "Esc may have been sent. It is not sent again.",
  already_over: "The turn had already ended.",
  lost: "The machine lost sight of this turn before Esc was sent. It may still be running.",
  blocked: "The agent is asking something, and Esc would have answered it. Nothing was pressed.",
  unavailable: "The terminal did not answer, or it was not clear yet whose turn runs. Nothing was pressed, and you can ask again.",
};

export const SETTLE: Record<SettleAction, { label: string; when: string; does: string }> = {
  read: {
    label: "Read", when: "The agent got it.",
    does: "Marks the message as received. It is not typed again. The tab is freed once its composer is empty.",
  },
  resend: {
    label: "Resend", when: "The agent did not get it.",
    does: "Types it again into the same session, once its tab is free. If the agent did get it, it gets it twice. If another turn runs before that, you are asked again.",
  },
  release: {
    label: "Release", when: "It should go to whoever is responsible now.",
    does: "Puts it back in the mailbox for its current target, such as a new orchestrator. If the first agent did get it, both may act on it.",
  },
};

export const SIGNAL: Record<SignalKind, string> = {
  completed: "completed", failed: "failed", blocked: "is blocked", silent: "is silent", stuck: "has a stuck prompt",
  waiting: "has prompts that wait",
};
