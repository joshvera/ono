// One broken rule each: [source file, expression that occurs once, replacement].
// Names follow the controls in specs/ where the design model has the same rule.
import { registerHooks } from "node:module";

export const mutations = {
  // mailbox.spock
  settled_when_busy: ["host", 'const pending = busy(draft, key, state === "typing");', "taken(draft, key, null); const pending = undefined;"],
  old_orchestrator_settles: ["wakes", "recipient(draft.next, unit.mail.target) === session && unit.events.every", "unit.events.every"],
  blocked_is_not_reported: ["events", "if (heard) {", 'if (heard && heard.kind !== "blocked") {'],
  blocked_arrives_after_the_outcome: ["events", "if (event.sequence !== expected)", "if (false)"],
  orchestrator_supervises_itself: ["mailbox", "&& recipient(state, target) === source.worker", "&& false"],
  promotion_keeps_own_mail: ["roles", "dropOwnMail(draft);", ""],
  resent_event_is_not_recognized: ["events", "if (draft.next.seenEvents.has(event.id))", "if (false)"],
  closing_mid_turn_is_silent: ["signals", '!event.stranded && event.reason !== "crashed"', 'event.reason !== "crashed"'],
  ended_overtakes_failed: ["events", "if (heard) {", 'if (event.type === "ended") end(draft, worker, event);\n  if (heard) {'],
  coalescing_drops_an_outcome: ["mailbox", 'source.type !== "signal" || source.kind !== "blocked" || source.worker !== worker', 'source.type !== "signal" || source.worker !== worker'],
  vacant_project_drops_signals: ["mailbox", "const { source } = queued;", "const { source } = queued; if (recipient(draft.next, target) === null) return false;"],
  ended_orchestrator_keeps_role: ["roles", "if (project && held)", "if (false)"],
  delete_vacates_the_role: ["agents", "if (isOrchestrator(draft, agentId)) return", "if (false) return"],
  reopening_revives_an_ended_session: ["events", "if (!session.ended) apply", "apply"],
  // delivery.spock
  attempt_id_is_reused: ["mailbox", 'attempt: draft.id("attempt")', "attempt: mail.message"],
  retry_is_a_new_attempt: ["mailbox", "let pending = draft.next.inFlight.find(", "let pending = [].find("],
  settling_frees_the_tab: ["host", "gate(draft, key.session, gateOpen);", "gate(draft, key.session, true);"],
  any_clear_is_sent: ["host", "if (!first) return { code: \"stale_clear\", key: asked };\n  const key: Clear = second ? { ...first, ...second } : first;", "const key = asked;"],
  any_clear_frees_the_tab: ["host", ": clear.attempt === key.attempt && (clear.state === undefined || clear.state === state)", ": true"],
  unconfirmed_is_sent_again: ["mailbox", "draft.next.unresolved = [...draft.next.unresolved, pending];", "place(draft, pending.mail); return;"],
  handover_leaves_unresolved_behind: ["roles", "releaseMisdirected(draft);\n  dropOwnMail(draft);", "dropOwnMail(draft);"],
  settle_is_not_repeated: ["host", "for (const settle of draft.next.pendingSettles)", "for (const settle of [])"],
  read_message_comes_back: ["mailbox", 'action === "read" || !mail', "!mail"],
  late_prompt_is_ignored: ["mailbox", "takenLate(draft, key, turn);\n    return;", "return;"],
  late_prompt_counts_after_a_handover: ["mailbox", "if (!mail || recipient(draft.next, mail.target) !== key.session) return;", "if (!mail) return;"],
  overtaken_attempt_stays_with_a_person: ["mailbox", 'if (asked && !sameKey(asked.key, key)) draft.settle(asked.key, "release");', ""],
  late_prompt_is_not_confirmed: ["mailbox", "  confirm(draft, key);\n  const events", "  if (draft.next.inFlight.some(other => sameKey(other.key, key))) confirm(draft, key);\n  const events"],
  seen_is_not_sent: ["mailbox", "text: mail.text, ...seen", "text: mail.text"],
  closed_gate_is_taken_for_our_text: ["host", "&& !clearing && !isTold", "&& !clearing"],
  failed_clear_goes_on: ["host", "filter(other => !sameClear(other, key));", "filter(() => true);"],
  failed_clear_is_not_shown: ["host", "new Map(draft.next.failedClears).set(key.session, key.attempt)", "draft.next.failedClears"],
  refusal_never_ends: ["host", ": without(draft.next.refusals, id);", ": draft.next.refusals;"],
  // cancel.spock
  unlinked_submission_settles_on_the_next_turn_ended: ["outcomes", "turn !== null && item.turn !== turn", "turn !== null && item.turn !== null && item.turn !== turn"],
  a_replaced_turn_takes_the_new_turns_outcome: ["outcomes", "item.outcome !== null) continue;\n    if (turn !== null && item.turn !== turn) continue;", 'item.outcome !== null && item.outcome !== "unknown") continue;\n    if (turn !== null && item.turn !== turn && item.outcome !== "unknown") continue;'],
  a_link_after_the_end_is_ignored: ["outcomes", "state.endedTurns.get(key.session)?.get(turn) ?? null", "null"],
  cancel_stops_whatever_runs: ["agents", "return stop(draft, submission.key.session, submission.turn);", "return stop(draft, submission.key.session, draft.next.sessions.get(submission.key.session).activeTurn ?? submission.turn);"],
  cancel_without_a_link_guesses: ["agents", 'if (submission.status !== "delivered" || submission.turn === null) return undefined;', 'if (submission.status !== "delivered") return undefined;\n  submission.turn ??= draft.next.sessions.get(agentId).activeTurn;'],
  escape_is_pressed_twice: ["host", "if (old && (old.result === null || !mayStop(old.result))) return;", ""],
  refused_stop_is_final: ["host", 'result === null || result === "blocked" || result === "unavailable"', "result === null"],
  finished_turn_is_stopped: ["events", "draft.next.stops = turnIsOver(draft.next, worker, event.turn, draft.now);", ""],
  attempt_in_progress_is_cancelled: ["agents", "if (!mail || draft.next.inFlight.some(({ key }) => key.message === mail.message))", "if (!mail)"],
  // holds.spock
  reconnect_keeps_old_holds: ["holds", "...state.uncleared.filter(hold => !belongsToHost(hold))", "...state.uncleared"],
  snapshot_replaces_every_host: ["holds", "...state.uncleared.filter(hold => !belongsToHost(hold)),", ""],
  snapshot_claims_another_host: ["holds", "...report.holds.filter(belongsToHost)", "...report.holds"],
  setting_is_not_shown: ["host", "      } else {\n        show(draft,", "      } else {\n        if (input.state !== \"held\") show(draft,"],
  lifting_is_not_shown: ["host", 'if (input.state === "freed") {', 'if (input.state === "freed") {\n        return undefined;'],
  any_clear_lifts_the_hold: ["host", '"hold" in key ? clear.hold === key.hold', '"hold" in key ? true'],
  hold_hides_the_attempt: ["host", '|| (other.state === "held") !== (hold.state === "held")', ""],
  ended_session_keeps_its_hold: ["roles", "draft.next.uncleared = draft.next.uncleared.filter(({ key }) => key.session !== id);", ""],
  // blocks.spock
  blocks_are_replaced_by_worker: ["mailbox", "if (record === undefined || source.record === record)", "if (true)"],
  second_block_waits_beside_the_first: ["events", 'case "blocked":\n      replaceBlocks(draft, worker, event.record);', 'case "blocked":'],
  unblocked_mail_stays: ["events", 'case "unblocked":\n      replaceBlocks(draft, worker, event.record);', 'case "unblocked":'],
  turn_end_leaves_the_main_block: ["events", "replaceBlocks(draft, worker, null);", ""],
  turn_end_clears_every_block: ["events", "blocks: without(session.blocks, null),", "blocks: new Map(),"],
  ended_session_leaves_blocks: ["events", "replaceBlocks(draft, worker, undefined);", ""],
  first_give_up_asks_a_person: ["wakes", "if (mine.some(id => tried.has(id)))", "if (true)"],
  told_again_with_what_is_new: ["wakes", "=> events.some(id => tried.has(id));", "=> false;"],
  released_signals_stay_told: ["wakes", "again: other.again.filter(id => !events.includes(id))", "again: other.again"],
  // specs/wake-batching.spock
  workers_are_told_one_by_one: ["compose", "of entries.slice(0, WORKERS))", "of entries.slice(0, 1))"],
  completions_crowd_out_a_failure: ["compose", ".sort((a, b) => a.rank - b.rank)", ""],
  being_counted_is_being_told: ["compose", "events: shown.flatMap(entry => entry.items.flatMap(({ events }) => events)),", "events: items.flatMap(({ events }) => events),"],
  an_answer_settles_one_worker: ["wakes", "const named = new Set(events);\n  strike", "const named = new Set(events.slice(0, 1));\n  strike"],
  a_retry_has_a_new_text: ["mailbox", "if (!open) return wakes", "return wakes"],
  news_joins_an_open_wake: ["wakes", "if (last.source.lines.some(({ eventId }) => named.has(eventId))) return false;", ""],
  a_given_up_wake_is_forgotten: ["wakes", "else draft.settle(key, \"release\");", "else {\n    draft.settle(key, \"release\");\n    strike(draft, ({ events }) => events.some(id => mine.includes(id)));\n  }"],
  a_lost_hook_wakes_without_end: ["wakes", "if (mine.some(id => tried.has(id)))", "if (false)"],
  a_moved_role_holds_up_the_rest: ["wakes", "recipient(draft.next, unit.mail.target) === session && unit.events.every", "waiting(draft.next, events).every(({ reader }) => reader === session) && unit.events.every"],
  a_wake_is_forgotten_with_its_reader: ["mailbox", "if (pending && isWake(pending)) {", "if (pending && isWake(pending) && isCurrent(draft.next, pending)) {"],
  a_late_wake_is_ignored: ["wakes", "?? state.past.find(isFor(key))?.events;", ";"],
  a_returning_holder_is_told_again: ["wakes", "for (const { session, events } of next.past.filter(({ taken }) => taken)) settle(draft, session, events);", ""],
  a_deleted_worker_has_completed: ["wakes", "if (isMoot(next, unit) || ", "if ("],
  deleting_hides_a_failure: ["wakes", "return plainTurn !== null && (", "return ("],
  a_failed_delete_loses_a_completion: ["wakes", "&& next.sessions.get(unit.worker)?.ended !== null ", ""],
  deleting_empties_an_open_wake: ["wakes", "?.ended !== null && !unit.events.some(id => typed.has(id)));", "?.ended !== null);"],
  every_failure_wakes: ["runs", "(isLate || repeats > 0)", "false"],
  repeats_are_dropped: ["wakes", ": fold(last, source.lines, source.run);", ": fold(last, source.lines, source.run) && last;"],
  a_clean_turn_changes_nothing: ["runs", "if (runs.has(worker)) draft.next.runs = without(runs, worker);", ""],
  a_requested_failure_is_held: ["runs", "last?.outcome === outcome && !mayBePrompted", "last?.outcome === outcome"],
  a_refused_prompt_ends_a_run: ["mailbox", "if (!stillTyping) settleDoubt(draft, key.attempt);", ""],
  a_doubt_that_never_ends: ["runs", "if ([...doubts.values()].some(isOver)) {", "if (false) {"],
  a_window_opens_before_it_is_told: ["runs", "if (!window || !(isLate || repeats > 0)) return false;\n  const { told = UNEXPLAINED } = window;", "if (!(isLate || repeats > 0)) return false;\n  const { told = UNEXPLAINED } = window ?? {};"],
  a_successor_is_not_told: ["runs", "JSON.stringify([reader, worker, run])", "JSON.stringify([worker, run])"],
  a_window_outlasts_its_run: ["runs", "JSON.stringify([reader, worker, run])", "JSON.stringify([reader, worker])"],
  held_failures_wait_for_other_news: ["runs", "if ([...windows.values()].some(({ until }) => until <= draft.now)) {", "if (false) {"],
  // placement.spock
  refiling_moves_the_tab: ["projects", "const watchers =", "draft.session(id, { placement: project?.placement ?? { group: project?.name } });\n    const watchers ="],
  project_default_is_ignored: ["agents", "asked ?? project?.placement ??", "asked ??"],
  project_default_overrides_request: ["agents", "asked ?? project?.placement ??", "project?.placement ?? asked ??"],
  // role-timer.spock
  silence_is_told_again_and_again: ["silence", "if (toldSilence === since || ", "if ("],
  a_busy_worker_counts_as_silent: ["silence", "if (written > lastSign(session.silence)) draft", "if (false) draft"],
  a_loop_is_never_reported: ["silence", "Math.min(lastSign(session.silence) + limit, since + Math.max(limit, LONGEST))", "lastSign(session.silence) + limit"],
  a_late_report_counts_from_its_arrival: ["silence", "draft.now - quietSeconds * 1000", "draft.now"],
  activity_counts_as_an_event: ["silence", "{ ...session.silence, written }", "{ ...session.silence, since: written }"],
  an_offline_worker_counts_as_silent: ["silence", "state.hosts.get(session.host)?.online !== true || ", ""],
  a_reconnect_does_not_wait_for_the_log: ["silence", "notBefore: draft.now + LOG_WAIT", "notBefore: draft.now"],
  a_reconnect_starts_the_clock_anew: ["silence", "{ ...silence, notBefore", "{ since: draft.now, notBefore"],
  a_gap_starts_the_clock_anew: ["events", 'case "resting":', 'case "gap":\n    case "resting":'],
  an_old_silence_stays: ["silence", 'source.kind === "silent" && source.worker === worker', "false"],
  a_silence_that_nobody_got_counts_as_told: ["silence", " || recipient(state, target) === worker) return null", ") return null"],
  a_new_supervisor_is_not_told: ["roles", "...(old?.toldSilence !== undefined && { toldSilence: old.toldSilence })", "toldSilence: draft.next.sessions.get(worker)?.silence?.since"],
  a_failed_delete_hides_the_silence: ["host", "{ archived: false });\n        silence.renew(draft, session);", "{ archived: false });"],
  one_reader_with_two_supervisions: ["silence", "mine.includes(supervision)", "mine[0] === supervision"],
  the_role_counts_as_told_with_its_new_supervision: ["roles", "toldSilence: _told, ...options", "...options"],
  a_dropped_silence_counts_as_told: ["roles", "[id, isUntold ? rest : supervision]", "[id, supervision]"],
  a_dropped_silence_was_only_the_roles: ["roles", "(named !== null && sameTarget(supervision.target, named))", "false"],
  an_open_gate_does_not_end_the_silence: ["host", "if (open) silence.over(draft, session);", ""],
  a_refused_silence_is_sent_again: ["wakes", "next.inFlight.filter(pending => !isWake(pending) || hasLeft(next, pending.mail.source.events))", "next.inFlight"],
  a_refused_timer_is_sent_after_archiving: ["timers", "source.projectId === project) forget(draft, message);", "source.projectId === project) {\n      draft.next.mailbox = draft.next.mailbox.filter(mail => mail.message !== message);\n    }"],
  firing_takes_two_commits: ["timers", "draft.next.timers = without(draft.next.timers, timer.id);", ""],
  any_alarm_fires_every_timer: ["timers", ".filter(({ dueAt }) => dueAt <= draft.now)", ""],
  a_timer_goes_with_its_orchestrator: ["roles", "releaseMisdirected(draft);\n  dropOwnMail(draft);", "releaseMisdirected(draft);\n  dropOwnMail(draft);\n  draft.next.timers = new Map();"],
  a_vacant_role_loses_the_timer: ["timers", "    place(draft, {", '    if (draft.next.projects.get(timer.projectId)?.orchestrator !== "vacant") place(draft, {'],
  cancel_forgets_the_mailbox: ["timers", "else forget(draft, id);", ""],
  cancel_takes_back_what_is_typed: ["timers", 'timer.state !== "unconfirmed" && ', ""],
  setting_again_adds_a_timer: ["timers", "const replaced = withdraw(draft, projectId, name);", "const replaced = false;"],
  an_archived_project_goes_on: ["timers", "new Map([...draft.next.timers].filter(([, { projectId }]) => projectId !== project));", "draft.next.timers;"],
  a_fired_alarm_asks_for_no_other: ["alarm", "const isNews = woken || ", "const isNews = "],
  // stuck-prompt.spock
  a_busy_worker_has_stuck_prompts: ["stuck", "  if (isInTurn(worker)) return null;\n", ""],
  a_turn_hides_an_undecided_prompt: ["stuck", 'if (isUndecided) return "unconfirmed";', 'if (isUndecided && !isInTurn(worker)) return "unconfirmed";'],
  a_stale_turn_hides_a_dead_host: ["stuck", "?.online !== true) return", "?.online !== true && !isInTurn(worker)) return"],
  a_deleted_worker_has_stuck_prompts: ["stuck", "  if (worker.archived) return null;\n", ""],
  a_new_cause_does_not_wait: ["stuck", "notBefore: isNew ? now + WAIT : old?.notBefore ?? now", "notBefore: now"],
  a_reconnect_does_not_wait_for_the_tabs: ["host", "  stuck.reconnect(draft, host.id);\n", ""],
  each_cause_has_a_clock_of_its_own: ["stuck", "(old.cause === null) === (cause === null)", "old.cause === cause"],
  nobody_looks_again: ["stuck", "if (cause === null) return since + LIMIT;", "if (cause === null) return null;"],
  a_look_does_not_count: ["stuck", "{ ...entry, since: draft.now }", "entry"],
  an_alert_that_was_read_stays_due: ["stuck", "told: [...entry.told, cause]", "told: entry.told"],
  one_cause_is_enough: ["stuck", "return told.includes(cause) || ", "return told.length > 0 || "],
  an_old_alert_stays: ["stuck", "return !entry || entry.cause !== source.cause || ", "return !entry || "],
  a_withdrawn_alert_counts_as_told: ["stuck", "told: entry.told.filter(other => other !== cause)", "told: entry.told"],
  a_dropped_alert_counts_as_told: ["roles", "  stuck.untell(draft, project, session);\n", ""],
  a_worker_asks_for_its_own_alert: ["stuck", "\n  && recipient(state, { orchestratorOf: entry.project }) !== entry.worker;", ";"],
  an_archived_project_has_stuck_prompts: ["stuck", "?.archived === false", "?.archived !== undefined"],
  // waiting-prompts.spock
  a_prompt_waits_behind_its_own_turn: ["waiting", " || refused === true);", " || true);"],
  a_refusal_outlasts_the_next_try: ["mailbox", "const { atRestIn: old, refused: _refused, ...rest } = pending;", "const { atRestIn: old, ...rest } = pending;"],
  a_refused_prompt_does_not_wait: ["waiting", " || refused === true);", ");"],
  a_reconnect_does_not_hold_up_a_notice: ["host", "  waiting.reconnect(draft, host.id);\n", ""],
  an_offline_host_counts_as_busy: ["waiting", "\n  && state.hosts.get(worker.host)?.online === true", ""],
  a_notice_comes_again_and_again: ["waiting", "if (reader === session && events.has(event))", "if (false)"],
  each_prompt_has_a_notice_of_its_own: ["waiting", "if (isSayable(worker) && isBehind", "if (mail.createdAt + LIMIT <= now && isSayable(worker) && isBehind"],
  a_silence_does_not_name_them: ["waiting", 'item.kind === "silent" ? next.sessions.get(item.worker) : undefined', "undefined"],
  a_silence_is_followed_by_a_second_notice: ["waiting", "events: [...item.events, ...eventsOf(item.worker)]", "events: item.events"],
  a_young_prompt_is_told_alone: ["waiting", " || !entries.some(({ mail }) => mail.createdAt + LIMIT <= at)", ""],
  a_notice_is_sent_between_two_turns: ["waiting", "if (isSayable(worker) && isBehind(next, worker, mail.message))", "if (isSayable(worker))"],
  a_refused_notice_is_sent_as_it_was: ["mailbox", "  else if (isWake(now) && now.mail.source.waits) wakes.writeAnew(draft, now);\n", ""],
  a_late_answer_does_not_count: ["wakes", "  remember(draft, { ...key, events: mail.source.events, again: before?.again ?? [], taken: before?.taken ?? false });\n", ""],
  a_notice_waits_for_a_signal: ["mailbox", "    ...unread(draft.next).map(({ reader }) => reader),\n", ""],
  nobody_asks_for_an_alarm: ["alarm", "    ...waiting.deadlines(state, now),\n", ""],
  what_is_due_asks_for_an_alarm: ["waiting", "\n  .filter(at => at > now);", ";"],
  a_former_holder_reads_for_the_role: ["waiting", "if (reader === session && events.has(event))", "if (events.has(event))"],
  a_decision_forgets_what_was_told: ["waiting", "const messages = new Set(open(next).map(({ message }) => message));", "const messages = new Set(next.mailbox.map(({ message }) => message));"],
  an_undecided_prompt_is_not_read_of: ["waiting", "promptsIn([...mailbox, ...unresolved.map(({ mail }) => mail)]);", "promptsIn(mailbox);"],
  an_undecided_prompt_waits: ["waiting", "\n  && !isUndecided(state, message)", ""],
  // failure-causes.spock
  a_cause_joins_a_typed_text: ["causes", "  if (namedIn(draft.next).has(eventId)) return [];\n", ""],
  a_told_failure_stays_unexplained: ["causes", "  store(draft, worker, {", "  if (false) store(draft, worker, {"],
  a_second_cause_counts: ["causes", "  forget(draft, worker.id);\n", ""],
  a_cause_goes_to_a_later_failure: ["causes", "if (unexplained?.turn !== event.turn) return;", "if (!unexplained) return;"],
  a_question_outlasts_the_next_turn: ["events", 'if (event.type === "working" || event.type === "turn_ended"', 'if (event.type === "turn_ended"'],
  a_late_cause_is_never_held: ["causes", ", isLate: true }", " }"],
  a_new_cause_is_held: ["runs", "return causes.every(({ type }) => told.includes(type));", "return true;"],
  an_unknown_cause_is_news: ["runs", "return causes.every(", "return causes.length > 0 && causes.every("],
  other_is_told_late: ["signals", 'if (cause.type === "other") return null;', 'if (cause.type === "other") return "with an error";'],
  only_the_last_cause_is_remembered: ["runs", "told: [...new Set([...before, ...kinds])]", "told: kinds"],
  another_time_is_news: ["runs", "causes.every(({ type }) => told.includes(type))", 'causes.every(cause => cause.type !== "usage_limit" && told.includes(cause.type))'],
  the_first_reset_time_stays: ["runs", "if (!known || until(cause) > until(known))", "if (!known)"],
  a_cause_in_the_middle_is_lost: ["wakes", "joined([...source.run.causes ?? [], ...run.causes ?? []])", "run.causes ?? []"],
};

