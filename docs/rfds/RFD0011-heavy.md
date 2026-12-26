# RFD 0011: `heavy`, one queue for the large jobs of a machine

- Status: Built, not yet installed anywhere. It is in [`tools/heavy`](../../tools/heavy/README.md)
- Date: 2026-12-25
- Models: [`heavy-queue`](../../specs/heavy-queue.spock) (who may start), [`heavy-guard`](../../specs/heavy-guard.spock) (one job and its guards), [`heavy-switch`](../../specs/heavy-switch.spock) (taking over from an older queue)

## Summary

Several agents on one machine start builds, proofs and model checks at the same time, and together they can use up its memory. `heavy run -- <command>` waits until the memory and cores that the job reserves are free, runs it, and stops it if it uses more than it reserved. It is one Rust program in `tools/heavy`. It needs no daemon, no `ono` and no network.

```text
caller ── heavy (the front) ─┬─ guard     measures the job, stops it, releases the reservation
                             └─ command   and all that it starts
```

**The main decision: a reservation is a file on disk, and only a program that has looked and found nothing left of the job releases it.** A lock that the kernel drops frees the memory on paper while an orphan still uses it. With a file, whatever is killed, the mistake is a reservation that lasts too long, and the next look corrects that.

## 1. Who may start

- **By reservation.** A job reserves 20 GB (12 GB for `cargo build`, `check`, `clippy` and `test --no-run`) and 4 cores, or what `--memory` and `--cores` say, or else `HEAVY_GB` and `HEAVY_CPUS`. It starts when the sums for memory, cores and jobs stay within the limits. What is free at the moment never lets a job in.
- **In order.** Waiters look twice a second under one lock, and the first that may start does so in the same step.
- **Passing.** A later job may start before the first one if, whichever running jobs end first, the first never has to wait for it. With six running, that is 64 cases to try. Above 12 running, nobody passes.
- **One that does not look** (killed, or stopped with Ctrl-Z) is passed after 10 seconds. If it comes back, it has its old place.
- **A request larger than the limits** is refused at once, with 87. So is one that waits when somebody lowers the limits below it.
- **Short memory.** No job starts while the kernel reports "warning" or less than 20% available. That is well before the point at which jobs are stopped (section 4), or a new job would be the next to be stopped.

**Passing can leave room unused.** Say 56 of 64 GB are reserved, the first job wants 10 GB, and one of 8 GB waits behind it. If 20, 20 and 16 GB run, the small one passes: whichever ends, the first still fits. If 20, 20, 8 and 8 GB run, it does not: when an 8 GB job ends, the first could start, unless the small one has taken that room. A looser rule lets small jobs hold up a large one for ever (the model shows it). The better remedy is a reservation that fits: some jobs reserve 20 GB and use less than 2. So the log keeps the peak use of each job. If a job used less than half of its reservation while others waited, `heavy` says so in one line when it ends.

**Defaults come from the machine:** half of its memory, three quarters of its cores and 6 jobs. A job gets the numbers above, but at most a third of the limits. All are rounded down, and none is below 1. `~/.config/heavy/settings.json` changes any of them and is read at each look. If it makes no sense, `heavy` refuses to start jobs and says why. Guards then keep the last settings that did.

## 2. Front and guard

1. The front writes its file and starts the guard. The guard checks that it can read what it needs from this kernel (section 3) and that it can measure. If not, the job is refused with 86.
2. The front starts the command halted. The guard notes it, and only then does the command run. If no guard can work before that, the command never runs, and the job is refused with 86. A signal that arrives before the command runs is kept for it, also Ctrl-C.
3. The guard, in a session of its own, looks about 7 times a second.
4. If the guard dies, or has not looked for 2 seconds, the front kills it, waits until it is gone, and starts another.
5. After three guards in a row that ended at once, the front stops the job itself: the command, then every process that the files name. It then looks for more. **Only if that look works and finds nothing does it release the reservation.** Otherwise the files stay, and the next `heavy` that can look finishes the work. The caller gets 86 either way.
6. If the front is gone, it was killed or could not finish, because it always leaves last. The guard stops the job.
7. If both are gone, or a halted front has not replaced its dead guard for 5 seconds, a waiter or the guard of another job ends what is left of them, stops the job and releases it. Waiters and guards look at all files twice a second. While its guard lives, a halted front is left alone: Ctrl-Z halts both the command and the front.

