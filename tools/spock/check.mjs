#!/usr/bin/env node
// Run drive tests and check specs. Pass paths to check only those specs.
import { execFileSync } from "node:child_process";
import { globSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkReports } from "./check-spock-reports.mjs";
import { ensureSpock } from "./ensure-spock.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const paths = process.argv.slice(2);
const spock = ensureSpock();
const drivesOnly = paths[0] === "--drives-only";
if (!paths.length || drivesOnly) {
  const drives = globSync(["crates/*/drive/*.spock", "packages/*/drive/*.spock"], { cwd: root });
  const selected = paths.length > 1 ? paths.slice(1)
    : ["tools/spock/drive/trial.spock", "specs/supervision-v2.spock", ...drives.sort()];
  for (const model of selected) {
    console.log(`Testing ${model}`);
    execFileSync(spock, ["test", model], { cwd: root, stdio: "inherit" });
  }
  if (drivesOnly) process.exit(0);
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