Object.assign(mutations, {
  // drive/restart.spock
  restore_takes_a_held_role: ["restart", " || holderOf(draft.next, project.id) !== null) return undefined;", ") return undefined;"],
  an_open_session_is_restored: ["restart", 'if (!old.ended || old.assignment.role', "if (old.assignment.role"],
  restored_orchestrator_supervises_itself: ["restart", "unsupervise(draft, ({ worker, target }) => worker === successor.id && sameTarget(target, role));", ""],
  a_refused_role_is_told_as_restored: ["restart", 'if (holder === successor) return answer("new", null);', 'return answer("new", null);'],
  an_undecided_prompt_is_overlooked: ["restart", "state.unresolved.some(({ key }) => key.session === id)", "false"],
  restore_forgets_the_role: ["restart", "promote(draft, project.id, successor.id);", ""],
  a_session_without_the_role_is_restartable: ["restart", 'const error = role !== "same" ? "It is not the orchestrator of its project."\n    :', "const error ="],
});

Object.assign(mutations, {
  // drive/resting.spock
  one_that_goes_on_stays_ready: ["events", 'case "continued":\n      draft.session(worker, { ready: false });', 'case "continued":'],
  going_on_starts_no_clock: ["events", 'case "continued":\n      draft.session(worker, { ready: false });\n      silence.begin(draft, worker);', 'case "continued":\n      draft.session(worker, { ready: false });'],
  a_reported_rest_counts_as_work: ["events", 'case "resting":\n      silence.renew(draft, worker);', 'case "resting":\n      if (session.silence !== null || !draft.next.refusals.has(worker)) silence.begin(draft, worker);'],
  a_failed_delete_counts_as_work: ["host", "draft.session(session, { archived: false });\n        silence.renew(draft, session);", "draft.session(session, { archived: false });\n        silence.begin(draft, session);"],
  going_on_is_a_signal: ["signals", '    case "continued":\n', '    case "continued": return { kind: "completed", detail: "stopped" };\n'],
  a_cancel_at_rest_waits_for_an_answer: ["queries", 'isUnanswered && rests(state, stop) ? "unavailable" : ', ""],
  a_late_interrupt_stops_nothing: ["host", "if (turn !== undefined && ", "if (false && "],
  a_late_interrupt_stops_whatever_runs: ["host", 'state === "working" ? pending.atRestIn : undefined', 'state === "working" ? draft.next.sessions.get(key.session)?.activeTurn ?? undefined : undefined'],
  a_late_interrupt_stops_the_last_orchestrator: ["host", " && isCurrent(draft.next, pending);", ";"],
  a_repeated_attempt_forgets_the_rest: ["mailbox", " || old === turn", ""],
  an_interrupt_stops_a_turn_at_rest: ["agents", "session.activeTurn !== null && !session.ready", "session.activeTurn !== null"],
});

