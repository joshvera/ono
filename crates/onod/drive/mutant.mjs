// Compile an isolated copy with one selectable fault per design rule. Never
// change the checkout, driver inputs, observations or positive build.
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, writeFileSync, existsSync } from "node:fs";
import { resolve, dirname } from "node:path";

const files = {
  input: "crates/onod/src/delivery/input.rs",
  held: "crates/onod/src/delivery/held.rs",
  mod: "crates/onod/src/delivery/mod.rs",
  status: "crates/onod/src/delivery/status.rs",
  log: "crates/onod/src/log/mod.rs",
  opens: "crates/onod/src/opens.rs",
  names: "crates/onod/src/names.rs",
  rest: "crates/onod/src/delivery/rest.rs",
  background: "crates/onod/src/background.rs",
  tie: "crates/onod/src/delivery/background.rs",
  caller: "crates/onod/src/caller.rs",
  admin: "crates/onod/src/admin.rs",
  decision: "crates/onod/src/decision.rs",
  deciding: "crates/onod/src/engine/deciding.rs",
  daemon: "crates/onod/src/daemon.rs",
  prompt: "crates/ono/src/settle/prompt.rs",
  // The status table that onod asks about turns and the gate.
  report: "crates/onod/src/restarted.rs",
  table: "crates/ono-harnesses/src/status.rs",
  kinds: "crates/ono-harnesses/src/lib.rs",
};
// [module, unique expression, replacement]
const rules = {
  hidden_report_blocks_typing: ["status", "s.reopen(records, clock)", "s.reopen(s.records.clone(), clock)"],
  typing_without_reading: ["input","if let Err(why) = self.checked_read(id, tab, clock, deadline)? {\n            return Ok(Check::Failed(why));","if let Some(why) = None::<Unread> {\n            return Ok(Check::Failed(why));"],
  a_later_stop_wipes_held_text: ["input", "if s.hold.is_none() {", "if true {"],
  undo_before_the_event_is_handled: ["status", "Change::Hidden | Change::Returned => self.hide(Abandoned::OutOfSight)", "Change::Hidden | Change::Returned => Ok(())"],
  unchanged_tab_is_not_ready_again: ["status", "s.reopen(records, clock)", "if s.records==records{s.closing=false;s.read_since_connect=true;Ok(())}else{s.reopen(records, clock)}"],
  wait_goes_on_after_a_gap: ["status", "self.absence = None;\n        self.closed = None;\n        self.missing = None;\n        self.retry_at", "self.closed = None;\n        self.missing = None;\n        self.retry_at"],
  wiping_after_a_later_turn_began: ["input", "let wiped = s.wipe == Some(at)\n                && read\n                    == Ok(Report {\n                        status: Status::Idle,\n                        updated_at: at,\n                    })", "let wiped = read.is_ok()"],
  any_turn_lifts_the_hold: ["input", "if self.session(id)?.ended\n            || matches!", "if matches!(moment,Moment::AgentPrompt){self.update(id,|s|{s.hold=None;s.refresh()})?;} if self.session(id)?.ended || matches!"],
  wiping_on_old_reports: ["input", "if s.records == records", "if true"],
  hold_waits_for_the_paste: ["input","            && s.hold.is_none()\n            && !s.closing\n            && !s.ended\n            && matches!(s.slot, Slot::Typing { .. });","            && !s.closing\n            && !s.ended;"],
  clear_hook_excuses_the_next_turn: ["input", "if self.session(id)?.ended\n            || matches!", "if matches!(moment,Moment::Clear){self.update(id,|s|{s.hold=None;s.refresh()})?;} if self.session(id)?.ended || matches!"],
  old_clear_after_an_unseen_turn: ["status", "self.hold = Some(id.clone());", "self.hold.get_or_insert(id.clone());"],
  pasting_on_old_reports: ["input", "if s.records == records", "if true"],
  restart_forgets_the_text: ["status", "if held {", "if held && !gap {"],
  reconnect_tells_nothing: ["log", "self.managed().flat_map(Session::holds).collect()", "Vec::new()"],
  lifting_is_not_told: ["mod", "out.push(HostReport::TabHold {\n                change: ClearState::Freed { key },\n            });", "();"],
  hold_is_told_only_to_mail: ["mod", "out.push(HostReport::TabHold {\n                change: ClearState::Active(h),\n            });", "();"],
  link_from_a_late_read: ["input", "s.confirmation(report, false,", "s.confirmation(report, true,"],
  link_survives_a_gap: ["status", "self.expecting = None;\n        self.abandon(why);", "self.abandon(why);"],
  link_survives_another_prompt: ["input", "s.expecting = None;", "();"],
  new_idle_proves_the_turn: ["status", "| Status::Blocked { .. }\n                        | Status::Done", "| Status::Idle | Status::Blocked { .. }\n                        | Status::Done"],
  tab_is_free_once_taken: ["input", "report.status == Status::Working {\n                if link", "true {\n                if link"],
  old_report_confirms_the_turn: ["input","if confirmed || is_persons","if confirmed { let old=main(&self.session(id)?.records).cloned(); if let Some(r)=old{self.update(id,|s|s.confirmation(r,true,clock.awake_ms()))?;} return Ok(true); } if is_persons"],
  settling_frees_the_tab: ["held","self.slot = Slot::Dirty(key.clone());","self.slot = Slot::Free;"],
  any_clear_frees_the_tab: ["held","Some(&key.attempt) == attempt","true"],
  any_hook_confirms: ["input","let mut found = self.texts_in(prompt);","let mut found: Vec<_> = self.receipts.iter().map(|r| r.key.clone()).collect();"],
  restart_types_again: ["status","self.abandon(why);\n        self.lose_sight();","self.slot = Slot::Free;self.receipts.clear();"],
  taken_prompt_is_forgotten: ["input","r.key.message == k.message && r.result.is_taken()","false && r.result.is_taken()"],
  third_enter: ["input", "enters >= 2", "enters >= 3"],
  unmarked_prompt_is_ignored: ["input","if earlier || is_persons {","if earlier {"],
  late_stop_hits_the_next_turn: ["input", "s.turn() != Some(turn)", "false"],
  stop_trusts_old_reports: ["input", "if s.records == records", "if true"],
  escape_during_a_question: ["input", "blocked(&s.records) || s.approval", "false"],
  key_before_writing_it_down: ["input", "s.stops.insert(turn.clone(), StopResult::Uncertain);", "() ;"],
  lost_reply_counts_as_not_sent: ["input", "return Ok(StopResult::Uncertain)", "return Ok(StopResult::Unavailable)"],
  id_survives_a_gap: ["table", "if now == before\n        || now\n", "if now == before || !matches!(state.turn, Turn::Closed) && matches!(now.map(|r| &r.status), Some(Status::Working | Status::Blocked { .. }))\n        || now\n"],
  question_after_a_gap_hides_the_id: ["table", "state.turn = Turn::PossiblyOpen {\n                id: id.clone(),\n                published: true,\n            };\n            Some(Lifecycle::Working)", "None"],
  interrupted_tab_stays_free: ["status", "if held {", "if false {"],
  every_interruption_is_wiped: ["status", "self.sent.as_ref() == Some(turn)", "true"],
  any_clear_lifts_the_hold: ["held","hold == s.hold.as_ref()","true"],
  uncertain_escape_allows_a_wipe: ["input", "if !tab.escape()", "if !tab.escape() && false"],
  wipe_survives_a_gap: ["status", "self.sent = None;\n        self.wipe = None;", "self.sent=self.stops.iter().find(|(_,r)|**r==StopResult::Sent).map(|(id,_)|id.clone());"],
  hidden_counts_as_ended: ["status", "Change::Returned => self.hide(Abandoned::OutOfSight)", "Change::Returned => self.end(EndReason::Normal,false,None)"],
  start_does_not_wait: ["status", "asked_ms.saturating_sub(since_ms) >= UNDO_MS", "true"],
  returned_tab_is_not_read: ["status", "s.reopen(records, clock)", "{s.closing=false;s.read_since_connect=true;Ok(())}"],
  closed_turn_is_not_stranded: ["table", "!matches!(state.turn, Turn::Closed) || !was_read(state.tab)", "!was_read(state.tab)"],
  reconnect_does_not_wait: ["status", "if !self.read_since_connect {\n            if self.boot", "if false {\n            if self.boot"],
  wait_goes_on_after_a_return: ["status", "s.absence = None;", "();"],
  wait_ends_behind_the_stream: ["status", "if processed < seq {", "if processed < seq && self.closed.is_some() {"],
  block_closed_ends_the_session: ["status", "self.closed = Some(Closed::default());\n                Ok(())", "self.observe(Observation::Live(Change::BlockClosed), clock)"],
  missing_after_block_closed_is_gone: ["status", "asked_ms.saturating_sub(since_ms) >= MOVE_MS", "true"],
  moved_tab_is_looked_for_where_it_was: ["status", "place.tab = tab.0;", "drop((place, tab));"],
  short_wait_goes_on_after_a_move: ["status", "self.closed = None;\n        self.missing = None;\n        self.retry_at", "self.missing = None;\n        self.retry_at"],
  short_wait_ends_behind_the_stream: ["status", "if processed < seq {", "if processed < seq && self.closed.is_none() {"],
  unanswered_second_counts: ["status", "(read.is_none() || s.missing.take().is_some())", "s.missing.take().is_some()"],
  late_second_counts: ["status", "(read.is_none() || s.missing.take().is_some())", "read.is_none()"],
  answer_counts_when_the_next_is_due: ["status", "< 2 * POLL_MS", "<= 2 * POLL_MS"],
  skipped_second_counts: ["status", "closed.quiet.filter(in_time)", "closed.quiet.filter(|q| in_time(q) || true)"],
  missing_after_a_gap_is_not_stranded: ["table", "!matches!(state.turn, Turn::Closed) || !was_read(state.tab)", "!matches!(state.turn, Turn::Closed)"],
  a_lost_answer_counts_as_failed: ["opens", "OpenError::Refused(error) =>", "OpenError::Refused(error) | OpenError::Unanswered(error) =>"],
  open_is_not_written_down: ["opens", "self.requests.start(request, session, plan)", "Ok(drop((request, session, plan)))"],
  placeholder_opens_another_way: ["opens", "rex.reopen(&self.key, self.opened_as,", "rex.reopen(&self.key, if self.opened_as == OpenedAs::Tab { OpenedAs::Split } else { OpenedAs::Tab },"],
  missing_counts_as_gone: ["opens", "asked_ms.saturating_sub(absence.since_ms) >= ABSENCE_MS", "true"],
  moved_counts_as_gone: ["opens", "if now.handled < seq {", "if now.news.is_some() { return Verdict::NoTab; } if now.handled < seq {"],
  placeholder_is_followed: ["opens", "program.is_some_and(|name| ![", "program.is_some_and(|name| true || !["],
  starting_program_is_followed: ["opens", '!["rex", "ono",', '!["ono",'],
  any_file_is_trusted: ["opens", "placeholder::has_signed(&file, &answer.block)", "fs::read(&file).is_ok_and(|ids| !ids.is_empty())"],
  old_key_is_trusted: ["opens", "age.is_some_and(|age| age < TRUST_MS)", "age.is_some()"],
  key_is_trusted_after_rex_restarts: ["opens", "&& self.instance == instance", "&& (true || self.instance == instance)"],
  gone_behind_the_stream: ["opens", "if now.handled < seq {", "if false {"],
  return_does_not_restart_the_wait: ["opens", "Some(absence) if absence.news == now.news =>", "Some(absence) =>"],
  gap_does_not_restart_the_wait: ["opens", "for waiting in self.waiting.values_mut() {\n            waiting.absence = None;", "for waiting in self.waiting.values_mut() {"],
  old_reply_ends_the_wait: ["opens", "asked_ms.saturating_sub(absence.since_ms)", "now.awake_ms.saturating_sub(absence.since_ms)"],
  person_settles_too_early: ["opens", "plan.can_be_trusted(now_ms, instance)\n            .then_some(", "false.then_some("],
  one_failed_check_gives_up: ["input","if ms >= PATIENCE_MS {","if true {"],
  clear_only_looks: ["held","tab.delete_text();","();"],
  emptying_is_not_checked: ["held","let done = emptying.empty == 2;","let done = !begins;"],
  text_must_come_first: ["input",".filter(|marker| is_closed(prompt, marker))",".filter(|marker| marker.at == 0 && is_closed(prompt, marker))"],
  late_prompt_changes_nothing: ["input",".is_some_and(|r| r == Receipt::Typed || r.is_given_up())",".is_some_and(|r| r == Receipt::Typed)"],
  resend_ignores_a_late_prompt: ["input","r.key.message == k.message && r.result.is_taken()","r.key == *k && r.result.is_taken()"],
  quoted_marker_confirms: ["input",".filter(|marker| is_closed(prompt, marker))",".filter(|marker| true || is_closed(prompt, marker))"],
  enter_sends_whatever_is_there: ["input","            Check::Changed\n        })","            Check::Unsent\n        })"],
  paste_joins_a_draft: ["input","if !stays || !self.composer_is_empty(id, tab, clock) {","if !stays {"],
  held_tab_needs_a_clear: ["status","self.freeing.turned = true;","();"],
  read_needs_a_clear: ["held","self.freeing.read |= read;","();"],
  tab_heals_without_a_look: ["held","let good = self.rests(id, tab, clock)? && self.composer_is_empty(id, tab, clock);\n        // An event","let good = self.rests(id, tab, clock)?;\n        // An event"],
  turn_outruns_a_resend: ["input","if s.is_outrun(&key, d.seen) {","if false {"],
  gap_hides_a_turn: ["status","self.emit(Lifecycle::Gap)?;","();"],
  restart_forgets_a_read: ["status","self.lose_sight();","self.lose_sight();self.freeing = Freeing::default();"],
  a_refusal_waits_for_an_event: ["input","Slot::Free => self.tend_refusal(id, tab, clock),","Slot::Free => Ok(()),"],
  a_restart_forgets_the_refusal: ["status","self.lose_sight();","self.lose_sight();self.refused = false;"],
  a_refusal_leaves_a_receipt: ["input","s.receipts.retain(|r| r.key != key);","();"],
  own_event_is_a_rename: ["names", "at.revision > self.seen", "true"],
  // This one also stands for an older onod in specs/adoption-and-rename.spock.
  correction_buries_a_rename: ["names", "if was_buried && !self.is_guest()", "if false && was_buried && !self.is_guest()"],
  only_the_last_write_is_kept_in_mind: ["names", "if self.stored.is_theirs {\n                    self.buried.push(", "if self.stored.is_theirs {\n                    self.buried.clear();\n                    self.buried.push("],
  only_the_last_that_waited_is_told: ["names", "self.news.push((self.stored.renames, label));", "self.news = vec![(self.stored.renames, label)];"],
  own_events_are_dug_up: ["names", "at.revision < b.until;\n        let was_buried", "at.revision <= b.until;\n        let was_buried"],
  whose_name_it_is_is_not_on_file: ["names", "    pub is_theirs: bool,", "    #[serde(skip)]\n    pub is_theirs: bool,"],
  a_dug_up_name_counts_as_shown: ["names", "self.stored.agreed = shown;", "let _ = shown;"],
  agents_update_gives_way: ["names", "self.stored.is_theirs &= self.stored.untaken || !is_new;", ""],
  events_do_not_wait_for_the_answer: ["names", "let is_settled = self.stored.stage == Stage::Known && self.stored.writing.is_none();", "let is_settled = self.stored.stage == Stage::Known;"],
  lost_write_is_a_rename: ["names", "self.stored.lost_labels.iter().any(|l| l.label == *label)", "false"],
  lost_write_is_ours_forever: ["names", "&& now.awake_ms < lost.until_ms", ""],
  lost_write_reaches_another_rex: ["names", "lost.era == *now.era &&", ""],
  name_wins_after_a_gap: ["names", "self.look(at.label);\n            return;", "self.stored.agreed = at.label;\n            return;"],
  crossed_name_undoes_a_rename: ["names", "if taken < self.stored.renames {", "if false {"],
  move_is_a_rename: ["names", "if is_same && was_guest == taken {", "if true {"],
  revisions_are_the_same_everywhere: ["names", "self.waits = false;\n        self.seen = at.revision;", "self.waits = false;\n        self.seen = self.seen.max(at.revision);"],
  refused_write_is_repeated: ["names", "Err(_) => self.waits = true,", "Err(_) => {}"],
  older_file_counts_from_zero: ["names", "impl From<Stored> for Names {\n    fn from(stored: Stored) -> Self {", "impl From<Stored> for Names {\n    fn from(mut stored: Stored) -> Self {\n        if stored.stage == Stage::Nothing { stored.stage = Stage::Known; }"],
  named_tab_loses_its_name: ["names", "if is_named_by_tab &&", "if false && is_named_by_tab &&"],
  rename_before_the_first_name_is_missed: ["names", "Stage::Read => {\n                self.stored.stage = Stage::ToldAfterRead;\n                self.sight = Sight::Unread;\n            }", "Stage::Read => self.stored.stage = Stage::Known,"],
  guest_renames_the_window: ["names", "if self.is_lost(&label) || self.is_guest() {", "if self.is_lost(&label) {"],
  untaken_rename_is_written_over: ["names", "&& !self.stored.untaken\n            && !self.waits", "&& !self.waits"],
  repeated_rename_has_the_label_of_now: ["names", "then_some((*renames, wanted))", "then_some((*renames, &self.stored.agreed))"],
  label_of_an_open_is_not_known: ["names", "agreed: sent,", "agreed: None,"],
  write_is_not_stored: ["names", "era: era.clone(),\n        });\n        Some(Write {", "era: era.clone(),\n        });\n        if true { self.stored.writing = None; }\n        Some(Write {"],
  composer_is_not_looked_at: ["rest", "if !screen.is_empty_composer(harness) {", "if false {"],
  other_records_are_ignored: ["rest", "s.records.values().any(|r| r.status == Status::Working);", "false;"],
  a_fresh_prompt_is_ignored: ["rest", ".is_some_and(|at| now < at.saturating_add(AFTER_A_PROMPT_MS))", ".is_some_and(|_| false)"],
  typing_goes_on_during_a_restart: ["input", "if s.held_for_restart {", "if false {"],
  lifting_the_hold_is_not_told: ["rest", "if was && !held && s.gate && !s.ended {", "if false {"],
  a_moved_conversation_is_restarted: ["rest", "if self.harness != Harness::Claude {", "if true {"],
  an_agents_own_turn_is_not_a_prompt: ["input", "if by_itself && !self.session(id)?.ended {", "if false {"],
  a_prompt_ends_agys_work: ["rest", "Moment::Stopped { background } if session.harness == Harness::Agy => *background,", "Moment::Stopped { background } if session.harness == Harness::Agy => *background,\n            Moment::Prompt => false,"],
  the_close_does_not_look_again: ["report", "if let Some(why) = steps.known()? {", "if let Some(why) = None::<Unrest> {"],
  a_lost_rex_is_told_as_an_end: ["report", "} => reason.clone(),", "} if reason.is_empty() => reason.clone(),"],
  the_workers_claim_is_kept: ["report", "(_, failed) if !self.opened => failed,", "(_, failed) if false => failed,"],
  a_followed_session_is_restarted: ["rest", "(self.goes_on_elsewhere() || self.copy().is_some()).then(|| {", "false.then(|| {"],
  a_dead_successor_is_kept: ["report", "            self.successor = None;\n", ""],
  a_dead_session_holds_the_role: ["report", "self.role = Holder::Unknown;", ""],
  an_unopened_session_is_offered_the_role: ["report", "self.successor.as_deref().filter(|_| self.opened)", "self.successor.as_deref()"],
  a_waiting_question_is_closed: ["rest", "if let Some(busy) = s.busy() {\n            return Ok(Some(Unrest::Busy(busy)));\n        }", ""],
  a_working_agent_is_closed: ["rest", "if let Some(busy) = s.busy() {\n            return Ok(Some(Unrest::Busy(busy)));\n        }\n        // Its turn is over, but a close would end its jobs.\n        if s.rests() {\n            return Ok(Some(Unrest::Background));\n        }\n        // Not only the main record: each of them is something that runs or asks.\n        let works = s.records.values().any(|r| r.status == Status::Working);\n        if works || s.turn.is_some() {", "if false {"],
  gone_hooks_are_not_noticed: ["rest", ".is_ok_and(|text| has_hooks(&text, name)) {", ".is_ok_and(|text| has_hooks(&text, name)) && false {"],
  another_config_directory_is_not_noticed: ["rest", "&& real(opened) != real(&entry.config_dir)", "&& real(opened) != real(&entry.config_dir) && false"],
  a_missing_transcript_is_resumed: ["rest", "match transcript.try_exists() {", "match transcript.try_exists().map(|_| true) {"],
  nothing_is_tied: ["background", "if !self.begun.contains(&agent) =>", "if false && !self.begun.contains(&agent) =>"],
  any_shape_is_tied: ["caller","let above = daemon_of(agent)?.parent()?;","if true { return Some(agent); }\n    let above = daemon_of(agent)?.parent()?;"],
  an_agent_below_the_tied_one_counts: ["background","Err(Refusal::Nested) => return Ok(Found::default()),","Err(Refusal::Nested) => known.keys().next().map(String::as_str),"],
  a_new_conversation_is_tied: ["background", "if !self.begun.contains(&agent) =>", "=>"],
  the_conversation_is_tied: ["background", "let Some(prompt) = heard.prompt else {", "let tied = tied.or_else(|| log.sessions().find(|s| s.background().is_some() && s.conversation().is_some_and(|c| c.id == heard.conversation)).map(Session::id));\n        let Some(prompt) = heard.prompt else {"],
  tying_forgets_nothing: ["tie", "if !s.full {", "if false {"],
  a_tie_stays_with_its_first_tab: ["background", "([id], _, Some(agent))", "([id], None, Some(agent))"],
  the_own_prompt_unties_nothing: ["background", "Self::Tab if goes_on(moment) =>", "Self::Tab if false && goes_on(moment) =>"],
  the_move_is_not_noted: ["background", "log.note_move(&id, Moved { from, copy })?;", "drop((from, copy));"],
  the_note_outlives_the_way_back: ["tie","s.elsewhere = false;\n            s.moved = None;","s.elsewhere = false;"],
  the_note_outlives_a_start: ["mod", "s.moved = None;", "();"],
  a_job_of_the_own_process_brings_the_old_one_back: ["background", "Self::Tab if !goes_on(moment) &&", "Self::Tab if false && !goes_on(moment) &&"],
  a_late_marker_of_another_session_counts: ["background", "if !log.is_anothers_prompt(tied, prompt) =>", "=>"],
  an_unsaved_copy_is_resumed: ["background", "is_saved.then(||", "(is_saved || true).then(||"],
  the_window_stays_open: ["tie", "self.entered_at.is_some_and(is_recent)", "(self.entered_at.is_some_and(is_recent) || self.entered_at.is_some())"],
  a_daemon_with_a_terminal_counts: ["caller"," && !daemon.has_terminal()?",""],
  a_daemon_below_a_session_counts: ["caller","(!is_below_another).then_some(agent)","Some(agent)"],
  a_restart_forgets_new_ones: ["background","Ok(bytes) => serde_json::from_slice(&bytes)?,","Ok(_) => Vec::new(),"],
  a_lost_tie_is_forgotten: ["tie","self.elsewhere |= self.background.take().is_some();","self.background = None;"],
  an_open_session_gets_the_note: ["background","let [session] = candidates[..] else {","let open: Vec<_> = candidates.iter().copied().filter(|s| !s.ended()).collect();\n    let candidates = if open.is_empty() { candidates } else { open };\n    let [session] = candidates[..] else {"],
  // crates/ono/drive/settle.mjs
  no_approval_is_needed: ["deciding", "approved.map(Question::Decide)", "Some(Question::Decide(approved.unwrap_or_else(|| Decision { message: settle.message.clone(), session: settle.session.clone(), attempt: settle.attempt.clone(), action: settle.action, seen: 0 })))"],
  anybody_can_write_the_approval: ["admin", "!found.is_file() || found.uid() != self.owner || found.mode() & 0o022 != 0", "!found.is_file() || found.uid() != self.owner"],
  any_message_is_approved: ["decision", "(found.settle() == *settle).then_some(found)", "{ let mine = Decision { message: settle.message.clone(), ..found }; (mine.settle() == *settle).then_some(mine) }"],
  any_session_is_approved: ["decision", "(found.settle() == *settle).then_some(found)", "{ let mine = Decision { session: settle.session.clone(), ..found }; (mine.settle() == *settle).then_some(mine) }"],
  any_attempt_is_approved: ["decision", "(found.settle() == *settle).then_some(found)", "{ let mine = Decision { attempt: settle.attempt.clone(), ..found }; (mine.settle() == *settle).then_some(mine) }"],
  any_answer_is_approved: ["decision", "(found.settle() == *settle).then_some(found)", "{ let mine = Decision { action: settle.action, ..found }; (mine.settle() == *settle).then_some(mine) }"],
  the_approval_forgets_what_was_shown: ["decision", "(found.settle() == *settle).then_some(found)", "(found.settle() == *settle).then_some(Decision { seen: u32::MAX, ..found })"],
  ono_settles_without_a_password: ["prompt", "if !machine.asks_for_a_password()? {", "if false {"],
  an_older_worker_is_asked: ["deciding", "if !self.questions.is_known {", "if false {"],
  onod_does_not_wait_for_the_hello: ["daemon", "    wait_for_hello(shared)?;\n    let late", "    let late"],
  the_last_worker_counts_for_the_next: ["deciding", "self.questions.is_known = false;", ""],
  a_lost_connection_is_a_yes: ["deciding", "\"the connection to the worker broke, so it is not known whether the prompt was settled: run this again\"", "return Ok(Told::Settled)"],
  a_lost_connection_is_a_no: ["deciding", "\"the connection to the worker broke, so it is not known whether the prompt was settled: run this again\"", "\"Nobody has to decide about this prompt any more.\""],
  a_question_outlasts_its_connection: ["deciding", "for posed in self.questions.posed.values_mut() {", "for posed in self.questions.posed.values_mut() {\n            posed.is_sent = false;\n            continue;"],
  any_answer_will_do: ["deciding", "self.questions.posed.get_mut(request)", "self.questions.posed.values_mut().next()"],
  ono_uses_an_approval_before_it_refuses: ["prompt", "if !machine.asks_for_a_password()? {", "if pass_on(state, &Decision::new(prompt, action).settle())? {\n        return Ok(settled(action));\n    }\n    if !machine.asks_for_a_password()? {"],
  // drive/resting.spock
  a_rest_counts_as_work: ["table", "(is_over || rests(&state.records, state.doubt))", "is_over"],
  counted_tasks_are_never_a_rest: ["kinds", "Some(Status::RestingBeside { tasks }) => are_jobs(records, *tasks),", "Some(Status::RestingBeside { .. }) => false,"],
  a_subagent_counts_as_a_job: ["kinds", "if !is_job(id) {", "if false {"],
  a_task_without_a_record_counts_as_a_job: ["kinds", "jobs >= tasks", "true"],
  an_unknown_task_keeps_the_turn_going: ["table", "has_stopped(&previous.records, previous.doubt)", "rests(&previous.records, previous.doubt)"],
  a_prompt_joins_the_resting_turn: ["table", "let is_over = was_resting || state.went_on;", "let is_over = false;"],
  the_turn_that_went_on_takes_the_prompt: ["table", "let is_over = was_resting || state.went_on;", "let is_over = was_resting;"],
  a_job_ends_the_turn: ["table", "Some(Lifecycle::Continued { turn })", "{ drop(turn); Some(end_turn(state, Outcome::Completed, inputs)) }"],
  going_on_is_not_told: ["table", "Some(Lifecycle::Continued { turn })", "{ drop(turn); None }"],
  a_notice_leaves_the_rest_open: ["input", "if !s.ended && (prompt.is_some() || by_itself) {", "if !s.ended && prompt.is_some() {"],
  a_failed_read_counts_as_read: ["input", "let is_read = read.is_ok();", "let is_read = true;"],
  a_doubt_is_never_settled: ["input", "s.observe(Observation::Checked, clock)", "Ok(())"],
  going_on_is_never_forgotten: ["input", "(s.doubt_due, s.went_on) = (None, false)", "s.doubt_due = None"],
  a_kept_prompt_is_linked: ["input", "let link = link && !self.queued;", ""],
  ready_is_not_said_again: ["status", "self.gate &= !takes_back_ready(&events);", "();"],
  the_same_report_stays_as_it_was_read: ["status", "&& !harness::is_same(r, old)", ""],
  a_tab_with_shells_is_closed: ["rest", "if s.rests() {", "if s.rests() {\n            return Ok(None);\n        }\n        if false {"],
  a_stop_does_not_wait_for_the_hook: ["input", "self.went_on || self.doubt == Some(Doubt::Any)", "self.doubt == Some(Doubt::Any)"],
  a_stop_does_not_wait_after_a_failed_read: ["input", "self.went_on || self.doubt == Some(Doubt::Any)", "self.went_on"],
  work_does_not_start_the_time_anew: ["status", "if next.went_on || next.doubt == Some(Doubt::Any) {", "if next.went_on {"],
  nor_does_work_that_the_read_finds: ["input", "if self.session(id)?.doubt_due.is_some_and(|due| now < due) {", "if false {"],
  work_before_the_hook_is_forgotten: ["input", "std::mem::take(&mut self.ran_unexplained) && !self.queued", "false"],
  a_hook_looks_twice: ["input", "Some(read) => read,", "Some(_) => self.checked_read(id, tab, clock, deadline)?,"],
  a_job_gets_the_turn_of_a_prompt: ["input", "if !by_itself || s.harness == Harness::Claude && !s.queued {", "if !by_itself {"],
  a_refused_text_is_typed_over: ["input", "self.refused = true;\n                self.refused_look_at", "self.refused_look_at"],
  a_person_gets_the_turn_of_a_prompt: ["input", "s.expecting = None;", "s.expecting = s.expecting.take().filter(|_| !by_itself);"],
  a_draft_outlasts_the_work_after_it: ["status", "Lifecycle::Continued { .. } => {\n                    self.sees_work();", "Lifecycle::Continued { .. } => {"],
};