**No program compares its clock with that of another.** Each file has a count that grows with each look of its writer. A writer is late when somebody has seen the same count for the whole time, on a clock of their own, while looking at least once a second. If the machine slept or the reader itself was held up, the reader starts over. So nobody's job is stopped because a laptop was closed. The other waits before something is stopped count a gap between two looks as one second at most, so sleep does not use them up either.

**A count that stands still says nothing while its reader cannot write.** Then the writer of the count cannot write either: the disk is full, for instance. So a front looks whether it can write before it takes its guard for stuck, and guards start over with the others (section 6).

After a reboot, no file counts. The files name the boot by the ID that the kernel gives it (`kern.bootsessionuuid`, on Linux `boot_id`), not by its time, which can shift.

## 3. Which processes belong to a job

Measured on macOS 27.2:

| Way to know | Result |
|---|---|
| Parent process | lost when the parent ends |
| A mark in the environment | not readable for programs of the system, `/bin/sh` and `/bin/sleep` among them |
| A file that the job inherits | kept through `exec` and new sessions, but some programs close it |
| The kernel's unique ID of a process | stays the same through `exec` |
| The unique ID of its parent | becomes 1 if the parent ends and the process then calls `exec` |
| The kernel's *version* of a process | **changes with each `exec`.** `/bin/sh` alone has two before it runs anything |
| The version of its original parent | stays, also after the parent has ended, in a new session and after `exec` |

A process belongs to the job if any of these holds:

1. **Who started it.** Its parent has a known unique ID, or its original parent had a known version. The guard keeps every version that it has seen of each process, in its file. The kernel reports each fork and `exec` to a thread of the guard that does nothing else. That thread asks first who the parent is and then who its children are, because the parent can end in between and only its version explains them. The kernel is silent about what a process had started before anybody asked it to report, so the guard also asks for that once. The answers come in any order, and the guard goes through them until none explains another. The thread runs before ordinary programs. Without that, on a busy machine, 12 of 1500 processes that hide in the worst way were missed, and with it none of 1500.
2. **The inherited file.** It is deleted as soon as it is open. A program that opens every new file, as some indexers do, can still be faster, and would then be stopped with the job. So the front looks who has it open, and takes another file until nobody else does.
3. **The mark in the environment,** `HEAVY_JOB`, with a random part.

Neither of the first two is enough. The case that decides is a process that starts another and ends at once:

| The new process keeps the file | The thread | Found by who started it | Found by the file |
|---|---|---|---|
| yes | only waits for the kernel | 200 of 200 | 200 of 200 |
| yes | comes 1.5 ms late | **0 of 100** | 100 of 100 |

What is left is a process that closed the file, hides its environment, and whose parent came and went while no guard looked (section 10).

**This needs a call that Apple does not document** (`proc_pidinfo` with flavor 17). Each guard first compares its answers for itself and for a child with what it knows, and sends that child a SIGKILL with a wrong version, which must not arrive, and one with the right version, which must. If a new macOS changes them, `heavy` refuses all jobs with 86 rather than stop the wrong program.

**Signals never go by process ID alone.** On macOS they go through `proc_signal_with_audittoken`, which is in the public headers and checks ID and version in one step. If the version has changed, the guard compares the unique ID and tries again. On Linux, a `pidfd` does the same. This holds for guards and fronts as well as for the job, so the files name both parts of each.

One look that finds nothing proves nothing, because a process can start while the list is read: it takes four in a row.

Memory is the physical footprint. It counts compressed and swapped memory. Unchanged pages of files are left out, pages shared after a fork count once, and shared anonymous memory counts in each process (all measured).

On Linux, the first version reads `/proc` and makes the front the parent of all orphans (`PR_SET_CHILD_SUBREAPER`). It cannot tell those from children that it had before, so it refuses with 86 if it has any (a shell that has started something in the background and then calls `exec heavy`). A cgroup for each job can follow behind the same interface.

