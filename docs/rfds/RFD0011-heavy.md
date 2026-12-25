# RFD 0011: `heavy`, one queue for the large jobs of a machine

- Status: Draft. Nothing is built
- Date: 2026-12-25
- Models: [`heavy-queue`](../../specs/heavy-queue.spock) (who may start), [`heavy-guard`](../../specs/heavy-guard.spock) (one job and its guards), [`heavy-switch`](../../specs/heavy-switch.spock) (taking over from an older queue)

## Summary

Several agents on one machine start builds, proofs and model checks at the same time, and together they can use up its memory. `heavy run -- <command>` waits until the memory and cores that the job reserves are free, runs it, and stops it if it uses more than it reserved. It is one Rust program in `tools/heavy`. It needs no daemon, no `ono` and no network.

```text
caller ── heavy (the front) ─┬─ guard     measures the job, stops it, releases the reservation
                             └─ command   and all that it starts
```

**The main decision: a reservation is a record on disk, and only a program that has looked and found nothing left of the job releases it.** A lock that the kernel drops frees the memory on paper while an orphan still uses it. With a record, whatever is killed, the mistake is a reservation that lasts too long, and the next look corrects that.

## 1. Who may start

- **By reservation.** A job reserves 20 GB (12 GB for `cargo build`, `check`, `clippy` and `test --no-run`) and 4 cores, or what `--memory` and `--cores` say. It starts when the sums for memory, cores and jobs stay within the limits. What is free at the moment never lets a job in.
- **In order.** Waiters look twice a second under one file lock, and the first that may start does so in the same step.
- **Passing.** A later job may start before the first one if, whichever running jobs end first, the first never has to wait for it. With at most six running, that is 64 cases to try. If a job never ends, the first and those that would delay it wait for it. `heavy status` shows its age.
- **One that does not look** (killed, or stopped with Ctrl-Z) is passed after 10 seconds. If it comes back, it has its old place.
- **A request larger than the limits** is refused at once.

**Defaults come from the machine,** so nobody has to configure it: half of the memory, three quarters of the cores and 6 jobs. A job gets 5/16 of that memory (3/16 for cargo) and a third of those cores. With 128 GB and 16 cores, that is 64 GB, 12 cores, 20 GB, 12 GB and 4 cores. `~/.config/heavy/settings.json` changes any of them and is read at each look.

## 2. Front and guard

1. The front writes the record and starts the guard. The command starts only once the guard has measured something, so a sandbox that forbids measuring refuses the job.
2. The guard, in a session of its own, looks about 7 times a second.
3. If the guard dies, or has not looked for 2 seconds, the front ends it and starts another. The record says which processes are known. After three guards in a row that ended at once, the front stops the job itself, by the handle that it holds on the command, and returns 86.
4. If the front is gone, it was killed, because it always leaves last. The guard stops the job.
5. If both are gone, or the front has not replaced its guard for 5 seconds, any other `heavy` program stops the job and releases it. Waiters look at all records twice a second, the guards of other jobs once a second, `heavy status` when it is called.

After a reboot, no record counts.

## 3. Which processes belong to a job

Measured on macOS 27.2:

| Way to know | Result |
|---|---|
| Parent process | lost when the parent ends |
| A mark in the environment | **not readable for programs of the system**, `/bin/sh` and `/bin/sleep` among them |
| A file that the job inherits | many programs close it. Unless the file is deleted once it is open, any program that opens it looks like part of the job |
| The kernel's unique ID of a process | stays the same through `exec` |
| The "original parent version" that the kernel keeps | **still names the parent after that has ended**, also in a new session and after `exec` |

So the guard follows descent by unique ID and original parent. The kernel tells it of each fork, and it then looks at that process's children: it saw a middle process that ended at once in 40 of 40 tries, on a Mac with little to do. The environment mark (`HEAVY_JOB`) is only a second net.

It never goes by process ID alone. Right before each signal it checks the unique ID. Nothing compares wall-clock times, which can be set back. And one look that finds nothing proves nothing, because a process can start while the list is read: it takes four in a row.

Memory is the physical footprint. It counts compressed and swapped memory. Unchanged pages of files are left out, pages shared after a fork count once, and shared anonymous memory counts in each process (all measured).

