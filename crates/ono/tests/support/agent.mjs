#!/usr/bin/env node
// Stands in for Claude Code. It runs the hooks that `ono hooks install` wrote,
// reports to Rex as Claude Code does, and appends what the model would see to
// `agent.jsonl`. Words in a prompt steer it:
//   HOLD    the turn goes on until the file `finish` exists
//   ASK     until then it keeps running its prompt hook, and notes how long each took
//   LATE    the first prompt hook waits for the file `go`, once `got` says so
//   (a file `swallow` makes it ignore the next Enter once; Ctrl+U empties the line)
//   NESTED  the agent runs another copy of itself in a shell
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";

const settings = `${process.env.CLAUDE_CONFIG_DIR}/settings.json`;
const hooks = JSON.parse(readFileSync(settings, "utf8")).hooks;
const print = process.argv.includes("--print");
const at = process.argv.indexOf("--session-id");
// Without the option a person has started it.
const session = print ? "nested" : at < 0 ? `own-${process.pid}` : process.argv[at + 1];

function hook(event, fields) {
  const payload = { hook_event_name: event, session_id: session, ...fields };
  const output = hooks[event].flatMap((group) =>
    group.hooks.map(({ command }) => {
      const run = spawnSync("/bin/sh", ["-c", command], { input: JSON.stringify(payload) });
      return run.stdout.toString();
    }),
  );
  return output.join("");
}

const state = (name) => process.stdout.write(`\x1b]7501;state=${name}:app=claude-code\x07`);

async function turn(prompt) {
  if (prompt.includes("LATE")) {
    writeFileSync("got", "");
    while (!existsSync("go")) await sleep(5);
  }
  const start = performance.now();
  const context = hook("UserPromptSubmit", { prompt });
  if (prompt.includes("LATE")) {
    writeFileSync("took", `${Math.round(performance.now() - start)}`);
  }
  appendFileSync("agent.jsonl", `${JSON.stringify({ prompt, context })}\n`);
  if (print) return;
  state("working");
  if (prompt.includes("NESTED")) {
    spawnSync("/bin/sh", ["-c", `"${process.argv[1]}" --print; :`]);
  }
  while (prompt.includes("ASK") && !existsSync("finish")) {
    const start = performance.now();
    hook("UserPromptSubmit", { prompt: "again" });
    appendFileSync("hooks.txt", `${Math.round(performance.now() - start)}\n`);
    await sleep(100);
  }
  while (prompt.includes("HOLD") && !existsSync("finish")) await sleep(20);
  // No model answers faster. onod must have a chance to see the turn.
  await sleep(300);
  state("done");
}

if (print) {
  await turn("a prompt of the nested agent");
  process.exit(0);
}

process.stdin.setRawMode(true);
process.stdout.write("\x1b[?2004h");
hook("SessionStart", { source: "startup" });
state("idle");

let typed = "";
let pasting = false;
for await (const chunk of process.stdin) {
  for (const part of chunk.toString().split(/(\x1b\[20[01]~|\r|\x03|\x15)/)) {
    if (part === "\x1b[200~") pasting = true;
    else if (part === "\x1b[201~") pasting = false;
    else if (part === "\x03") {
      state("clear");
      process.exit(0);
    }
    else if (part === "\x15") typed = "";
    else if (part !== "\r") typed += part;
    else if (pasting) typed += "\n";
    else if (existsSync("swallow")) renameSync("swallow", "swallowed");
    else if (typed) {
      const prompt = typed;
      typed = "";
      await turn(prompt);
    }
  }
}
