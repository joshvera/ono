// One entry for each model of specs/wake-batching.spock that is driven, with its constants. room is how many workers fit in a wake.
const all = {
  workers: 2, events: 1, room: 2, named: 0,
  blocks: true, vacancies: false, handovers: true, givingUp: true, splits: false, repeats: false, deletes: false,
};
const threeWorkers = { ...all, workers: 3 };
const repeated = { ...all, workers: 1, events: 4, blocks: false, vacancies: true, givingUp: false, repeats: true };

export const sizes = {
  wake_batching: all,
  no_room_for_all: { ...all, room: 1 },
  three_workers_given_up: { ...threeWorkers, handovers: false },
  three_workers_handed_over: { ...threeWorkers, givingUp: false, vacancies: true },
  news_during_a_wake: { ...all, workers: 1, events: 2 },
  workers_keep_their_order: { ...all, events: 3, room: 1, handovers: false, givingUp: false, splits: true },
  repeated_failures: repeated,
  repeated_failures_given_up: { ...repeated, events: 3, handovers: false, givingUp: true },
  repeated_failures_of_two: { ...repeated, workers: 2, events: 3, handovers: false },
  named_supervisors: { ...all, blocks: false, named: 1 },
  deleted_workers: { ...all, workers: 1, events: 2, handovers: false, deletes: true },
};

const silence = {
  horizon: 4, limit: 2, sets: 0, hasWorker: true, hasSecond: false, hasNamed: false, hasTrouble: true, hasOther: false, givesUp: 0,
  hasActivity: false, tickMinutes: 15,
};

// LONGEST is 3 there, and 3 hours in the code.
const activity = { ...silence, hasActivity: true, tickMinutes: 60 };

/** The same for the driven models of specs/role-timer.spock. */
export const alarms = {
  driven_silence: silence,
  driven_activity: activity,
  written_activity: activity,
  driven_timers: { ...silence, sets: 3, hasWorker: false, hasSecond: true, hasOther: true, givesUp: 1 },
  driven_together: { ...silence, horizon: 2, limit: 1, sets: 1 },
  driven_supervisions: { ...silence, horizon: 3, hasNamed: true, hasTrouble: false },
  delivered_silence: { ...silence, horizon: 3, limit: 1 },
  delivered_timers: { ...silence, sets: 2, hasWorker: false, hasSecond: true, hasOther: true, givesUp: 1 },
  delivered_supervisions: { ...silence, horizon: 2, limit: 1, hasNamed: true, hasTrouble: false },
};

const stuck = { horizon: 4, limit: 2, hasTrouble: true, hasRoles: false, hasOther: false, givesUp: 0 };
const roles = { ...stuck, horizon: 3, limit: 1, hasRoles: true };

/** The same for the driven models of specs/stuck-prompt.spock. */
export const prompts = {
  driven_prompt: stuck,
  driven_roles: roles,
  driven_alarm: { ...stuck, horizon: 3, hasOther: true, givesUp: 1 },
  reported_prompt: stuck,
  reported_to_roles: roles,
};

const waiting = {
  horizon: 4, limit: 2, hasTrouble: true, hasRoles: false, hasDoubt: false, hasNews: false, hasSilence: true, hasSecondTries: true,
};
const waitingRoles = { ...waiting, horizon: 2, limit: 1, hasTrouble: false, hasRoles: true, hasSecondTries: false };
const waitingInDoubt = { ...waiting, horizon: 3, hasTrouble: false, hasDoubt: true, hasNews: true };

/** The same for the driven models of specs/waiting-prompts.spock. */
export const waits = {
  waiting_prompts: waiting,
  // As next_to_a_notice there.
  told_waiting: { ...waiting, isDirect: true },
  told_without_a_silence: { ...waiting, hasSilence: false, isDirect: true },
  told_to_roles: { ...waitingRoles, hasSilence: false, hasSecondTries: true, isDirect: true },
  told_in_doubt: { ...waitingInDoubt, hasNews: false, hasSilence: false, isDirect: true },
  waiting_prompts_and_roles: waitingRoles,
  late_answers_and_roles: { ...waitingRoles, hasSilence: false, hasSecondTries: true },
  waiting_prompts_with_trouble_and_roles: { ...waitingRoles, horizon: 1, hasTrouble: true, hasSilence: false },
  waiting_prompts_in_doubt: waitingInDoubt,
  waiting_prompts_in_doubt_and_trouble: { ...waitingInDoubt, horizon: 2, limit: 1, hasTrouble: true, hasNews: false },
};

/** The same for the driven models of specs/failure-causes.spock. */
export const failures = {
  driven_causes: { turns: 3, handovers: false, times: false },
  driven_handovers: { turns: 3, handovers: true, times: false },
  driven_times: { turns: 3, handovers: false, times: true },
  held_causes: { turns: 3, handovers: false, times: false },
  held_times: { turns: 3, handovers: false, times: true },
};