On Linux, the first version reads `/proc` and makes the front the parent of all orphans (`PR_SET_CHILD_SUBREAPER`). A cgroup for each job can follow behind the same interface.

## 4. When a job is stopped

| Reason | How | Exit code |
|---|---|---|
| It uses more than it reserved | at once | 88 |
| The memory of the machine is critically low | one job at a time: the one that uses most, and none that uses under 1 GB. The next follows only if that one is gone and memory is still critically low 5 seconds later | 89 |
| Its front was killed | at once | |
| The command has ended and left something running | after 2 seconds SIGTERM, 3 seconds later SIGKILL | that of the command |

"At once" is SIGSTOP to all, again until no new process turns up, then SIGKILL. The guard writes the reason into the record first, so a guard that dies in between loses neither the reason nor the decision.

"Critically low" is the kernel's own "critical", or less than 8% available. Until it is over, no job starts either.

**What it cannot do:** a program that fills memory as fast as it can takes about 1 GB between two looks. The half of the machine that is not given out is there for that, and for everything that does not go through `heavy`.

## 5. What the caller sees

- Arguments, folder, stdin, stdout, stderr and other open files go to the command untouched. It stays in the caller's process group, so a terminal works as usual.
- INT, TERM, HUP, QUIT, USR1 and USR2 are passed on, except when the terminal has already sent them to both. If the command is stopped or continued, so is the front.
- The exit code is that of the command. If a signal ended it, the front ends by the same signal, or with 128 + n where that would file a crash report against `heavy`.
- Own codes: 86 internal error, 87 refused, 88 over budget, 89 machine low, 126 and 127 as in a shell. `heavy` writes only to stderr: one line if it has to wait, and one if it stops something or lowers a variable.
- `heavy` inside a job runs the command directly, within the outer reservation. It would otherwise wait for itself. It knows by descent, so also if the mark in the environment was cleared. A mark that names no living job, or makes no sense, is ignored.

The job is told what it has. A smaller value of the caller stays, a larger one is lowered:

| Variable | Value | With 20 GB and 4 cores |
|---|---|---|
| `JOBS` | `max(1, min(cores, floor((GB - 2) / 8)))` | 2 |
| `CARGO_BUILD_JOBS`, `LEAN_NUM_THREADS` | the cores, whatever the memory | 4 |
| `SPOCK_MAX_MEMORY` | 80% of the memory | 16G |

`heavy status` lists running and waiting jobs with project, reservation, use, age and command. The project is the name of the Git repository around the folder, found by reading `.git`, also from a worktree. `--json` prints the same for programs and tests.

## 6. Files

`~/.local/state/heavy/`, readable only by its user: a lock, a counter, one record per job and a short log of what was stopped. Records are replaced whole. No guard needs the lock to stop a job that is over its budget.

- The home folder is that of the account, not `$HOME`: a caller with another `$HOME` would get a queue of its own, unseen by the others. `--state` is for tests.
- If the folder cannot be written or a record cannot be read, `heavy` refuses and says why. It never runs a job outside the queue.
- A guard whose record was deleted writes it again.
- **A lost counter reuses no number:** the next one is above the counter and above every record. Each record also has a random part, which the mark carries, so a mark of an earlier life matches nothing.
- **The lock is held only to read and write records,** never while waiting for anything. Ctrl-Z waits until it is released. If a `heavy` was stopped by SIGSTOP while it held the lock, whoever has waited 5 seconds sends it SIGCONT.

## 7. Taking over from an older queue

An older queue may still have jobs that run, and others that wait and will take a free slot at any time. Two kinds are covered.

**Slots** (a job holds a lock file while it runs). The settings list the lock files and the share of the machine that each stands for:

```json
{ "old_slots": [{ "lock": "/path/to/slot-2.lock", "memory_gb": 32, "cores": 6, "jobs": 3 }] }
```

A new job takes a *shared* lock on every listed slot that is free, and its limits are the shares of those it got. New jobs can hold a slot together, and an old one cannot get it (tried with `lockf`). The job inherits these locks, so they outlast its guards. The list can change at any time without risk:

