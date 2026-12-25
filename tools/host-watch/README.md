# host-watch

Records what uses the memory and the disk of this Mac, checks that Rex and `ono-sendai` are usable, and prompts one orchestrator when a
problem begins, gets worse or ends. **It stops and limits nothing.**

It is one small Rust program, and works like [pr-watch](../pr-watch/README.md): it looks the orchestrator up and prompts it through the
public MCP endpoint of `ono-worker`. `ono-sendai` itself knows nothing about it.

## Set it up

Write `~/.config/host-watch/config.json`:

```json
{
  "workerUrl": "https://ono-worker.example.workers.dev",
  "projectId": "<from projects_list>",
  "rex": "/path/to/rex",
  "projectRoots": ["~/code"]
}
```

| Key | Default | What |
|---|---|---|
| `workerUrl` | | `https`, or `http` on this machine |
| `projectId` | | Whose orchestrator to tell |
| `mcpTokenFile` | `~/.config/ono/tokens.json` | A JSON file with the token under `mcp`. It is read again for each request |
| `rex` | `rex` | What `command -v rex` prints. `launchd` has a short `PATH` |
| `projectRoots` | none | Folders whose subfolders are projects. A program outside of them has the project `unknown` in a notice |
| `tell` | `["disk-low", "disk-urgent"]` | The [rules](#the-rules) that are not silent. It replaces the default |

Then try it, from the root of this repository. The second one sends and shows nothing, and keeps its files apart from those of the real one:

```sh
cargo build --release --locked -p host-watch
target/release/host-watch --no-delivery --state-dir /tmp/host-watch-try    # until Ctrl-C
```

## The rules

| Rule | Begins | Ends | Read every |
|---|---|---|---|
| `disk-low` | under 60 GiB free | over 90 GiB | 10 s |
| `disk-urgent` | under 20 GiB free | over 40 GiB | 10 s |
| `swap-fast` | 8 GiB more swap within 30 s | under 0.5 GiB of change in 5 minutes | 1 s |
| `swap-high` | over 32 GiB of swap | under 16 GiB | 1 s |
| `pressure` | macOS calls the memory pressure critical for 5 s | normal for 5 minutes | 1 s |
| `rex` | 2 failed checks in a row | 2 good ones | 60 s |
| `ono` | 3 failed checks in a row | 2 good ones | 60 s |

**All but the disk rules are silent at first.** The record then says what it would have told, as `would-tell`. Once a week of that looks right,
name them in `tell`:

```json
"tell": ["disk-low", "disk-urgent", "swap-fast", "swap-high", "pressure", "rex", "ono"]
```

A rule that is turned on while its problem lasts tells it then.

A notice is one line:

> host-watch: disk space is low, 58.0 GiB free (told under 60.0 GiB). Notice from host-watch. Look at the live state before acting.

For memory it also names the program that grew the most in the last minute, and the largest one, each with its size, PID and project.
**A program can choose its own name, and an orchestrator reads a prompt as your words.** So a name with anything unusual in it, or with more than
a few words, is shown as `odd-name`. Arguments are never read.

If ono or Rex is broken, or it is urgent, or three tries in a row to deliver the news have failed, macOS shows a notification as well. A silent rule shows none, so with the
default `tell` nobody hears of a broken Rex or ono. `--no-delivery` makes all rules silent.

## Delivery

- Each beginning and each end is told once. Its request ID, such as `host-watch:disk-low:1700000000:began`, is saved before it is sent, and a second try
  has the same one, which `ono-worker` does not deliver twice.
- At most 6 prompts an hour. A try without an answer counts, because it may have arrived.
- While the role is vacant, ono is out of reach or the hour is full, the news waits, also across restarts. It is then told **as it is by then**: a
  problem that is over is told as one that was, and several of one rule become one notice.
- After a restart nothing is told about a rule until it is known again how things are: for the disk that takes one reading, for Rex and ono two checks. If
  `swap-fast` or `pressure` was open, it takes up to 5 minutes, unless it begins anew.
- **One case can repeat a notice**: the disk is too full to save the state, and host-watch crashes right after it has sent.
- As with pr-watch, the old orchestrator is told if the role changes hands between lookup and prompt.

## The record

Everything is in `~/.local/state/host-watch`:

| File | What |
|---|---|
| `record.jsonl`, `record.1.jsonl` | The record, and the older part of it. 16 MB each at most |
| `state.json` | What is open, and what was told |
| `heartbeat` | Touched about every 10 seconds. [pr-watch](../pr-watch/README.md#host-watch) tells when it gets old |
| `lock` | Keeps a second host-watch out |

There is a line every 10 seconds, with the five largest programs, their parents and their folders. When a memory rule begins, silent or not, the last minute
is added in steps of 2 seconds, and the next 30 minutes are recorded like that. Lines of that minute come after newer ones, so sort them.
While the disk is full, up to 1 MiB of lines waits in memory.

```sh
cd ~/.local/state/host-watch

# What happened, and what was told or would have been
cat record.1.jsonl record.jsonl | jq -cR 'fromjson? | select(.event)'

# Memory, swap and the largest program over time
cat record.1.jsonl record.jsonl | jq -nrR '[inputs | fromjson? | select(.programs)] | sort_by(.at)[]
  | [(.at | todate), .usedGib, .swapGib, .programs.largest[0].name, .programs.largest[0].gib] | @tsv'
```

- Folders of your projects are in it, so do not post it anywhere.
- **Programs of other users, such as the system's own, cannot be read.** Each line has their number as `unreadable`, and `otherGib` is the used memory that no
  readable program accounts for.
- A size is the footprint that Activity Monitor shows. Swapped and compressed memory is in it.

## At every login

```sh
cargo install --locked --path tools/host-watch --root ~/.local    # ~/.local/bin/host-watch
```

Save this as `~/Library/LaunchAgents/dev.ono-sendai.host-watch.plist`, with your own paths. `launchd` expands neither `~` nor variables.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.ono-sendai.host-watch</string>
  <key>ProgramArguments</key>
  <array><string>/Users/you/.local/bin/host-watch</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardErrorPath</key><string>/Users/you/.config/host-watch/host-watch.log</string>
</dict>
</plist>
```

`Interactive` keeps macOS from slowing it down when the machine is busy, which is when it is needed.

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.ono-sendai.host-watch.plist
launchctl print gui/$(id -u)/dev.ono-sendai.host-watch | grep -E 'state|pid'    # does it run?
launchctl kickstart -k gui/$(id -u)/dev.ono-sendai.host-watch                   # after a change of the configuration or the program
```

Then add `hostWatch` to [the configuration of pr-watch](../pr-watch/README.md#host-watch), so that somebody is told when host-watch stops.

To remove it, first take `hostWatch` out of pr-watch's configuration and restart pr-watch, or it tells that host-watch is silent. Then:

```sh
launchctl bootout gui/$(id -u)/dev.ono-sendai.host-watch
rm ~/Library/LaunchAgents/dev.ono-sendai.host-watch.plist ~/.local/bin/host-watch
```

The configuration and the record stay until you delete them.

## When it is in trouble itself

- Reading programs, checking Rex, checking ono, writing, telling and the heartbeat each have a thread. One that hangs does not stop the others.
- If the main loop stands still for 60 seconds, or a thread panics, the program exits and `launchd` starts it again.
- Its record in memory is locked in RAM, so that it can go on while the machine swaps.
- A state file that cannot be read is set aside as `state.json.unreadable`, and it starts anew. A problem that is still there is then told again.
- While the Mac sleeps, nothing is recorded. A check of ono can fail in a short wake without network, which is why it takes three.

## Test it

```sh
cargo test -p host-watch                               # about half a minute
node --test tools/host-watch/test/*.test.mjs           # against the real ono-worker in workerd. Run pnpm install first
node tools/spock/check.mjs specs/host-watch.spock      # the model of the delivery
node tools/spock/check.mjs --drives-only specs/host-watch.spock    # the shipped code against the model, and its mutants
```

No test fills the memory or the disk: the readings are made up. `tests/data/free-space.tsv` is free space as it was measured while a disk filled up.