## 4. When a job is stopped

| Reason | How | Exit code |
|---|---|---|
| It uses more than it reserved | at once | 88 |
| The memory of the machine is critically low | one job at a time, at once | 89 |
| Its front was killed | at once | |
| The command has ended and left something running | after 2 seconds SIGTERM, 3 seconds later SIGKILL | that of the command |

"At once" is SIGSTOP to all, again until no new process turns up, then SIGKILL. The guard writes the reason first, so a guard that dies in between loses neither the reason nor the decision.

**Whatever is stopped is named,** on stderr and in the log: name, process ID and memory of each process, and why. So somebody whose background step has vanished can find out.

**Critically low** is the kernel's own "critical", or less than 8% available. The job that uses most goes first, because that frees most. On a tie, it is the one that uses the larger part of its reservation, then the younger one. A job that uses under 1 GB is left alone. Each guard decides this for its own job, under a lock that only guards take. A job whose guard is late does not count: its number is old, and its front replaces the guard within 2 seconds. Until the new guard is late too, the job counts with what the last one saw. If memory is still critically low, the next one goes 2 seconds after the first is gone, or 5 seconds after it was killed if it has not died by then. A job can be stopped and gone between two looks of the others, so the 2 seconds count from the end of any job, and a guard that has just begun to look waits for them too.

**What it cannot do:** a program that fills memory as fast as it can takes about 1 GB between two looks. The half of the machine that is not given out is there for that, and for everything that does not go through `heavy`.

## 5. What the caller sees

- Arguments, folder, stdin, stdout, stderr and other open files go to the command untouched. It gets one more open file, with a high number (section 3). It stays in the caller's process group, so a terminal works as usual.
- INT, TERM, HUP, QUIT, USR1 and USR2 are passed on, except when the terminal has already sent them to both. macOS names the program that shows the terminal as the sender. So an INT or QUIT from another session counts as the terminal's while `heavy` is in its foreground, and one that somebody sends to `heavy` alone from there is not passed on. If the command is stopped by the terminal, so is the front, and `fg` continues both.
- The exit code is that of the command. If a signal ended it, the front ends by the same signal, or with 128 + n where that would file a crash report against `heavy`.
- Own codes: 86 internal error, 87 refused, 88 over budget, 89 machine low, 126 and 127 as in a shell. `heavy` writes only to stderr: when it has to wait, stops something, lowers a variable, or could have done with half.
- `heavy` inside a job runs the command directly, within the outer reservation. It would otherwise wait for itself. It knows by section 3, so also if the mark in the environment was cleared. It first waits until it has seen the outer guard look. If that does not happen within 5 seconds, or the outer job is being stopped or its command has ended, it returns 86. A mark that names no living job is ignored.

The job is told what it has. A smaller value of the caller stays, a larger one is lowered:

| Variable | Value | With 20 GB and 4 cores |
|---|---|---|
| `JOBS` | `max(1, min(cores, floor((GB - 2) / 8)))` | 2 |
| `CARGO_BUILD_JOBS`, `LEAN_NUM_THREADS` | the cores, whatever the memory | 4 |
| `SPOCK_MAX_MEMORY` | 80% of the memory | 16G |

`heavy status` lists running and waiting jobs with project, reservation, use, age and command, says why the first one waits, and marks jobs that nobody guards. It changes nothing, and needs no right to write. The project is the name of the Git repository around the folder, found by reading one small file, also from a worktree. `--json` prints the same for programs and tests.

## 6. Files

`~/.local/state/heavy/`, readable only by its user: two locks, a counter, the files of each job and a log.

**Each file has one writer,** which replaces it whole:

- The file of the front: what the job reserves, whether it waits or runs, and who front and guard are. **The job counts for as long as this file is there and no guard has written "released".**
- One file for each guard that the job has had: its count of looks, the use, the processes it has seen, why the job is stopped, and "released". Readers take all of them together.

A guard that was replaced can still finish a write. That does no harm: it touches no other file, and what it says stays true (it saw this process, it found nothing left). A guard file without a front file counts for nothing.

