// Installed by ono. Changes are overwritten.
import { spawn } from "node:child_process";

const ONO = "__ONO__";
const TIMEOUT_MS = 10_000;

type Answer = { ok: boolean; output: string };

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

export default function (pi: any) {
  // The conversation needs its assignment again after each of these.
  let starts = 1;
  let answered = 0;
  pi.on("session_start", () => {
    starts += 1;
  });
  pi.on("session_compact", () => {
    starts += 1;
  });
  pi.on("before_agent_start", async (event: any, ctx: any) => {
    const current = starts;
    const { ok, output } = await ask({
      hook_event_name: "before_agent_start",
      session_id: ctx.sessionManager.getSessionId(),
      transcript_path: ctx.sessionManager.getSessionFile() ?? null,
      cwd: ctx.cwd,
      prompt: event.messageType === "custom" ? null : event.prompt,
      start: answered < current,
    });
    if (!ok) return;
    answered = current;
    try {
      const { message } = JSON.parse(output);
      if (message) return { message };
    } catch {
      // Nothing to add.
    }
  });
}
