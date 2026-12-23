// Installed by ono. Changes are overwritten.
import { spawn } from "node:child_process";

const ONO = "__ONO__";
const TIMEOUT_MS = 10_000;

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
}

// Runs `ono hook`. Whatever goes wrong, Pi goes on without it.
function ask(payload: object): Promise<Answer> {
  return new Promise((resolve) => {
    let output = "";
    const args = ["hook", "--harness", "pi", "--event", "before_agent_start"];
    const child = spawn(ONO, args, {
      stdio: ["pipe", "pipe", "ignore"],
      timeout: TIMEOUT_MS,
    });
    child.on("error", () => resolve({ ok: false, output: "" }));
    child.on("close", (code) => resolve({ ok: code === 0, output }));
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => (output += chunk));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify(payload));
  });
}

export default function (pi: Pi) {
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
    const current = starts;
    const { ok, output } = await ask({
      hook_event_name: "before_agent_start",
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