- **Who deletes them:** the front, once it has read the reason. If the front is gone, a waiter that holds the lock, or whoever has stopped the job in its place. Only then is nothing left that could write them.
- **If the front's file is gone,** because somebody deleted it, the guard stops the job. It never writes it again: no job runs without a reservation.
- **The home folder** is that of the account, not `$HOME`: a caller with another `$HOME` would get a queue of its own, unseen by the others. `--state` is for tests.
- **If the folder cannot be written** or a file cannot be read, `heavy` refuses and says why. It never runs a job outside the queue. Jobs that run already go on, and their guards still watch and stop them. Only if a guard ends during that time, the front cannot start another. After 5 seconds it stops the job, with 86.
- **A lost counter reuses no number:** the next one is above the counter and above every file. Each job also has a random part, which the marks carry.
- **The locks** are `fcntl` locks on two files: `queue.lock` for who starts and what is deleted, `low.lock` for which job is stopped when memory is low. A program opens each only once, because closing any other handle on the same file would drop the lock. Such a lock ends with its holder, is not passed on to the command, and the kernel says who holds it (with `flock`, it does not). They are held only to read and write files, never while waiting for anything, and Ctrl-Z waits until they are released. No guard needs one to stop a job that is over its budget.

## 7. Taking over from an older queue

