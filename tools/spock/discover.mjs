#!/usr/bin/env node
// Find the drive tests and specs, and group them into shards for CI.
// Prints `drives` and `specs` as GitHub step outputs when run directly.
import { globSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const find = pattern => globSync(pattern, { cwd: root }).sort();

const rustDrives = find("crates/*/drive/*.spock");
// Each mutant of these compiles onod again, so these files are slow.
const slowDrives = [...rustDrives, "specs/settle.spock"];
export const drives = [
  ...find("tools/spock/drive/*.spock"),
  "specs/failure-causes.spock",
  "specs/role-timer.spock",
  "specs/settle.spock",
  "specs/stuck-prompt.spock",
  "specs/supervision-v2.spock",
  "specs/wake-batching.spock",
  ...rustDrives,
  ...find("packages/*/drive/*.spock"),
];

// Each needs more memory than CI gives it, about 17 GiB, and swaps: the same models of role-timer.spock have taken 4
// minutes and 16. All others together take about 5.
const largeSpecs = ["specs/delivery.spock", "specs/ono-otp.spock", "specs/role-timer.spock"];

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
  console.log(`specs=${JSON.stringify(shards(find("specs/**/*.spock"), largeSpecs))}`);
}
