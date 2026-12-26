// Account-local domain interface. MCP owns external schemas and result formatting.
import type {
  ActiveHold, Assignment, AttemptKey, BusyState, Clear, Delivery, DeliveryResult, Effort, EndReason, Event, FailureCause,
  FoundAgent, Harness, HistoryContent, HistoryEnd, HistoryRefusal, HostReport, Lifecycle, Outcome, Settle, Stop, StopResult, Unresolved,
} from "./generated/event";

export type * from "./generated/event";

export type Placement =
  | { group: string; splitWith?: never }
  | { splitWith: string; group?: never };

// What an onod says that it knows when it connects. An older one ignores the fields silently.
// names: it keeps the name of an agent and the label of its tab the same.
// adopt: it tells which agents a person has started, and can hand one over.
// recovery: `seen` in a delivery and `state` in a clear, which one from before that refuses.
export type HostFeature = "effort" | "names" | "recovery" | "adopt";
// What ono-otp says that it knows. onod keeps the rest back, or an older ono-worker would close the connection.
// causes: `failure_explained`.
// settle: a person's decisions about unresolved prompts, which it takes from onod too.
// activity: when the agents last wrote to their transcripts.
// continued: `continued`, which takes back the `ready` of an agent that rested beside its background jobs.
export type OwnFeature = HostFeature | "causes" | "settle" | "activity" | "restart" | "continued";
export type Host = { id: string; online: boolean; features?: readonly HostFeature[] };
export type Project = {
  id: string;
  name: string;
  // For everybody in the project.
  instructions: string;
  // Only for the session with the role, and only for the others. Older states do not have them.
  orchestratorInstructions?: string;
  workerInstructions?: string;
  placement: Placement | null;
  harness: Harness | null;
  archived: boolean;
  pinned: boolean;
  icon: string;
  orchestrator: "vacant" | { session: string };
  vacancyReason: EndReason | "moved" | null;
  // After how many minutes without an event or a write to its transcript a worker counts as silent, or null for never.
  // Without it, 30. One that goes on writing counts after 3 hours, or after the limit if that is longer.
  silentAfterMinutes?: number | null;
};

export type ProjectMembers = { project: Project; members: readonly Session[] };
/** Waiting: its message is in the mailbox. Unconfirmed: somebody may have it, so it can no longer be taken back. */
export type TimerState = "running" | "waiting" | "unconfirmed";
export type TimerEntry = { name: string; note: string; dueAt: number };
export type ProjectSnapshot = ProjectMembers & { revision: number; timers: readonly (TimerEntry & { state: TimerState })[] };

// What was asked for, not what runs: the agent can fall back, and a person can switch in the tab.
// null leaves it to the agent's own configuration.
export type Requested = { model: string | null; effort: Effort | null };

export type Session = {
  createdAt: number;
  id: string;
  host: string;
  name: string;
  emoji: string;
  // How many renames of its tab have been taken over. onod numbers them and repeats the last one
  // until it is told that it was taken.
  renamesTaken: number;
  // null for an agent that ono opened itself. A person started any other one. While its adoption is
  // pending, onod has not said yet whether the agent is still there.
  adoption: "pending" | "done" | null;
  harness: Harness;
  workspace: string;
  resumedFrom: string | null;
  requested: Requested;
  assignment: Assignment;
  placement: Placement | null;
  sequence: number;
  ready: boolean;
  // Last observed opening working ID. It may be stale after a host restart.
  // A stop reply never closes a turn or retargets a stop to a replacement ID.
  activeTurn: string | null;
  // The sequence number of the last event that can stand for a turn. Older states do not have it.
  lastTurn?: number;
  // The sequence number of the event that opened activeTurn. Older states do not have it.
  activeSince?: number;
  // A later turn may start before the earlier turn's subagents end.
  awaitingSubagents: ReadonlyMap<string, number>;
  // null is the main record. Retain the event ID to reject superseded releases.
  blocks: ReadonlyMap<string | null, { on: string; eventId: string }>;
  // Since when an open turn has given no event, and until when a report about that has to wait. null once it is over.
  // Older states do not have it. Only then a reconnect fills it in. written is when the agent last wrote to its
  // transcript, if that was after since. It puts the report off, and is no event.
  silence?: { since: number; notBefore: number; written?: number } | null;
  // The last turn, if it failed and nobody knows why. eventId is what told of the failure, and run the failures that it
  // belongs to. null once the cause is known or another turn has begun. Older states do not have it.
  unexplained?: { turn: string; eventId: string; run: string; requestId?: string } | null;
  ended: Extract<Lifecycle, { type: "ended" }> | null;
  archived: boolean;
};

