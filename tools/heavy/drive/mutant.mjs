// Compiles a copy of heavy with one rule broken, and drives it. A test in specs/heavy-queue.spock or specs/heavy-guard.spock
// starts it with the name of the driver and of the change, and expects the copy to diverge from the model.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import process from "node:process";

// [module, expression that occurs once, replacement]
const rules = {
  // Who may start.
  admits_by_what_is_free_now: ["waiter", "jobs.iter().filter(|job| job.is_running()).collect()", "jobs.iter().filter(|job| job.is_running() && job.guard().is_some_and(|guard| guard.used > 0)).collect()"],
  forgets_the_cores: ["queue", " && cores <= u64::from(self.cores)", ""],
  forgets_the_number_of_jobs: ["queue", " && jobs <= self.jobs", ""],
  whoever_fits_may_pass: ["queue", "(at == 0 || !self.could_delay(*job, first, running))", "true"],
  nobody_passes: ["queue", "(at == 0 || !self.could_delay(*job, first, running))", "at == 0"],
  any_that_may_goes_first: ["queue", "line.iter().enumerate().position(", "line.iter().enumerate().rposition("],
  waits_for_one_that_does_not_look: ["waiter", "if self.watch.is_late(&id, AWAY) {", "if false {"],
  keeps_no_place: ["waiter", "if self.watch.is_late(&id, AWAY) {", "if self.watch.is_late(&id, AWAY) {\n                    folder.remove(id)?;"],
  starts_while_memory_is_low: ["waiter", "match settings.pressure(system.memory())? {", "match Pressure::Normal {"],
  keeps_what_can_never_fit: ["waiter", "if let Some(why) = too_much(self.file.need, settings) {", "if let Some(why) = too_much(self.file.need, settings).filter(|_| false) {"],
  a_released_job_counts: ["files", "self.file.stage == Stage::Running && !self.is_released()", "self.file.stage == Stage::Running"],
  low_stops_several_at_a_time: ["low", "if has_to_wait || used < spare_below {", "if used < spare_below {"],
  low_waits_for_ever: ["low", "!has_passed(*since, PATIENCE)", "true"],
  low_leaves_no_pause: ["low", " || !has_passed(self.gone_at, PAUSE)", ""],
  low_counts_the_time_of_sleep: ["low", "self.now = self.awake.at(now);", "self.now = now;"],
  low_forgets_one_between_two_guards: ["low", ".filter(|job| !self.guards.is_late(&key(job), LATE))", ".filter(|job| job.guard().is_some() && !self.guards.is_late(&key(job), LATE))"],
  // One job and its guards.
  starts_the_job_before_the_guard_knows_it: ["front", "known.iter().any(|member| Some(member.id) == main)", "main.is_some()"],
  a_dead_guard_is_not_replaced: ["front", "self.failures = if was_at_once { self.failures + 1 } else { 0 };", "self.failures = 0;\n                    if !was_at_once { return Ok(()); }"],
  a_stuck_guard_is_not_replaced: ["front", "Child::Runs if self.watch.is_late(&self.file.guard, LATE)", "Child::Runs if false"],
  goes_on_although_no_guard_lives: ["front", "const MOST_FAILURES: u32 = 3;", "const MOST_FAILURES: u32 = u32::MAX;"],
  a_front_that_cannot_look_releases: ["front", "if self.has_run {", "if false {"],
  a_halted_front_is_left_alone: ["others", "(has_front || has_guard) && !self.watch.is_late(&key(job), LATE)", "has_front || has_guard"],
  nobody_takes_over: ["others", "if self.stop(job, folder, system)? {", "if false {"],
  runs_on_without_a_front: ["guard", "} else if !has_front {", "} else if false {"],
  leaves_what_is_left: ["guard", "} else if main_has_ended {", "} else if false {"],
  goes_over_and_stays: ["guard", "if used > self.job.file.need.memory {", "if false {"],
  stops_it_and_then_says_why: ["guard", "self.file.reason = Some(Reason::OverBudget(used));\n            self.save(folder);", "self.file.reason = Some(Reason::OverBudget(used));"],
  frees_it_with_its_guards: ["keeper", "self.empty >= EMPTY_LOOKS", "true"],
  one_look_is_enough: ["keeper", "self.empty >= EMPTY_LOOKS", "self.empty > 0"],
  a_new_guard_knows_nothing: ["keeper", "for member in job.known() {", "for member in &job.file.main {"],
  forgets_the_mark: ["family", "if shows_mark(process) {", "if false && shows_mark(process) {"],
  goes_by_the_process_id: ["family", "self.members.contains_key(&process.id.unique)", "self.members.values().any(|kept| kept.member.id.pid == process.id.pid)"],
  hears_a_child_only_after_its_parent: ["family", "if unexplained.len() == before {", "if unexplained.len() <= before {"],
  follows_nobody_new: ["keeper", "told.into_iter().chain(new)", "Vec::<Identity>::new()"],
  a_new_guard_follows_nobody: ["keeper", "for member in keeper.members() {", "for member in Vec::<Member>::new() {"],
  takes_the_news_of_another_job: ["keeper", "let news = if self.hears {", "let news = if true {"],
  takes_a_full_disk_for_a_stuck_guard: ["front", " && self.save(folder).is_err() {", " && false {"],
  takes_a_full_disk_for_a_stuck_job: ["guard", "if std::mem::take(&mut self.could_not_write) {", "if false {"],
  waits_for_the_folder: ["front", "if self.awake_for.saturating_sub(since) >= PATIENCE {\n                self.failures", "if false {\n                self.failures"],
  a_guard_that_was_replaced_writes_again: ["files", 'self.root.join(format!("{id}.guard-{number}"))', 'self.root.join(format!("{id}.guard-{}", number.min(1)))'],
};

