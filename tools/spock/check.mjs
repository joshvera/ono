#!/usr/bin/env node
// Checks every model in specs/ against its expectation. Pass paths to check fewer.
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkReports } from "./check-spock-reports.mjs";
import { ensureSpock } from "./ensure-spock.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const paths = process.argv.slice(2);
const spock = ensureSpock();
if (!paths.length) {
  execFileSync(spock, ["test", "tools/spock/drive/trial.spock"], { cwd: root, stdio: "inherit" });
}

let output;
try {
  output = execFileSync(spock, [
    "check", "--no-cache", "--json", ...(paths.length ? paths : [join(root, "specs")]),
  ], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
} catch (error) {
  if (error.stdout) process.stderr.write(error.stdout);
  throw error;
}

for (const line of output.trim().split("\n")) {
  const { model, expected, distinct, depth } = JSON.parse(line);
  console.log(`${model.padEnd(38)} ${String(distinct).padStart(12)} states  depth ${String(depth).padStart(2)}  ${expected}`);
}
const { total, safe } = checkReports(output);
console.log(`${total} expectations matched: ${safe} models checked in full, ${total - safe} expected counterexamples.`);
