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

The two never run jobs at the same time, and callers notice nothing but a longer wait. The scripts for it are in [`switch`](switch). This
assumes that everybody calls a script named `heavy.sh`, and that you are in its folder. `$SWITCH` stands for the folder of the two scripts.

1. **Install `heavy`** and see that `heavy status` works. Every call that waits goes to it at the moment of the switch.
2. **Drain.** New calls now wait, and say so once on stderr. Calls from inside a running job, and `--status`, still go to the older queue. A shell
   reads a script as it goes, so never write into the file: put a new one in its place, all at once.

   ```sh
   ln heavy.sh older-heavy.sh     # a link, not a copy: step 4 asks who has this very file open
   install -m 755 "$SWITCH/drain.sh" new && mv new heavy.sh
   ```

3. **Wait until the older queue looks empty:** `./heavy.sh --status` shows no job, and `pgrep -fl heavy.py` nothing. `heavy.py` stands for the
   program of your older queue. Do not go by `pgrep -fl heavy`: it also shows the calls that wait for the switch, which start with
   `/bin/sh -c : heavy-waits-for-the-switch`, and the shells that made them.
4. **Close it, and only then look for the last time.** However empty it looked, a call from inside a job can still be on its way, or a process that
   a job has left behind can make one. Once it is closed, such calls wait too.

   ```sh
   ln older-heavy.sh closed-heavy.sh
   install -m 755 "$SWITCH/drain.sh" new && mv new older-heavy.sh
   ```

   Now look in this order, because a shell of the first look can be a program by the second:

   ```sh
   lsof closed-heavy.sh             # shells that have started the older script and may not have asked yet
   pgrep -fl heavy.py               # its program: jobs, and those that wait for their turn
   ./older-heavy.sh --status        # what it says itself
   ```

   **If any of them shows something, open it again** and go back to step 3. The calls from inside its jobs go on then:

   ```sh
   mv closed-heavy.sh older-heavy.sh
   ```

5. **Switch,** if the first two printed nothing and the third shows no job. Within two or three seconds, the calls that wait go on in the new queue,
   in any order.

   ```sh
   install -m 755 "$SWITCH/heavy.sh" new && mv new heavy.sh
   ```

   This script also finds `heavy` where cargo installs it, for callers with a short `PATH`.

**To give up during the drain,** open the older queue again if it is closed, and put its script back. The calls that wait go on there. To try again
later, start with the second command of step 2.

```sh
ln older-heavy.sh new && mv new heavy.sh
```

**To go back after the switch,** do the same the other way round. `older-heavy.sh` always has to be the script of the queue that is to end, or calls
from inside its jobs start jobs in the other one. So these take the place of the first command of step 2:

```sh
mv closed-heavy.sh before-heavy.sh
ln heavy.sh new && mv new older-heavy.sh
```

Then go on with step 2. In steps 3 and 4, `heavy` is the program to look for, and step 5 puts the script of before back:

```sh
pgrep -x heavy                   # in place of the pgrep above
mv before-heavy.sh heavy.sh      # to switch
```

What can go wrong while calls wait:

- **One that is interrupted** ends at once or within a second, by the same signal (131 after QUIT). Its command never runs.
- **If `heavy.sh` is missing, empty or not executable,** they go on waiting for a minute, and then end with 86. They take a new script only once it has
  been the same for a second.
- **A job of the older queue that clears its environment** and then calls `heavy.sh` waits for a switch that waits for this job. If one does not
  end, look for a waiting call below it, and end that call.

## Tests

```sh
cargo test -p heavy
node tools/spock/check.mjs specs/heavy-*.spock
node tools/spock/check.mjs --drives-only specs/heavy-*.spock
```

The second one checks the models. The third one replays them against the real code, with a made-up process table, and against copies in which one
rule is broken. For the switch, it runs the scripts and the commands above, so a change to these commands needs one in
`tools/heavy/drive/switch.mjs` too. All limits are a few hundred MB, and "memory is low" is read from a file: no test puts the machine under pressure.