Object.assign(mutations, {
  // one-copy.spock
  a_turn_is_sent_twice: ["mailbox", "=> !asked && !(refused", "=> !(refused"],
  only_the_first_copy_is_alone: ["mailbox", 'mail.delivery === "turn" ? { ...rest, asked: true }', 'mail.delivery === "turn" && rest.typingSince === undefined ? { ...rest, asked: true }'],
  busy_typing_is_no_answer: ["mailbox", "refused: _refused, asked: _asked, ...rest } = pending;", "refused: _refused, ...rest } = pending;"],
  a_question_outlasts_the_connection: ["host", "  forgetAsked(draft, host.id);\n", ""],
  only_a_ready_waits_for_the_turn: ["mailbox", "for (const session of held) draft.session", "for (const session of held) if (draft.retries.has(session)) draft.session"],
  only_a_confirmation_waits_for_the_turn: ["mailbox", "for (const session of held) draft.session", "for (const session of held) if (!draft.retries.has(session)) draft.session"],
  a_refused_prompt_is_sent_before_the_answer: ["mailbox", " && !(refused && held.has(key.session))", ""],
  a_confirmation_opens_nothing: ["host", 'gate(draft, input.key.session, input.gateOpen);\n      return undefined;\n    case "turn_linked"', 'return undefined;\n    case "turn_linked"'],
});

