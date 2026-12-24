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
