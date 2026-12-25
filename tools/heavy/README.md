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

The thirds are of the default limits. If you set a lower `memory_gb`, set `job_memory_gb` too.

## Install it

```sh
cargo install --locked --path tools/heavy
```

macOS and Linux. On macOS, `heavy` relies on a call that Apple does not document. It checks the answers before each job, and refuses all jobs with
86 if a new macOS changes them.

## Take over from an older queue

The two never run jobs at the same time. The scripts for it are in [`switch`](switch). This assumes that everybody calls a script named `heavy.sh`:

1. Copy the present `heavy.sh` to `older-heavy.sh` beside it.
2. **Drain.** Put `drain.sh` in the place of `heavy.sh`, by copying it beside and renaming it (`cp drain.sh new && mv new heavy.sh`). A
   shell reads a script as it goes, so never write into the file. New calls are now refused with 87, and running jobs can finish.
3. **Wait until nothing of the older queue runs:** its jobs, those that wait, and every shell that has started the older `heavy.sh` and may not
   have asked yet. `pgrep -fl heavy` shows all of them. Look at least twice, some seconds apart.
4. **Switch.** Put [`heavy.sh`](switch/heavy.sh) there in the same way. It also finds `heavy` where cargo installs it, for callers with a short
   `PATH`.

To go back, do the same the other way round, and wait until `heavy status` is empty.

## Tests

```sh
cargo test -p heavy
node tools/spock/check.mjs specs/heavy-queue.spock specs/heavy-guard.spock
node tools/spock/check.mjs --drives-only specs/heavy-queue.spock specs/heavy-guard.spock
```

The second one checks both models. The third one replays them against the real code, with a made-up process table, and against copies in which one
rule is broken. All limits
are a few hundred MB, and "memory is low" is read from a file: no test puts the machine under pressure.