type Target = { session: string } | { orchestratorOf: string };
/** What a supervision can ask for. */
export type Signal = "completed" | "failed" | "blocked" | "silent";
/** What is stored for a wake to tell. What it says of prompts that wait behind a turn is not. */
export type SignalKind = Signal | "stuck";
/** unconfirmed: a person has to say whether the agent got it. composer: the tab takes no prompt until a person has looked. */
export type StuckCause = "unconfirmed" | "offline" | "composer";
export type MonitorOptions = { on?: readonly Signal[]; once?: boolean; delivery?: "followUp" | "steer" };
export type Supervision = MonitorOptions & {
  id: string; worker: string; target: Target; createdAt: number; updatedAt: number;
  // Which silence of the worker it has been told of, by when that began.
  toldSilence?: number;
};

export type DeliveryMode = "turn" | "followUp" | "steer" | "interrupt";

export type SignalLine = { eventId: string; detail: string; plainTurn: string | null };
export type Origin = { key: Unresolved; quiet: boolean; requestId: string };

/** The worker as it was called when its signal was stored. It can be renamed or erased before that is told. */
export type About = { host: string; label: string };

/**
 * Turns of one session that failed alike, one after the other. id is the event of the first. repeats is 0 for that
 * one, and otherwise how many later ones a signal stands for. turns are its first and last, as a wake names them.
 */
export type Run = {
  id: string; outcome: Exclude<Outcome, "completed">; repeats: number; turns: readonly [string, string];
  // The known causes of these failures, one of each kind with its latest time. Without any, none is known.
  causes?: readonly FailureCause[];
  // It only gives the cause of a failure that was told before, and is no other failure.
  isLate?: true;
};

type Prompt = { type: "prompt"; quiet?: boolean; agentId: string; requestId: string; digest: string };
// Signals from before a wake told several do not have about.
type Reported = { type: "signal"; worker: string; eventId: string; about?: About };
type Outcomes = Reported & {
  kind: Exclude<Signal, "blocked" | "silent">; supervision?: string;
  // Of repeated failures only the first and the last.
  lines?: readonly SignalLine[];
  run?: Run;
};
// events has one also for each prompt that this is to tell the role of. No mail has that one: it goes with the prompt.
// waits: it says which prompts wait. If it is refused, it is not sent again as it is, since that can be over by then.
type Wake = { type: "wake"; events: readonly string[]; workers: readonly string[]; waits?: true };
/** One that was due. The message has the ID of the timer. */
type Timer = TimerEntry & { type: "timer"; projectId: string };

type Letter = {
  // Resolve omitted mode to followUp before dispatch. Steer queues like followUp.
  delivery: DeliveryMode;
  message: string;
  target: Target;
  text: string;
  createdAt: number;
  // The last event of that session that a person was shown when they decided about this message.
  // Every later attempt in that session has it, so that onod asks again if a turn has come since.
  seen?: { session: string; sequence: number };
};
export type Mail = Letter & {
  source: Prompt | Timer | Outcomes | (Reported & (
    { kind: "blocked"; record: string | null } | { kind: "silent" }
    // About a prompt, by its message. It goes to the role, whatever the supervisions say.
    | { kind: "stuck"; prompt: string; cause: StuckCause }));
};
// What is typed: a prompt, a timer's message, or a wake. A wake only names signals. They wait in the mailbox until it
// is confirmed.
export type Sent = Letter & { source: Prompt | Timer | Wake };