process.chdir(resolve(import.meta.dirname, "../../.."));
const [driver, fault, ...args] = process.argv.slice(2);
if (!Object.hasOwn(rules, fault)) throw new Error("no rule is called " + fault);
const [changed, before, after] = rules[fault];
const root = resolve("target/heavy-drive", fault);
const crate = "tools/heavy";
const shared = "crates/processes";
const read = path => readFileSync(path, "utf8");
function put(path, data) {
  const to = resolve(root, path);
  mkdirSync(dirname(to), { recursive: true });
  // Cargo looks at the time of a file, so one that is the same stays as it is.
  if (!existsSync(to) || read(to) !== data) writeFileSync(to, data);
}
// A name of its own, so that no copy runs what was compiled for another.
const name = "heavy-" + fault.replaceAll("_", "-");
put("Cargo.toml", read("Cargo.toml").replace(/^members = .*$/m, `members = ["${crate}", "${shared}"]`));
put("Cargo.lock", read("Cargo.lock"));
put(crate + "/Cargo.toml", read(crate + "/Cargo.toml").replace('name = "heavy"', `name = "${name}"`) + '\n[lib]\nname = "heavy"\n');
put(shared + "/Cargo.toml", read(shared + "/Cargo.toml"));
for (const folder of [crate, shared]) {
  for (const file of readdirSync(folder + "/src")) {
    if (file === "main.rs") continue;
    let source = read(`${folder}/src/${file}`);
    if (folder === crate && file === changed + ".rs") {
      if (source.split(before).length !== 2) throw new Error("stale mutation: " + fault);
      source = source.replace(before, () => after);
    }
    put(`${folder}/src/${file}`, source);
  }
}
put(`${crate}/examples/${fault}.rs`, read(`${crate}/examples/${driver}.rs`));
const { status } = spawnSync(
  "cargo",
  ["run", "-q", "--offline", "--manifest-path", root + "/Cargo.toml", "--target-dir", resolve("target/heavy-drive/build"), "-p", name, "--example", fault, "--", ...args],
  { stdio: "inherit", env: { ...process.env, RUSTFLAGS: "-Awarnings" } },
);
process.exitCode = status ?? 1;
