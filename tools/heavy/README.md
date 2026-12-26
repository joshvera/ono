# heavy

One queue for the large jobs of a machine: builds, proofs, model checks. A job waits until the memory and cores that it reserves are free, and is
stopped if it uses more than it reserved. It needs no daemon, no `ono` and no network, and serves all projects of a user at once.

```sh
heavy run -- cargo build --release
heavy run --memory 40 --cores 8 -- lake build
heavy status            # what runs and what waits, by project. --json for programs
```

How it works and why is in [RFD 0011](../../docs/rfds/RFD0011-heavy.md).

## What a job sees

- Arguments, stdin, stdout, stderr, signals and the exit code are those of the command.
- It is told what it has: `JOBS`, `CARGO_BUILD_JOBS`, `LEAN_NUM_THREADS` and `SPOCK_MAX_MEMORY`. A smaller value of the caller stays.
- `heavy` inside a job runs the command at once, within what the job has reserved.
- **What the command leaves running is stopped** after 2 seconds with SIGTERM and after 5 with SIGKILL. Start a server that is to stay outside of it.

| Exit code | What |
|---|---|
| 86 | `heavy` itself cannot work, or both of its programs were stopped |
| 87 | Refused: the reservation is larger than the limits, or the call makes no sense |
| 88 | The job used more memory than it reserved |
| 89 | The machine was critically low on memory, and this job used most |
| 126, 127 | The command cannot be run, or was not found |

Whatever is stopped is named on stderr and in `~/.local/state/heavy/log`, which also has the peak use of each job.

## Settings

A job reserves 20 GB (12 GB if it only compiles with cargo) and 4 cores, or what `--memory` and `--cores` say, or else `HEAVY_GB` and
`HEAVY_CPUS`. `~/.config/heavy/settings.json` changes the limits. It is read at each look, so nothing has to be started again:

```json
{ "memory_gb": 64, "cores": 12, "jobs": 6 }
```

| Key | Default | What |
|---|---|---|
| `memory_gb` | half of the machine | What all jobs together may reserve |
| `cores` | three quarters of the machine | The same for cores |
| `jobs` | 6 | How many run at once |
| `job_memory_gb` | 20, at most a third of `memory_gb` | For a job that says nothing |
| `cargo_memory_gb` | 12, at most a third of `memory_gb` | The same for `cargo build`, `check`, `clippy` and `test --no-run` |
| `job_cores` | 4, at most a third of `cores` | For a job that says nothing |
| `warning_percent` | 20 | With less memory available, no job starts |
| `critical_percent` | 8 | With less, jobs are stopped, one at a time |
| `spare_below_gb` | 1 | A job that uses less is not stopped for that |

The limits may be above what the machine has, for jobs that mostly wait. The thirds are of the default limits. If you set a lower `memory_gb`, set `job_memory_gb` too.

## Install it

```sh
cargo install --locked --path tools/heavy
```

macOS and Linux. On macOS, `heavy` relies on a call that Apple does not document. It checks the answers before each job, and refuses all jobs with
86 if a new macOS changes them.

## Take over from an older queue

[`switch/switch.sh`](switch/switch.sh) does it. The two queues never run jobs at the same time, and callers notice nothing but a longer wait. It
assumes that everybody calls a script named `heavy.sh`, and that the older queue is a `heavy.py` beside it. The head of `switch.sh` says what to
change for another one. `FOLDER` stands for the folder of `heavy.sh`, which may have no spaces in its name.

1. **Install `heavy`** and see that `heavy status` works.
2. **Drain.** New calls now wait, and say so once on stderr. Calls from inside a running job, and `--status` alone, still go to the older queue.

   ```sh
   tools/heavy/switch/switch.sh drain FOLDER
   ```

3. **Finish,** once `heavy.sh --status` shows no job. This closes the older queue, so that nothing can come to it any more, and only then looks
   whether anything of it is left. If so, it opens the queue again, says what is left, and ends with 3: try again later. If not, it switches. The
   calls that wait go on in the new queue within two or three seconds, in any order.

   ```sh
   tools/heavy/switch/switch.sh finish FOLDER
   ```

**To give up** before the switch is made. The calls that wait go on in the older queue:

```sh
tools/heavy/switch/switch.sh give-up FOLDER
```

**To go back after the switch,** do steps 2 and 3 again. `switch.sh` sees which queue is in use, and has kept the older script.

What can go wrong:

- **`switch.sh` stops at the first doubt** with 2, for instance if `lsof` does not work or it does not know the script. Nothing is switched then.
- **If `switch.sh` itself is killed,** calls from inside a job can wait too. Remove `FOLDER/heavy-switching` and call it again, to finish or to give up.
- **A call that waits and is interrupted** ends at once or within a second, by the same signal (131 after QUIT). Its command never runs.
- **If `heavy.sh` is missing, empty or not executable,** calls go on waiting for a minute, and then end with 86.
- **Do not write into `heavy.sh` while calls wait.** They take a new script once it has been the same for a second. If somebody writes half of one and
  then pauses for longer, they run that half, which can do nothing and report success. `switch.sh` puts scripts there at once.
- **A job of the older queue that clears its environment** and then calls `heavy.sh` waits for a switch that waits for this job. If one does not
  end, look for a waiting call below it, and end that call. In a list of processes it starts with `/bin/sh -c : heavy-waits-for-the-switch`.
- **Jobs that somebody starts with `heavy` itself,** and not with `heavy.sh`, do not wait. Leave that until after the switch.

## Tests

```sh
cargo test -p heavy
node tools/spock/check.mjs specs/heavy-*.spock
node tools/spock/check.mjs --drives-only specs/heavy-*.spock
```

The second one checks the models. The third one replays them against the real code, with a made-up process table, and against copies in which one
rule is broken. For the switch, it runs the scripts in real shells. All limits are a few hundred MB, and "memory is low" is read from a file: no test puts the machine under pressure.