type Pending = {
  mail: Sent; key: Unresolved; startedAt: number; turn: string | null; outcome: TurnOutcome | null;
  // The session's last event when nothing of this attempt was typed yet. Older states do not have it.
  sequence?: number;
  // Since when onod has answered nothing but Busy(typing). It waits as long as the agent works or asks.
  typingSince?: number;
  // The turn beside whose background jobs it was sent, if the agent was ready within one.
  atRestIn?: string;
  // onod has said that it typed nothing, and has not been asked again.
  refused?: true;
  // Only a `turn`: it was sent over this connection and has no answer yet. A second copy could be typed after the first is refused.
  asked?: true;
};
export type TurnOutcome = Outcome;
export type SubmissionMeta = {
  quiet?: boolean;
  id: string; agentId: string; requestId: string; delivery: DeliveryMode; createdAt: number; updatedAt: number;
};
export type Submission = SubmissionMeta & SubmissionStatus;
export type SubmissionStatus =
  | { status: "queued" | "cancelled" }
  | { status: "busy"; state: Exclude<BusyState, "unconfirmed"> }
  | { status: "unconfirmed"; key: Unresolved }
  // Until linked, cancellation must never guess from the session's current turn.
  | { status: "delivered"; key: Unresolved; turn: string | null; outcome: TurnOutcome | null };

/** turn is null if the worker asks something outside of one. ahead: how many other prompts it gets first. */
export type WaitsBehind = { turn: string | null; ahead: number };

export type CancelResult =
  // Delivered without a known turn. Press nothing. A later cancel may find a link.
  | { status: "not_linked" }
  | { status: "cancelled" | "unconfirmed" }
  // A linked turn known to have ended returns stop with already_over.
  | { status: "stop"; stop: Stop; result: StopResult };

export type State = {
  readonly revision: number;
  readonly hosts: ReadonlyMap<string, Host>;
  // What each host that is online has last said that can be adopted. Read it with adoptable, which
  // leaves out what ono has.
  readonly found: ReadonlyMap<string, readonly FoundAgent[]>;
  readonly projects: ReadonlyMap<string, Project>;
  readonly sessions: ReadonlyMap<string, Session>;
  readonly supervisions: ReadonlyMap<string, Supervision>;
  // Those that are not due yet. After that a timer is a message to the role, under the same ID.
  readonly timers: ReadonlyMap<string, TimerEntry & { id: string; projectId: string; setAt: number }>;
  readonly seenEvents: ReadonlySet<string>;
  readonly submissions: ReadonlyMap<string, Submission & { digest: string }>;
  readonly unplaced: ReadonlyMap<string, Origin>;
  readonly origins: ReadonlyMap<string, Origin & { turn: string }>;
  readonly records: ReadonlyMap<string, { worker: string; turn: string; expiresAt: number }>;
  readonly endedTurns: ReadonlyMap<string, ReadonlyMap<string, TurnOutcome>>;
  readonly creations: ReadonlyMap<string, { session: string; digest: string }>;
  // Oldest first except interrupt, which goes ahead of that session's mail.
  // Queued mail stays counted while in flight until the final answer, and a signal also while a person decides.
  // Immediate turns never queue. Busy refuses one without typing. A pasted
  // but unconfirmed attempt still requires a person's decision.
  // Resend of an unconfirmed turn queues a fresh followUp for the same
  // session so it waits for the tab to clear.
  readonly mailbox: readonly (Mail & { delivery: Exclude<DeliveryMode, "turn"> })[];
  readonly inFlight: readonly Pending[];
  readonly unresolved: readonly Pending[];
  // A session can have both a dirty/submitted attempt and a composer hold.
  // tab_hold is authoritative. A settled reply can arrive after clear or exit.
  // Infer dirty only for a live session with gateOpen false and a still-pending
  // matching settle. Never restore a cleared key. Match each freed ID independently.
  // An ended session drops all outstanding holds.
  // Apply tab_holds via replaceHostHolds before subsequent single-key changes.
  readonly uncleared: readonly ActiveHold[];
  // Sent and uncertain prohibit another Esc for this ID. Lost retires the ID
  // without redirecting the request to the new active turn.
  readonly stops: readonly { stop: Stop; requestedAt: number; result: StopResult | null }[];
  readonly pendingHostCommands: ReadonlyMap<string, HostCommand & { confirmed: boolean }>;
  readonly pendingSettles: readonly Settle[];
  readonly pendingClears: readonly Clear[];
  // The attempt in a session's tab whose composer onod could not empty.
  readonly failedClears: ReadonlyMap<string, string>;
  // Since when onod has found text or a menu in a session's composer and pastes nothing.
  readonly refusals: ReadonlyMap<string, number>;
  readonly pendingConfirmations: readonly Unresolved[];
  readonly retained: readonly { mail: Mail; expiresAt: number }[];
  // Wakes that are over while some of their signals still wait. taken: the session has it, and those are for others.
  // Otherwise it was given up on, and its prompt can still come. again: which of them a second try has to tell.
  readonly past: readonly {
    message: string; session: string; events: readonly string[]; again: readonly string[]; taken: boolean;
  }[];
  // By worker. The failures it is in.
  readonly runs: ReadonlyMap<string, { id: string; outcome: Outcome }>;
  // By attempt. Prompts that a turn may have taken, and the session's last event when each was sent.
  readonly doubts: ReadonlyMap<string, { session: string; sequence: number }>;
  // While one is open, its reader is not woken for more failures of this run, unless they have a cause of a kind that is not
  // in told. That has all kinds since the window first opened. Older states do not have it.
  readonly windows: ReadonlyMap<string, {
    reader: string; worker: string; run: string; until: number; told?: readonly FailureCause["type"][];
  }>;
  // By message. Prompts to a worker that nobody has taken. cause: why one is stuck, or null while it only waits for its
  // turn. since: when it became stuck, whichever the cause, or without one when somebody last looked. It is null if there
  // is no cause and nobody has to look. An alert waits until notBefore. told: the causes that its project has heard of.
  readonly stuck: ReadonlyMap<string, {
    worker: string; project: string | null; cause: StuckCause | null; since: number | null; notBefore: number; told: readonly StuckCause[];
  }>;
  // By message. Prompts to workers, with the project whose orchestrator role has read that this one waits behind a turn.
  readonly toldWaits: ReadonlyMap<string, string>;
  // By host, after it has connected: until when its onod may still be sending what had happened before.
  readonly catchingUp: ReadonlyMap<string, number>;
};