**The two never run jobs at the same time, and `heavy` knows nothing of the older one.** The switch is made once, in the script that everybody calls. A person makes it with [`switch.sh`](../../tools/heavy/switch/switch.sh), in two steps that both replace that script by rename. How to use it is in the [README](../../tools/heavy/README.md#take-over-from-an-older-queue).

1. **Drain.** The script passes a call from inside an old job (it has the old mark) on to the old queue, so that this job can finish, and `--status` too, if it stands alone. **Every other call waits,** and says so once.
2. **Close the old queue, and only then look.** To close it, the drain also takes the place of the old script that it passes calls on to. From then on, nothing passes: a call from inside an old job waits too, and so does `--status`. Then come three looks, in this order, because what one of them misses can only have become something that a later one sees:
   - who has the old script open: shells that have not asked yet;
   - which programs of the old queue run: jobs, those that wait for their turn, guards, and those that have just begun and that the queue does not know yet;
   - what the old queue says itself: it alone knows of a job whose program and guard were killed.

   If anything is left, the queue is opened again, because an old job can be waiting for its own call, and the person tries again later.
3. **Switch.** The script passes everything on:

```sh
case "${1-}" in --status) shift; exec "$heavy_program" status "$@" ;; esac
exec "$heavy_program" run -- "$@"
```

It looks for `heavy` on the `PATH` and then where cargo installs it, in the home folder of the account. Agents and timers often have a short `PATH`. If it is nowhere, the script returns 86 and runs nothing. The `PATH` of the job stays as it was.

Callers notice nothing: `HEAVY_GB`, `HEAVY_CPUS`, `--status` and exit code 88 mean what they did.

**To look is not enough, however often.** The first version of these steps only looked. The model shows a job that has called the script again and ends without waiting for that call. The call is then in the drain: it has no old script open and is no program of the old queue yet, so every look finds nothing, and after the switch it starts an old job beside the new ones. A process that an old job has left behind can do the same at any time. Once the queue is closed, nothing new can come, so what the looks do not find is not there.

**Nothing may pass a closed queue, not even a question.** The second version still answered `--status`, and passed on whatever came after it. An old queue can take `--status --json` for a command, and would have started it as a job after the last look.

**Why a script does it.** The first two versions were commands to type. They were wrong in ways that only show in use: a comment behind a command is an argument in the usual shell of a Mac, `lsof` prints warnings when it finds nothing, and files that one round had left were in the way of the next. `switch.sh` does one step per call, never two at once in the same folder, and stops with 2 if anything is not as it expects. It holds the old script open while it calls `lsof`, so that an `lsof` that sees nothing is found out. It looks for programs by how they were started and not only by name, or an agent whose task mentions the old queue would hold up the switch. If it is interrupted while the queue is closed, it opens it again. If it is killed, the next call goes on from there.

**A call that waits has asked neither queue.** Once a second, it reads the script that everybody calls, and one that may pass also that of the old queue. When that is no longer the drain, it calls it, with the same process, arguments and streams, as if the caller had only now begun. So it adds no way for both queues to run jobs: whoever makes the switch has closed the old one and seen it empty, and after a switch back or a drain that is given up, it goes to the queue that is in use then.

- **It must not look like a job of the old queue,** or step 2 never ends. The old script and the drain have the same name, and the shell of the caller has that name in its arguments too. So step 2 does not go by the name of the script: it asks who has the *file* of the old script open, which stays the same file under other names, and which programs an interpreter runs from the old one. In a list of processes, a call that waits starts with `/bin/sh -c : heavy-waits-for-the-switch`.
- **It does not depend on the file that it was started from.** A shell reads a script as it goes, so the waiting is a text of its own.
- **It takes only a script that looks whole:** not empty, executable, and the same in two looks, a second apart. Another copy of the drain is no switch. If there is none for a minute, it ends with 86. This is no proof: if somebody writes half a script and pauses for longer than a second, waiters run that half, and it can report success. `switch.sh` puts scripts there at once.
- **If it is interrupted,** it ends by that signal, and nothing has to be cleaned up. A shell drops an INT that is sent to it alone while it waits for `sleep`, and every QUIT, so it catches both. After QUIT it ends with 131, without a crash report.
- **Their order is lost.** All go on within two or three seconds of the switch.
- **An old job that clears its environment** and calls the script again waits for a switch that waits for this job. Somebody has to end that call. Before, it was refused.

To go back, do the same again: `switch.sh` sees which queue is in use. The script that the drain passes calls on to always has to be that of the queue that is to end.

## 8. Code shared with host-watch

`host-watch` reads all processes and their footprints too. What both need is a small library, `crates/processes`: the list of processes, their parents and footprints, memory pressure, and keeping a program's own memory out of swap. Unique IDs, versions, fork events and signals stay in `heavy`, which alone needs them. macOS and Linux are one module each.

## 9. How it is tested

**Models.** Each rule in them can be switched off, and then a model has to fail: 30 such models beside 21 that hold. Two more show known gaps (a process that nobody saw start, and no other `heavy` that looks), and one shows that waiting jobs do pass.

**Drive tests** replay the first two models against the real code for admission, files and guards, with a made-up process table in place of the system. Each of 40 mutants, copies of the code with one rule broken, has to diverge.

A drive finds only what its made-up system can do, and an earlier one was kinder than a kernel. Now it tells of forks in any order, late, and only below processes that the present guard follows. Parents end before a list shows them, process IDs are used again, and another job in the folder has lost its front. The folder cannot be written for a while, and the machine sleeps. The guards that choose who goes when memory is low are the real ones, and those that should not go decide first.

Building them changed the guard's model in four places: the command is there, halted, before it runs; a front whose guards all fail refuses a job that has not begun; a guard decides about a budget only by what it has noted; and a process ID can be used again at any time. The review of the code added a fifth: the state folder can become impossible to write, for a while or for good, and what a front and the guards do then (section 6).

**The switch** has a model of its own. 13 models in which one rule is switched off have to fail. Two show that calls do get to the other queue and back, and two show known gaps (a job that clears its environment, and somebody who pauses while writing the script). Its drive runs the real scripts in real shells, with the real `lsof` and `pgrep`, and holds each shell, each program and `switch.sh` at the points that the model names. It also stops and kills `switch.sh` there. 19 mutants of the scripts have to diverge. Both queues are played by small programs. They take `--status` for a question only if it stands alone, run a call from inside a job only while the command of that job runs, refuse it while a guard looks after what is left, and take it for a new job after that.

**End to end,** with the real program, on Linux in CI and on macOS at the head of the pull request. The models do not cover these:

| Area | Tests |
|---|---|
| Who belongs to a job | a parent that ends at once, with and without the inherited file; what a process had started before the guard followed it; several `exec` in a row before a fork; orphans in new sessions with an empty environment; a bystander that opens every file of the state folder and must survive |
| Kernel answers | the check of itself; a signal to a process that has called `exec` or has ended, and to a later one with the same process ID. That a failed check refuses the job is not tested: it takes a macOS that answers differently |
| Failures | `kill -9` and SIGSTOP of each part and of pairs; guards that fail at once; deleted files, also under a halted guard; a state folder that cannot be written, from the start or for a while, and a guard that dies meanwhile; a lost counter |
| Clocks | a pause of all programs that is longer than the limits stops nothing; files of another boot. A Mac that really sleeps is not tested |
| Lock | a holder that is killed, and one that is halted: waiters name it |
| Low memory | who goes first, ties, the 1 GB floor, a late guard, one that does not die; no start at "warning" |
| Settings | limits lowered below a waiter, more than 12 jobs, one core, a damaged file |
| Caller | streams, signals, a terminal, Ctrl-C also before the command runs, Ctrl-Z and `fg`, exit codes, `HEAVY_GB` and `HEAVY_CPUS`, twenty jobs at once |
| Inside a job | without its mark, under a dead guard, after the command has ended |
| What is stopped | its name and process ID are on stderr and in the log |
| Switch-over | `switch.sh` against a stand-in for the older queue and the real `heavy`: a running job that calls the script again and one that waits for its turn; a shell that has not asked yet, what a job has left behind, and a job whose program was killed; an agent that only mentions the older queue; calls from inside a job, and questions, while the older queue is closed; there and back twice, each time given up once; `switch.sh` stopped, killed and called twice at once, and each of its doubts; the commands of the README, pasted into an interactive shell; waiters that are interrupted; a script that is missing, empty, half written, not executable or the drain again; a caller with a short `PATH`; a folder with the name of `heavy` |

Limits are a few hundred MB, and "memory is low" is read from a file. No test puts the machine under pressure.

## 10. Not covered

- **A process that nobody saw start:** its parent came and went while no guard looked, it has closed the inherited file, and its environment is empty or hidden. It would run on unreserved, and it can keep the output of the job open, so that the caller goes on waiting. macOS has one mark that nothing loses, the "responsible process", but setting it makes macOS ask for permissions in the name of the command and not of the terminal, and it ends with the first process.
- **If front and guard are both killed** and no other `heavy` runs, the job runs on until the next one is called. Its reservation stays.
- **A `heavy` that is halted with SIGSTOP** in the moment in which it holds the lock holds up all waiters. After 5 seconds, they say which process it is. Nothing wakes it by itself. Guards go on.
- **A guard that is halted while the state folder cannot be written.** Nobody can tell it from one that works, so the job goes on unmeasured until the folder can be written again.
- A shared server that a job starts (a build cache, a terminal multiplexer) is part of that job. So is all that it later starts for others, and all of it ends with the job. Start it outside.
- Memory that several processes share is counted once for each.
- Jobs of other users, and programs started without `heavy`.
- A lower priority for jobs. It was not asked for, and some sandboxes forbid it.

## 11. Changes to the requirements

| Asked | Changed to | Why |
|---|---|---|
| Never admit by what is free | the same, but nothing starts while memory is short | a new job would be the next to be stopped |
| First come, first served | among those that still look | one stopped waiter would hold up everybody |
| Stop a job over budget or when the machine is low | also what a command leaves behind | one forgotten background process would keep 20 GB reserved for ever |
| No job runs on without a guard | if front and guard are both killed, until another `heavy` looks | macOS has no way to tie a process to another, and a daemon was not wanted |
| As if the caller had run it | the front returns up to 5 seconds late if something was left behind, and the command inherits one more open file | if the front left first, one `kill -9` of the guard would leave the rest unguarded. Without the file, a guard that is 1.5 ms late misses processes |
| Old and new jobs together stay within the limits | they never run together | far simpler, and the older queue can be drained |

## 12. Decided

1. **What a command leaves behind is stopped after 5 seconds.** To keep the reservation until it ends would let one small helper hold 20 GB for ever. To release it when the rest is small would leave a server that nobody watches, however large it grows.
2. **When memory is critically low, the job that uses most goes first.** To take the one that uses the largest part of its reservation could stop a job of 2 GB while one of 30 GB runs on.
3. **There is no shared operation with an older queue.** An earlier draft shared its locks. That needed a model of its own and failed if a job closed the files it had inherited.