process.chdir(resolve(import.meta.dirname, "../../.."));
const [model, fault] = process.argv.slice(2);
// A second rule with the same name would replace the first unseen.
const named = readFileSync(import.meta.filename, "utf8").split("\n  " + fault + ": [").length - 1;
if (named !== 1) throw new Error(named + " rules are called " + fault);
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
// This one is of "ono settle" with onod, so it needs a copy of both.
const isOfOno = model === "settle";
put("Cargo.toml", read("Cargo.toml").replace(/^members = .*$/m, 'members = ["crates/onod"' + (isOfOno ? ', "crates/ono"' : "") + ']\nexclude = ["crates/ono-harnesses"]'));
put("Cargo.lock", read("Cargo.lock"));
const target = files[moduleName];
const tree = dir => readdirSync(dir, { recursive: true, withFileTypes: true })
  .filter(entry => entry.isFile()).map(entry => entry.parentPath + "/" + entry.name);
function copy(path, to = path) {
  let source = read(path);
  if (path === target) {
    if (source.split(before).length !== 2) throw new Error("stale mutation: " + fault);
    source = source.replace(before, () => after);
  }
  put(to, source);
}
const absolute = manifest => manifest.replaceAll('"../ono-', '"' + resolve("crates") + "/ono-");
let manifest = absolute(read("crates/onod/Cargo.toml"))
  .replace('name = "onod"', 'name = "' + pkg + '"');
