#!/usr/bin/env node
// Find the drive tests and specs, and group them into shards for CI.
// Prints `drives` and `specs` as GitHub step outputs when run directly.
import { globSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const find = pattern => globSync(pattern, { cwd: root }).sort();

const rustDrives = find("crates/*/drive/*.spock");
// Most of these compile a crate again for each mutant, and all are slow.
const slowDrives = [...rustDrives, "specs/adoption-and-rename.spock", "specs/heavy-guard.spock", "specs/heavy-queue.spock", "specs/heavy-switch.spock", "specs/host-watch.spock", "specs/pr-bundles.spock", "specs/run-watch.spock", "specs/settle.spock", "specs/waiting-prompts.spock"];
export const drives = [
  ...find("tools/spock/drive/*.spock"),
  "specs/adoption-and-rename.spock",
  "specs/failure-causes.spock",
  "specs/heavy-guard.spock",
  "specs/heavy-queue.spock",
  "specs/heavy-switch.spock",
  "specs/host-watch.spock",
  "specs/one-copy.spock",
  "specs/pr-bundles.spock",
  "specs/pr-watch.spock",
  "specs/role-instructions.spock",
  "specs/role-timer.spock",
  "specs/run-watch.spock",
  "specs/settle.spock",
  "specs/stuck-prompt.spock",
  "specs/supervision-v2.spock",
  "specs/waiting-prompts.spock",
  "specs/wake-batching.spock",
  ...rustDrives,
  ...find("packages/*/drive/*.spock"),
];

export const specs = find("specs/**/*.spock");
// These take minutes each. All others together take about three.
const largeSpecs = ["specs/delivery.spock", "specs/ono-otp.spock", "specs/pr-bundles.spock", "specs/role-timer.spock", "specs/waiting-prompts.spock"];

/** One shard for each file in `alone`, and one named `rest` for the others. */
function shards(files, alone) {
  const rest = files.filter(file => !alone.includes(file));
  return [
    ...files.filter(file => alone.includes(file)).map(file => ({
      name: file.startsWith("crates/") ? `${file.split("/")[1]}-${basename(file, ".spock")}` : basename(file, ".spock"),
      files: file,
    })),
    ...(rest.length ? [{ name: "rest", files: rest.join(" ") }] : []),
  ];
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  console.log(`drives=${JSON.stringify(shards(drives, slowDrives))}`);
  console.log(`specs=${JSON.stringify(shards(specs, largeSpecs))}`);
}