1. Install `heavy`, and list one slot. The other one stays with the old jobs, so that they are not starved.
2. Replace the old script, by rename, with a wrapper: `exec heavy run -- "$@"`. Shells that already run the old one keep it.
3. When no old script runs any more, list both slots. Later, remove the list.

**A queue with records of its own** that counts locked slots. As the two older queues do not know of each other, a new job starts only when it holds all slots and that queue is empty. It locks first and looks second, so one of the two always sees the other. It only asks whether a slot is taken until it could start, because even a short lock can turn away an old job that tries at that moment.

**Known gap:** if `lockf` itself is killed with `kill -9`, its slot looks free although its job runs on. That is so today.

## 8. Code shared with host-watch

`host-watch`, on a branch of its own, already reads all processes and their footprints. The shared part becomes a library, `crates/processes`: list, unique ID, parent and original parent, footprint, the tree below a process, memory pressure, and keeping a program's own memory out of swap. macOS and Linux are one module each.

Neither waits for the other. `host-watch` merges with the code it has. This work brings the library, starting from that code. A small change afterwards moves `host-watch` to it.

## 9. How it is tested

- **Models** (done). Each rule in them can be switched off, and then a model has to fail: 29 such models beside 7 that hold. Two more show known gaps (an orphan that was never seen, and no other `heavy` program that looks), and two that waiting jobs do pass and that old and new jobs do run side by side. They do not cover the lock itself, the counter, signals, exit codes, how descent is read from the kernel, or which job goes first when memory is low.
- **Drive tests** (with the code) replay `heavy-queue` and `heavy-guard` against the real code for admission, records and guards, with a made-up process table in place of the system, and mutants that have to diverge. `heavy-switch` is replayed with real lock files.
- **End to end** (with the code), with the real program, on Linux in CI and on macOS at the head of the pull request: `kill -9` and SIGSTOP of each part and of pairs, orphans in new sessions with an empty environment, guards that fail by themselves, a lost counter, a nested call without its mark, streams, signals, a terminal, twenty jobs at once, and a bystander that opens every file of the state folder and must survive.
- Limits are a few hundred MB, and "the machine is low" is read from a file. No test puts the machine under pressure.

## 10. Changes to the requirements

| Asked | Changed to | Why |
|---|---|---|
| Never admit by what is free | the same, but nothing starts while memory is critically low | a new job would be the next to be stopped |
| First come, first served | among those that still look | one stopped waiter would hold up everybody |
| Stop a job over budget or when the machine is low | also what a command leaves behind | one forgotten background process would keep 20 GB reserved for ever |
| No job runs on without a guard | if front and guard are both killed, until the next `heavy` program looks: about a second if another job runs or waits, otherwise at the next call | macOS has no way to tie a process to another, and a daemon was not wanted |
| As if the caller had run it | the front returns up to 5 seconds late if something was left behind | if it left first, one `kill -9` of the guard would leave the rest unguarded. The model found this |

## 11. Not covered

- An orphan whose parent ended before the guard could see it, if the environment mark cannot be read either (a program of the system, or one that was started with an empty environment). It would run on unreserved.
- A shared server that a job starts (a build cache, a terminal multiplexer) is part of that job. So is all that it later starts for others, and all of it ends with the job. Start it outside.
- Memory that several processes share is counted once for each.
- Jobs of other users, and programs started without `heavy`.
- A lower priority for jobs. It was not asked for, and some sandboxes forbid it.

## 12. Open questions

1. **Stop what a command leaves behind?** Three ways:

   | | For | Against |
   |---|---|---|
   | **Stop it after 5 seconds** (proposed) | the reservation always ends, and nothing runs on unseen | a shared server ends, with all that it has started for others |
   | Keep the reservation until it ends | stops nothing | a few servers fill the queue for ever |
   | Release it when the rest has used under 200 MB for 60 seconds | a small server lives on | nobody watches it any more, however large it grows. A larger one still keeps the reservation. The caller waits a minute, or one `kill -9` leaves the rest unguarded |
2. **Is the older queue with records in use when this is installed?** If not, that half of section 7 is not built.
3. **Who goes first when memory is critically low?** Proposed: the job that uses most, because that frees most. The alternative is the one that uses the largest part of its reservation.
