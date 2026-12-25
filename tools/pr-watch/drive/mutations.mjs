// One broken rule each: [source file, expression that occurs once, replacement]. specs/pr-watch.spock names them.
// The shipped source is patched as it loads. Nothing on disk changes, and a stale mutation is an error.
import { registerHooks } from "node:module";

const mutations = {
  does_not_wait_for_required: ["diff", "if (required.missing === 0) return pass;", "return pass;"],
  takes_unreadable_for_nothing_required: ["github", "required = { unreadable: error instanceof Error", "required = new Set() ?? { unreadable: error instanceof Error"],
  never_says_what_is_missing: ["diff", "const { missing, total } = required;", "if (checks.isLongOver) return null; const { missing, total } = required;"],
  never_says_it_cannot_read: ["diff", 'if ("unreadable" in required) {', 'if ("unreadable" in required) { if (checks.isLongOver) return null;'],
  tells_a_doubt_as_the_pass: ["diff", 'kind: "checks-unverified", event: named("checks-unverified"), facts', "kind, event, facts"],
  says_it_once_for_each_head: ["diff", 'event: named("checks-missing"), facts', 'event: "checks-missing", facts'],
  says_it_at_once: ["github", "isLongOver: isOver(PATIENCE_MS),", "isLongOver: true,"],
  misses_a_check_after_a_pass: ["diff", "if (announced.includes(event)) return null;", "if (announced.includes(event) && required === null) return null;"],
  skipped_is_not_enough: ["github", "checks.map(check => check.context)", 'checks.filter(check => check.verdict === "passed").map(check => check.context)'],
  sends_what_is_muted: ["diff", "wakes: wakes.filter(wake => !mute.has(wake.kind)),", "wakes,"],
  forgets_what_was_muted: ["diff", "snapshot: settle(snapshot, wakes.filter(wake => mute.has(wake.kind))),", "snapshot,"],
};

export function breakRule(name) {
  if (!Object.hasOwn(mutations, name)) throw new Error(`unknown mutation ${name}`);
  const [file, before, after] = mutations[name];
  registerHooks({
    load(url, context, nextLoad) {
      const loaded = nextLoad(url, context);
      if (!url.endsWith(`/pr-watch/src/${file}.ts`)) return loaded;
      const source = String(loaded.source);
      if (source.split(before).length !== 2) throw new Error(`stale mutation ${name}`);
      return { ...loaded, source: source.replace(before, () => after) };
    },
  });
}