if (moduleName === "table" || moduleName === "kinds") {
  const table = "crates/ono-harnesses";
  put(table + "/Cargo.toml", absolute(read(table + "/Cargo.toml"))
    .replace('name = "ono-harnesses"', 'name = "table-' + fault + '"') + '\n[lib]\nname = "ono_harnesses"\n');
  tree(table + "/src").forEach(path => copy(path));
  manifest = manifest.replace(/^ono-harnesses = .*$/m,
    'ono-harnesses = { package = "table-' + fault + '", path = "../ono-harnesses" }');
}
put("crates/onod/Cargo.toml", manifest + '\n[lib]\nname = "onod"\n');
tree("crates/onod/src").forEach(path => copy(path));
if (isOfOno) {
  put("crates/ono/Cargo.toml", absolute(read("crates/ono/Cargo.toml"))
    .replace('name = "ono"', 'name = "ono-' + fault + '"')
    .replace(/^onod = .*$/m, 'onod = { package = "' + pkg + '", path = "../onod" }'));
  tree("crates/ono/src").forEach(path => copy(path));
  copy("crates/ono/examples/settle.rs", "crates/ono/examples/" + example + ".rs");
} else copy("crates/onod/examples/" + (["open", "names", "rename", "restart", "background", "resting"].includes(model) ? model : model === "beside_shells" ? "resting" : "drive") + ".rs", "crates/onod/examples/" + example + ".rs");
copy("crates/onod/tests/common/mod.rs");
copy("crates/onod/tests/common/family.rs");
const build = spawnSync("cargo", ["run", "-q", "--offline", "--manifest-path", root + "/Cargo.toml",
  "--target-dir", resolve("target/onod-drive/build"), "-p", isOfOno ? "ono-" + fault : pkg, "--example", example, "--", isOfOno ? "daemon" : model],
  { stdio: "inherit", env: { ...process.env, RUSTFLAGS: "-Awarnings" } });
process.exitCode = build.status ?? 1;
