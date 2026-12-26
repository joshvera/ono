import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { mutations } from "../drive/mutations.mjs";

test("every broken rule has a control that expects a divergence", () => {
  const drive = new URL("../drive/", import.meta.url);
  const specs = [
    ...readdirSync(drive).filter(name => name.endsWith(".spock")).map(name => new URL(name, drive)),
    new URL("../../../specs/failure-causes.spock", import.meta.url),
    new URL("../../../specs/one-copy.spock", import.meta.url),
    new URL("../../../specs/role-instructions.spock", import.meta.url),
    new URL("../../../specs/role-timer.spock", import.meta.url),
    new URL("../../../specs/stuck-prompt.spock", import.meta.url),
    new URL("../../../specs/waiting-prompts.spock", import.meta.url),
    new URL("../../../specs/wake-batching.spock", import.meta.url),
  ].map(path => readFileSync(path, "utf8")).join("\n");
  const controls = [...specs.matchAll(/^test (\w+) \{([^}]*)\}/gm)]
    .filter(([, , body]) => /expect = (diverges|refused_enabled);/.test(body))
    .map(([, name, body]) => {
      assert.ok(body.includes(`"${name}"]`), `${name} must break the rule it is named after`);
      return name;
    });
  assert.deepEqual(controls.sort(), Object.keys(mutations).sort());
});