Object.assign(mutations, {
  // role-instructions.spock
  a_handover_leaves_the_text: ["roles", 'draft.assign(old.session, assignmentFor(found, "worker"));', 'draft.assign(old.session, { role: "worker" });'],
  a_promotion_brings_no_text: ["roles", 'draft.assign(session, assignmentFor(found, "orchestrator"));', 'draft.assign(session, { role: "orchestrator" });'],
  a_move_brings_no_text: ["projects", 'draft.assign(id, assignmentFor(project, "worker"));', 'draft.assign(id, { ...assignmentFor(project, "worker"), instructions: project?.instructions ?? "" });'],
  a_wake_brings_no_text: ["agents", '{ ...assignmentFor(project, "worker"), revision: 0 }', '{ ...assignmentFor(project, "worker"), instructions: project?.instructions ?? "", revision: 0 }'],
  every_edit_is_told_to_all: ["projects", "if (next.projectName === assignment.projectName && next.instructions === assignment.instructions) continue;", ""],
  an_edit_takes_everybody_for_a_worker: ["projects", "assignmentFor(project, assignment.role)", 'assignmentFor(project, "worker")'],
  everybody_gets_both_texts: ["assignment", '(role === "orchestrator" ? orchestratorInstructions : workerInstructions) ?? ""', '[orchestratorInstructions, workerInstructions].filter(Boolean).join(" ")'],
  a_step_sends_every_assignment: ["draft", 'this.effects.findIndex(sent => sent.type === "assign" && sent.session === id)', "-1"],
  a_moved_orchestrator_keeps_its_role: ["projects", 'draft.assign(id, assignmentFor(project, "worker"));', 'draft.assign(id, assignmentFor(project, vacates && project ? "orchestrator" : "worker"));'],
  a_connection_brings_no_assignment: ["host", 'draft.effects.push({ type: "assign", session: id, assignment });', ""],
});

export function breakRule(name) {
  const mutation = mutations[name];
  if (!mutation) throw new Error(`unknown mutation ${name}`);
  patch(name, mutation);
}

/** The spec's wakes have room for one worker or two, and a mailbox of eight would take too many steps to fill. */
export const limitWorkers = room => patch("room", ["compose", "const WORKERS = 8;", `const WORKERS = ${room};`]);

/** For waiting.mjs: no prompt is stuck, so nothing else speaks of prompts or asks for an alarm. */
export const quietStuck = () => patch("no alerts", ["stuck", "if (since === null) return null;", "return null;"]);

/** Patch the shipped source as it loads. Nothing on disk changes, and a stale mutation is an error. */
export function patch(name, [file, before, after]) {
  registerHooks({
    load(url, context, nextLoad) {
      const loaded = nextLoad(url, context);
      if (!url.endsWith(`/ono-otp/src/${file}.ts`)) return loaded;
      const source = String(loaded.source);
      if (source.split(before).length !== 2) throw new Error(`stale mutation ${name}`);
      return { ...loaded, source: source.replace(before, () => after) };
    },
  });
}
