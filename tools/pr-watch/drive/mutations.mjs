// One broken rule each: [source file, expression that occurs once, replacement]. specs/pr-watch.spock, specs/pr-bundles.spock
// and specs/run-watch.spock name them.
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

  writes_it_down_afterwards: ["deliver", `      // Before it is sent. Otherwise a crash right after that would leave no trace of it.
      await deps.save(state);`, ""],
  takes_a_new_id_each_time: ["deliver", "before?.agentId === orchestrator ? before", "false ? before"],
  takes_a_conflict_for_a_yes: ["deliver", 'if (receipt === "conflict") had = await taken(orchestrator, requestId, open.tries);', ""],
  guesses_which_was_taken: ["deliver", "had = await taken(orchestrator, requestId, open.tries);", "had = open.tries.at(-1);"],
  takes_a_doubt_for_a_refusal: ["deliver", " && !error.isInDoubt", ""],
  keeps_a_refused_try: ["deliver", "again === undefined && error instanceof Refused", "false && error instanceof Refused"],
  keeps_the_tries_of_another: ["deliver", "before?.agentId === orchestrator ?", "before !== undefined ?"],
  forgets_what_had_no_room: ["deliver", "notices: told.map(toldOf), ifTaken: foresee(state, told)", "notices: news.map(toldOf), ifTaken: foresee(state, news)"],
  repeats_it_word_for_word: ["deliver", "open.tries.find(one => idsOf(one.notices) === idsOf(told)) ??", "open.tries.at(-1) ??"],
  tries_without_end: ["deliver", "open.tries.length >= most", "open.tries.length < 0"],
  passes_go_first: ["bundle", "rank(a) - rank(b)", "rank(b) - rank(a)"],
  counts_every_notice: ["deliver", "[...recent, deps.now()]", "[...recent, ...(had?.notices ?? []).map(() => deps.now())]"],
  brings_back_a_conflict: ["watch", "const wakes = update(prs, before);", `const wakes = update(prs, before);
        prs.set(pr.number, { ...prs.get(pr.number) ?? before, mergeable: before.mergeable });`],
  brings_back_an_end: ["watch", "const wakes = update(prs, before);", `const wakes = update(prs, before);
        prs.set(pr.number, { ...prs.get(pr.number) ?? before, state: before.state });`],
  brings_back_a_count: ["watch", "const wakes = update(prs, before);", `const wakes = update(prs, before);
        prs.set(pr.number, { ...prs.get(pr.number) ?? before, trusted: before.trusted, outsiders: before.outsiders });`],
  brings_back_a_silence: ["watch", "[state, ...triesOf(hostWatch).map(({ ifTaken }) => ifTaken)]", "[state]"],
  settles_a_late_answer_as_it_was: ["watch", "const wakes = update(prs, before);", "const wakes: Pending[] = [];"],
  waits_for_other_news: ["deliver", "open.tries.map(one => ifTaken.get(one) ?? []).find(({ length }) => length > 0) ?? []", "[]"],
  takes_the_same_words_for_the_same_news: ["deliver", "apart(text, open.tries)", "text"],

  follows_a_rerun: ["runs", `const path = \`/attempts/\${about.attempt}\`;
  const { at, answer } = await askFor(gh, about, path);
  integer(about.attempt, about.attempt)(answer.run_attempt, \`\${at}.run_attempt\`);`, `const path = \`/attempts/\${await latestAttempt(gh, about)}\`;
  const { at, answer } = await askFor(gh, about, path);`],
  names_the_prompt_after_the_news: ["runs", "const requestId = `run-watch:${id}`;", "const requestId = `run-watch:${id}:${news.event}`;"],
  overlooks_a_cancel: ["runs", "if (!await requests.has(id)) return true;", ""],
  forgets_before_it_is_taken: ["runs", 'let result: Receipt | "gone";', 'let result: Receipt | "gone"; await requests.remove(id);'],
  gives_up_without_a_word: ["runs", "if (missed >= patience)", "if (missed < 0)"],
  counts_every_miss: ["runs", "misses.delete(request.id);", ""],
  forgets_the_count: ["runs", "(await requests.looks())?.misses", "(readsSoFar === 0 ? null : await requests.looks())?.misses"],
  keeps_what_nobody_can_take: ["runs", "error instanceof Refused && error.isFinal", "error instanceof Refused && error.code === null"],
  tells_a_failed_job_to_all: ["runs", 'asking.filter(({ until }) => until === "failure")', "asking"],
  uses_up_the_reserve: ["runs", "left < RESERVE", "left < 0"],
  asks_about_what_has_happened: ["ask", "if (news !== null) return { attempt, facts: news.facts };", ""],
  asks_for_an_agent_that_is_gone: ["ask", "if (!await ono.isLive(wish.agentId))", "if (false)"],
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
