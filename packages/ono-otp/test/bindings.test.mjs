import { strictEqual } from "node:assert";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";

test("committed host protocol matches the Rust types", () => {
  const generated = execFileSync("cargo", [
    "run", "--locked", "-q", "-p", "ono-harnesses", "--example", "bindings",
  ], { encoding: "utf8" });
  strictEqual(readFileSync(new URL("../src/generated/event.ts", import.meta.url), "utf8"), generated);
});
