// Compile an isolated copy with one selectable fault per design rule. Never
// change the checkout, driver inputs, observations or positive build.
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { resolve, dirname } from "node:path";

// [module, unique expression, replacement]
const rules = {
  hidden_report_blocks_typing: ["status", "s.apply(records, true)", "s.apply(s.records.clone(), true)"],
  typing_without_reading: ["input", "if enters < 2 && self.checked_read(id, tab, clock, deadline)?.is_some()", "if enters < 2"],
  a_later_stop_wipes_held_text: ["input", "if s.hold.is_none() {", "if true {"],
  undo_before_the_event_is_handled: ["status", "Change::Hidden | Change::Returned => self.hide()", "Change::Hidden | Change::Returned => Ok(())"],
  unchanged_tab_is_not_ready_again: ["status", "s.apply(records, true)", "if s.records==records{Ok(())}else{s.apply(records,true)}"],
  wait_goes_on_after_a_gap: ["status", "self.absence = None;\n        self.retry_at", "self.retry_at"],
  wiping_after_a_later_turn_began: ["input", "let wiped = s.wipe == Some(at)\n                && read\n                    == Some(Report {\n                        status: Status::Idle,\n                        updated_at: at,\n                    })", "let wiped = read.is_some()"],
  any_turn_lifts_the_hold: ["input", "if self.session(id)?.ended\n            || matches!", "if matches!(moment,Moment::AgentPrompt){self.update(id,|s|{s.hold=None;s.refresh()})?;} if self.session(id)?.ended || matches!"],
  wiping_on_old_reports: ["input", "if s.records == records", "if true"],
  hold_waits_for_the_paste: ["input", "if read.is_none()\n            || s.program_busy().is_some()\n            || s.hold.is_some()\n            || s.closing\n            || s.ended\n            || !matches!(s.slot, Slot::Typing { .. })", "if read.is_none() || s.program_busy().is_some() || s.closing || s.ended"],
  clear_hook_excuses_the_next_turn: ["input", "if self.session(id)?.ended\n            || matches!", "if matches!(moment,Moment::Clear){self.update(id,|s|{s.hold=None;s.refresh()})?;} if self.session(id)?.ended || matches!"],
  old_clear_after_an_unseen_turn: ["status", "self.hold = Some(id.clone());", "self.hold.get_or_insert(id.clone());"],
  pasting_on_old_reports: ["input", "if s.records == records", "if true"],
  restart_forgets_the_text: ["status", "idle && self.harness == Harness::Claude", "!gap && idle && self.harness == Harness::Claude"],
  reconnect_tells_nothing: ["log", "self.sessions().flat_map(Session::holds).collect()", "Vec::new()"],
  lifting_is_not_told: ["mod", "out.push(HostReport::TabHold {\n                change: ClearState::Freed { key },\n            });", "();"],
  hold_is_told_only_to_mail: ["mod", "out.push(HostReport::TabHold {\n                change: ClearState::Active(h),\n            });", "();"],
  link_from_a_late_read: ["input", "s.confirmation(report, false)", "s.confirmation(report, true)"],
  link_survives_a_gap: ["status", "self.expecting = None;\n        self.abandon();", "self.abandon();"],
  link_survives_another_prompt: ["input", "s.expecting = None;", "();"],
  new_idle_proves_the_turn: ["status", "Some(Status::Blocked { .. } | Status::Done | Status::Error)", "Some(Status::Idle | Status::Blocked { .. } | Status::Done | Status::Error)"],
  tab_is_free_once_taken: ["input", "report.status == Status::Working {\n                if link", "true {\n                if link"],
  old_report_confirms_the_turn: ["input", "if confirmed || !marked", "if confirmed { let old=main(&self.session(id)?.records).cloned(); if let Some(r)=old{self.update(id,|s|s.confirmation(r,true))?;} return Ok(true); } if !marked"],
  settling_frees_the_tab: ["mod", "Slot::Dirty(key.clone())", "Slot::Free"],
  any_clear_frees_the_tab: ["mod", "Some(&key.attempt)==a", "true"],
  any_hook_confirms: ["input", "text.starts_with(&marker(key)?)", "true"],
  restart_types_again: ["status", "self.abandon();\n        if let Some(t)", "self.slot = Slot::Free;self.receipts.clear();\n        if let Some(t)"],
  taken_prompt_is_forgotten: ["input", "Receipt::Taken => Some(DeliveryResult::Delivered)", "Receipt::Taken => None"],
  third_enter: ["input", "enters < 2", "enters < 3"],
  unmarked_prompt_is_ignored: ["input", "else if !marked {", "else if false {"],
  late_stop_hits_the_next_turn: ["input", "s.turn() != Some(turn)", "false"],
  stop_trusts_old_reports: ["input", "if s.records == records", "if true"],
  escape_during_a_question: ["input", "blocked(&s.records) || s.approval", "false"],
  key_before_writing_it_down: ["input", "s.stops.insert(turn.clone(), StopResult::Uncertain);", "() ;"],
  lost_reply_counts_as_not_sent: ["input", "return Ok(StopResult::Uncertain)", "return Ok(StopResult::Unavailable)"],
  id_survives_a_gap: ["status", "&& let Some(t) = self.turn.take()", "&& false && let Some(t) = self.turn.take()"],
  question_after_a_gap_hides_the_id: ["status", "&& !t.published", "&& !t.published && !(t.possible && !gap)"],
  interrupted_tab_stays_free: ["status", "idle && self.harness == Harness::Claude", "false"],
  every_interruption_is_wiped: ["status", "self.sent.as_ref() == Some(&turn)", "true"],
  any_clear_lifts_the_hold: ["mod", "h == s.hold.as_ref()", "true"],
  uncertain_escape_allows_a_wipe: ["input", "if !tab.escape()", "if !tab.escape() && false"],
  wipe_survives_a_gap: ["status", "self.sent = None;\n        self.wipe = None;", "self.sent=self.stops.iter().find(|(_,r)|**r==StopResult::Sent).map(|(id,_)|id.clone());"],
  hidden_counts_as_ended: ["status", "Change::Returned => self.hide()", "Change::Returned => self.end(EndReason::Normal,None)"],
  start_does_not_wait: ["status", "now.saturating_sub(start) >= 120_000", "true"],
  returned_tab_is_not_read: ["status", "s.apply(records, true)", "Ok(())"],
  closed_turn_is_not_stranded: ["status", "self.turn.is_some() || !self.read_since_connect", "!self.read_since_connect"],
  reconnect_does_not_wait: ["status", "!s.read_since_connect && tab.processed_seq() >= seq", "false"],
  wait_goes_on_after_a_return: ["status", "s.absence = None;", "();"],
  wait_ends_behind_the_stream: ["status", "tab.processed_seq() >= seq", "true"],
  missing_after_a_gap_is_not_stranded: ["status", "self.turn.is_some() || !self.read_since_connect", "self.turn.is_some()"],
};