export type ContractError =
  | { code: "already_exists" | "archived" | "not_a_member" | "session_in_other_project" | "forbidden" | "idempotencyConflict" }
  | { code: "not_found"; resource: "host" | "project" | "session" | "submission" | "supervision"; id: string }
  | { code: "orchestrator_protected" | "session_ended" | "host_offline"; session: string }
  // The agent as it is, since one of the arguments says otherwise.
  | { code: "already_managed"; session: Session }
  | { code: "mailbox_full"; target: Target }
  | { code: "too_many_timers"; limit: number }
  | { code: "revision_conflict"; current: number }
  | { code: "sequence_gap"; session: string; expected: number }
  | { code: "stale_attempt"; key: AttemptKey }
  | { code: "stale_clear"; key: Clear }
  | { code: "busy"; state: Exclude<BusyState, "unconfirmed"> }
  | { code: "invalid_argument"; field: string; reason: string }
  | { code: "unsupported" | "unavailable"; reason: string }
  | { code: "history"; reason: HistoryProblem };

/**
 * Why there is no page. offline: the host is. unconnected: it is online, but has no connection for transcripts,
 * or lost it meanwhile. Turned off there is the host's own "denied".
 */
export type HistoryProblem = HistoryRefusal | "offline" | "unconnected" | "timeout";

export type Result<T> = { ok: true; value: T } | { ok: false; error: ContractError };

type Agent = { agentId: string };
type ProjectId = { projectId: string };
type Page = { cursor?: string; limit?: number };
type List<T> = { items: readonly T[]; cursor: string | null };
/** turnId and submissionId only where it is proven. */
export type HistoryEntry = { id: string; turnId: string | null; submissionId: string | null } & HistoryContent;
/** partial: something is missing that no other page brings. */
export type HistoryPage = List<HistoryEntry> & { partial: boolean };
type MonitorFilter = { supervisor?: string; worker?: string };
type Revision = { revision?: number };
type ProjectFields = Partial<Pick<
  Project, "name" | "instructions" | "orchestratorInstructions" | "workerInstructions" | "placement" | "harness" | "icon" | "pinned" | "silentAfterMinutes"
