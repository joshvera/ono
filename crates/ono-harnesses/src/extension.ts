// Installed by ono. Changes are overwritten.
import { spawn } from "node:child_process";

const ONO = "__ONO__";
const TIMEOUT_MS = 10_000;
// How long a run waits for the report about the one before.
const REPORT_MS = 1_000;

type Answer = { ok: boolean; output: string };

// The parts of Pi's extension API used here, so that nothing has to be resolved.
interface Context {
  cwd: string;
  sessionManager: {
    getSessionId(): string;
    getSessionFile(): string | undefined;
  };
}
// A person's prompt, or a message with which an extension started the run.
type PromptEvent =
  | { messageType: "user"; prompt: string }
  | { messageType: "custom" };
interface Message {
  customType: string;
  content: string;
  display: boolean;
}
// What the provider answered to the last request. Its message is not passed on.
interface ProviderAnswer {
  status: number;
  limited: boolean;
  resets_at: number | null;
}
interface Pi {
  on(event: "session_start", handler: () => void): void;
  on(event: "session_compact", handler: () => void): void;
  on(
    event: "before_agent_start",
    handler: (
      event: PromptEvent,
      ctx: Context,
    ) => Promise<{ message: Message } | undefined>,
  ): void;
  on(event: "before_provider_request", handler: () => void): void;
  on(
    event: "after_provider_response",
    handler: (event: {
      status: number;
      headers: Record<string, string | undefined>;
    }) => void,
  ): void;
  on(
    event: "message_end",
    handler: (event: {
      message: { role: string; stopReason?: string };
    }) => void,
  ): void;
  on(
    event: "agent_settled",
    handler: (event: unknown, ctx: Context) => void,
  ): void;
}

// Runs `ono hook`. Whatever goes wrong, Pi goes on without it.
function ask(
  event: string,
  payload: object,
  signal?: AbortSignal,
): Promise<Answer> {
  return new Promise((resolve) => {
    let output = "";
    const args = ["hook", "--harness", "pi", "--event", event];
    const child = spawn(ONO, args, {
      stdio: ["pipe", "pipe", "ignore"],
      timeout: TIMEOUT_MS,
      signal,
    });
    child.on("error", () => resolve({ ok: false, output: "" }));
    child.on("close", (code) => resolve({ ok: code === 0, output }));
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => (output += chunk));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify({ hook_event_name: event, ...payload }));
  });
}

function answerOf(
  status: number,
  headers: Record<string, string | undefined>,
): ProviderAnswer {
  const reset = headers["anthropic-ratelimit-unified-reset"] ?? "";
  return {
    status,
    limited: headers["anthropic-ratelimit-unified-status"] === "rejected",
    resets_at: /^\d{1,15}$/.test(reset) ? Number(reset) : null,
  };
}

// Tells onod why a run failed, once Pi does not try again. Returns what to await before
// the next run: Pi has no ID for a run, so a later report would count for that one.
function tellFailures(pi: Pi): () => Promise<void> {
  // None if the connection was dropped. Pi reports nothing then.
  let answer: ProviderAnswer | undefined;
  let stopReason: string | undefined;
  let report: { done: Promise<Answer>; stop: AbortController } | undefined;
  // Before every request, so that no attempt is taken for the last one.
  pi.on("before_provider_request", () => {
    answer = undefined;
  });
  pi.on("after_provider_response", ({ status, headers }) => {
    answer = answerOf(status, headers);
  });
  pi.on("message_end", ({ message }) => {
    if (message.role === "assistant") stopReason = message.stopReason;
  });
  // Pi shows the failure only when this returns, so nothing is awaited.
  pi.on("agent_settled", (_, ctx) => {
    if (stopReason === "error" && answer) {
      const stop = new AbortController();
      const payload = {
        session_id: ctx.sessionManager.getSessionId(),
        transcript_path: ctx.sessionManager.getSessionFile() ?? null,
        answer,
      };
      report = { done: ask("agent_settled", payload, stop.signal), stop };
    }
    answer = undefined;
    stopReason = undefined;
  });
  return async () => {
    if (!report) return;
    const { done, stop } = report;
    report = undefined;
    const timer = setTimeout(() => stop.abort(), REPORT_MS);
    await done;
    clearTimeout(timer);
  };
}

export default function (pi: Pi) {
  const reported = tellFailures(pi);
  // The conversation needs its assignment again after each of these.
  let starts = 1;
  let answered = 0;
  pi.on("session_start", () => {
    starts += 1;
  });
  pi.on("session_compact", () => {
    starts += 1;
  });
  pi.on("before_agent_start", async (event, ctx) => {
    await reported();
    const current = starts;
    const { ok, output } = await ask("before_agent_start", {
      session_id: ctx.sessionManager.getSessionId(),
      transcript_path: ctx.sessionManager.getSessionFile() ?? null,
      cwd: ctx.cwd,
      prompt: event.messageType === "custom" ? null : event.prompt,
      start: answered < current,
    });
    if (!ok) return undefined;
    answered = current;
    try {
      const { message }: { message?: Message } = JSON.parse(output);
      return message && { message };
    } catch {
      return undefined; // Nothing to add.
    }
  });
}