process.chdir(resolve(import.meta.dirname, "../../.."));
const [model, fault] = process.argv.slice(2);
const [moduleName, before, after] = rules[fault];
// Cargo fingerprints workspace members by relative path. Give each
// mutation its own package and executable even when the build cache is warm.
const root = resolve("target/onod-drive/isolated", fault);
const pkg = "onod-" + fault;
const example = "drive_" + fault;
const read = path => readFileSync(path, "utf8");
function put(path, data) {
  const to = resolve(root, path);
  mkdirSync(dirname(to), { recursive: true });
  if (!existsSync(to) || read(to) !== data) writeFileSync(to, data);
}
put("Cargo.toml", read("Cargo.toml").replace(/^members = .*$/m, 'members = ["crates/onod"]'));
put("Cargo.lock", read("Cargo.lock"));
const base = "crates/onod";
const manifest = read(base + "/Cargo.toml")
  .replace('name = "onod"', 'name = "' + pkg + '"')
  .replaceAll('"../ono-', '"' + resolve("crates") + '/ono-');
put(base + "/Cargo.toml", manifest + '\n[lib]\nname = "onod"\n');
for (const path of ["src/lib.rs", "src/log/mod.rs", "src/delivery/mod.rs", "src/delivery/input.rs", "src/delivery/status.rs", "examples/drive.rs", "tests/common/mod.rs"]) {
  let source = read(base + "/" + path);
  if (path === (moduleName === "log" ? "src/log/mod.rs" : "src/delivery/" + moduleName + ".rs")) {
    if (source.split(before).length !== 2) throw new Error("stale mutation: " + fault);
    source = source.replace(before, after);
  }
  put(base + "/" + path.replace("examples/drive.rs", "examples/" + example + ".rs"), source);
}
const build = spawnSync("cargo", ["run", "-q", "--offline", "--manifest-path", root + "/Cargo.toml",
  "--target-dir", resolve("target/onod-drive/build"), "-p", pkg, "--example", example, "--", model],
  { stdio: "inherit", env: { ...process.env, RUSTFLAGS: "-Awarnings" } });
process.exitCode = build.status ?? 1;