>>;
type AgentFields = Partial<Pick<Session, "name" | "emoji">>;
type Supervised = {
  supervisor?: string | null;
  superviseOn?: readonly Signal[];
  superviseOnce?: boolean;
  superviseDelivery?: "followUp" | "steer";
};
type Operation<Args, Value> = { args: Args; value: Value };

export type Adoptable = { host: string; agents: readonly FoundAgent[] };

export type Queries = {
  hosts_list: Operation<void, readonly Host[]>;
  projects_list: Operation<{ includeArchived?: boolean }, { revision: number; projects: readonly ProjectMembers[] }>;
  projects_get: Operation<ProjectId | { name: string }, ProjectSnapshot>;
  projects_usage: Operation<ProjectId & { sessions?: readonly string[] }, readonly { session: string; tokens: number }[]>;
  agents_list: Operation<Page & { projectId?: string; status?: readonly string[] }, List<Session>>;
  agents_get: Operation<Agent, Session>;
  agents_history: Operation<Agent & Page & { turnId?: string; from?: HistoryEnd; format?: "messages" }, HistoryPage>;
  agents_models: Operation<{ agentId?: string; harness?: Harness; host?: string }, readonly { id: string; provider: string }[]>;
  agents_submission: Operation<Agent & { submissionId: string; waitMs?: number }, Submission & { record?: string }>;
  agents_supervisions: Operation<MonitorFilter, readonly Supervision[]>;
  agents_adoptable: Operation<void, readonly Adoptable[]>;
};

export type Commands = {
  projects_create: Operation<Revision & ProjectFields & { name: string; sessions?: readonly string[] }, Project>;
  projects_update: Operation<Revision & ProjectId & ProjectFields & { archived?: boolean }, Project>;
  projects_move: Operation<Revision & { sessions: readonly string[]; projectId: string | null }, readonly Session[]>;
  projects_orchestrate: Operation<Revision & ProjectId & { session: string; mode?: "assign" | "promote" }, Project>;
  // For whoever holds the role when it is due. The name is the key: setting it again replaces the timer.
  projects_timer_set: Operation<ProjectId & { name: string; minutes: number; note: string }, { timer: TimerEntry; replaced: boolean }>;
  // Unconfirmed: somebody may get it, or has it.
  projects_timer_cancel: Operation<ProjectId & { name: string }, { status: "cancelled" | "unconfirmed" | "not_found" }>;
  agents_create: Operation<AgentFields & Supervised & {
    digest: string;
    idempotencyKey: string;
    harness?: Harness;
    workspace?: string;
    projectId?: string;
    sessionId?: string;
    model?: string;
    effort?: Effort;
    instructions?: string;
    placement?: Placement;
    prompt?: string;
  }, { session: Session; created: boolean }>;
  // Registers an agent that a person started. The session is its own key: a repeat that agrees with
  // what is true now answers with adopted false, and any other one changes nothing.
  agents_adopt: Operation<Agent & AgentFields & Supervised & {
    host: string; projectId?: string; orchestrator?: boolean;
  }, { session: Session; adopted: boolean }>;
  agents_update: Operation<Agent & AgentFields, Session>;
  agents_configure: Operation<Agent & { modelId?: string; provider?: string; thinkingLevel?: string }, Session>;
  agents_prompt: Operation<Agent & {
    digest: string; quiet?: boolean; requestId: string; text: string; delivery?: DeliveryMode;
  }, { submission: Submission; duplicate: boolean; waitsBehind: WaitsBehind | null }>;
  agents_cancel: Operation<Agent & { submissionId?: string }, CancelResult>;
  agents_delete: Operation<Agent & { mode: "archive" | "erase"; projectId?: string }, void>;
  agents_wake: Operation<Agent, Session>;
  agents_supervise: Operation<MonitorOptions & { supervisor: string; worker: string }, { supervision: Supervision; created: boolean }>;
  agents_unsupervise: Operation<MonitorFilter & { supervisionId?: string }, { removed: boolean }>;
  elicitation_create: Operation<{
    message: string; host?: string; sessionId?: string; title?: string; timeoutMs?: number;
  } & ({ mode: "url"; url: string } | { mode?: "form"; requestedSchema?: Record<string, unknown> }),
    { action: "accept" | "decline" | "cancel"; content?: Record<string, unknown> }>;
};

export interface Otp {
  query<K extends keyof Queries>(name: K, args: Queries[K]["args"]): Promise<Result<Queries[K]["value"]>>;
  command<K extends keyof Commands>(name: K, args: Commands[K]["args"]): Promise<Result<Commands[K]["value"]>>;
}

export type Command = {
  [K in keyof Commands]: { name: K; args: Commands[K]["args"] }
}[keyof Commands];

// A wake repeats what the ended session was opened with, since not every harness remembers it.
// A stored one from before that has neither field.
export type Opening =
  | Extract<Command, { name: "agents_create" }>
  | { name: "agents_wake"; args: Agent & Partial<Requested> };

// Retry with the same request ID. onod deduplicates by request and replays
// the stored host_result so a lost reply cannot open a second tab.
// session is the newly allocated ID on open, including wake. An existing log
// or conversation belongs in the command args.
export type HostCommand = {
  type: "host_command";
  request: string;
  host: string;
  session: string;
} & (
  | {
      command: Opening;
      harness: Harness;
      workspace: string;
      placement: Placement | null;
      resumedFrom: string | null;
      // What the new tab is called, or null for Rex's default. A stored one from before that has none.
      label?: string | null;
    }
  | { command: Extract<Command, { name: "agents_delete" | "agents_configure" }> }
  // What the tab was called when onod found the agent. A label that differs by now is a rename.
  | { command: { name: "agents_adopt"; args: Agent }; label: string | null }
);

/** For `ono restart`. successor is the session that resumes the conversation. */
export type RestartAnswer = {
  successor: string | null;
  role: "same" | "new" | "other" | "vacant" | "unknown";
  error: string | null;};

// A failed open completes the matching request with an error. Never wait for ready.
export type Input =
  | HostReport
  | { type: "command"; command: Command }
  | { type: "connection"; host: Host }
  | { type: "event"; event: Event }
  | { type: "reply"; key: Unresolved; result: DeliveryResult }
  | { type: "unresolved"; key: Unresolved }
  // seen is the sequence number of the last event of that session on the person's screen.
  | { type: "settle"; settle: Settle & { seen?: number } }
  | { type: "clear"; clear: Clear }
  // Wake an orchestrator that onod has closed for `ono restart`, and give it the role again.
  | { type: "restart"; session: string }
  | { type: "alarm" };

// Persist the next state before dispatching these in order. Assign before delivering.
export type Effect =
  // First on a connection, and only to an onod that names `names` or `adopt`. adopted are all the live
  // agents on it that a person started. onod follows it, and says nothing of its own before.
  | { type: "hello"; host: string; features: readonly OwnFeature[]; adopted: readonly { session: string; pending: boolean }[] }
  | { type: "assign"; session: string; assignment: Assignment }
  // What the agent is called now, as the label of its tab. onod ignores one that is older than its last rename.
  | { type: "name"; session: string; label: string | null; taken: number }
  // Interrupt requests stop first. Its mail waits at the front until ready.
  | { type: "stop"; stop: Stop }
  | { type: "deliver"; delivery: Delivery }
  | { type: "ack_event"; session: string; id: string }
  | { type: "ack_unresolved"; key: Unresolved }
  | { type: "confirm"; key: Unresolved }
  | { type: "settle"; settle: Settle }
  | { type: "clear"; clear: Clear }
  | HostCommand
  | { type: "elicit"; host: string; command: Extract<Command, { name: "elicitation_create" }> }
  | { type: "alarm"; at: number };

// Time in Unix milliseconds. Allocate IDs deterministically from the supplied input ID.
export type CommandResponse = Commands["projects_timer_set" | "projects_timer_cancel" | "agents_create" | "agents_adopt" | "agents_prompt" | "agents_supervise" | "agents_unsupervise"]["value"];
export type Transition = (
  state: State, input: Input, context: { now: number; inputId: string; mailboxLimit: number },
) => Result<{ state: State; effects: readonly Effect[]; response?: CommandResponse }>;
