# RFD 0001: ono-sendai architecture

- Status: Draft
- Date: 2026-12-22
- Checklist: [RFD0001-implementation-checklist.md](RFD0001-implementation-checklist.md)
- Models: [`specs/ono-otp.spock`](../../specs/ono-otp.spock), [`specs/placement.spock`](../../specs/placement.spock)
- Replaces, once cut over: Axo RFD0101 (managed agents over MCP) and RFD0102 (Rex-owned sessions)

References of the form `axo:path:line` are to the Axo repository at `8644886f` plus the uncommitted
changes in its working tree on this date.

> **Open change (2026-12-22):** [measurements](../research/2026-12-22-turn-endings.md) show that hooks
> miss some turn endings in Codex and `agy`. The proposal under "Decisions" would change section 2.

## Summary

Split the part of Axo that runs and supervises coding agents into three pieces that deploy apart:

1. **`ono` / `onod`**, a CLI and LaunchAgent daemon. It opens agents in terminal tabs, reports their
   lifecycle and types prompts into them. It builds with `cargo` alone.
2. **`ono-worker`**, which owns projects, the coordinator role, supervision and one durable mailbox.
3. **`ono-web` / `ono-ios`**, a transcript reader and approval inbox.

Four rules carry the design:

- A tab is a session. When the tab ends, the session ends, for a stated reason.
- Mail is addressed to a project's coordinator role, not to a session.
- Which project a session belongs to and where its tab sits are separate facts.
- Prompts wait in one place, and `onod` types one only into an agent that is ready for it.

## Why

Axo works, and these are the places it loses or misdirects work today.

| Problem | Where |
|---|---|
| **A signal is consumed before it is delivered.** The dedup key is claimed and a `once` link deleted, then delivery is attempted and its result ignored. If the supervisor is archived or the call fails, the signal is gone. | `axo:packages/axo-api-worker/src/host-do.ts:1630`, `:1632`, `:1647`, `:1685` |
| **A project can lose its coordinator silently.** MCP delete and archive check for the role. Closing the tab in Rex does not, and unfiling the session deletes the role by foreign key cascade. | `axo:packages/axo-api-worker/src/mcp/projects-fleet.ts:771`, `axo:crates/axo-server/src/rex.rs:495`, `axo:packages/axo-api-worker/src/project-store.ts:38`, `:205` |
| **Prompts are pasted into a starting harness.** A session is recorded as `Ready` when it is created or adopted, and the write path refuses only `Working`. | `axo:crates/axo-server/src/core.rs:274`, `axo:crates/axo-server/src/sessions.rs:1041` |
| **Prompts can be pasted into an open permission dialog.** The same check lets `NeedsAttention` through, and the paste is followed by Enter. `turn` prompts are refused earlier, but `followUp` and `steer`, which supervision uses, are not. Found by reading; not reproduced. | `axo:crates/axo-server/src/sessions.rs:1041`, `:1072`, `axo:crates/axo-server/src/agents/service.rs:814` |
| **Hook events vanish while the daemon is down.** The hook client cannot connect, exits 0 and keeps nothing. A turn that finishes during a restart is never reported. | `axo:crates/axod/src/hook.rs:41` |
| **A crash looks like a closed tab.** Rex reports the exit code just before the tab closes; the parser discards it, and both cases archive the session. | `axo:crates/axo-rex/src/lib.rs:194`, `axo:crates/axo-server/src/rex.rs:495` |
| **`completed` is inferred.** Supervision derives outcomes from relayed status changes plus the last assistant message in a mirrored transcript. | `axo:packages/axo-api-worker/src/host-do.ts:1472`, `axo:crates/axo-server/src/rex.rs:1239` |
| **Prompts wait in four different queues**: two in `axod`, one in the host Durable Object and one in KeystoneDB, each with its own limit and recovery rules. | `axo:crates/axo-server/src/session/prompts.rs:23`, `axo:crates/axo-store/src/schema.rs:242`, `axo:packages/axo-api-worker/src/session-queue.ts:26`, `axo:packages/axo-api-worker/src/mcp/inbox.ts:117` |

Most of these are the same mistake: state about an agent is guessed, or a message is held by
something that can go away. Fixing them one at a time inside Axo means changing the daemon, the
worker and the Mac app together, because they ship together.

## Scope

In: Claude Code, Codex, `agy` and Pi in Rex on macOS; projects, supervision and the MCP tools those
need; reading transcripts and answering approvals from web and phone.

Out: computer use, timers, apps and connectors, file uploads, session forking and sharing, raw
terminals over MCP, OpenCode, Windows. They stay in Axo. `tmux` and headless Linux get a seam in
`ono-rex` and no implementation yet.

## 1. Shape

```text
 your machine                                   Cloudflare
┌────────────────────────────────────┐         ┌──────────────────────────────┐
│ Rex tab ── claude │ codex │ agy │ pi│         │ ono-worker                   │
│    ▲            │ hooks            │         │   ono-mcp   wire only        │
│    │ paste      ▼                  │ events  │      │                       │
│    │   ono hook ► onod ► event log ├────────►│   ono-otp   projects, role,  │
│    │                        ▲      │         │      │      supervision,     │
│   onod ─────────────────────┘      │◄────────┤      ▼      mailbox          │
│    │  Delivered | Busy             │ prompts │   Durable Object storage     │
│    └── transcript tail ────────────┼────┐    └──────────────────────────────┘
└────────────────────────────────────┘    │    ┌──────────────────────────────┐
                                          └───►│ ono-web / ono-ios            │
                                    transcripts│   reader, approval inbox     │
                                               └──────────────────────────────┘
```

| Package | Job | May depend on |
|---|---|---|
| `crates/ono-rex` | The multiplexer driver: open, close, focus, paste, exit reasons. Knows nothing about agents. | |
| `crates/ono-harnesses` | One small adapter per agent: launch arguments, hook parsing, readiness, transcript location. Also defines the lifecycle event types. | |
| `crates/onod` | The daemon: event log, delivery, reconcile, connection to `ono-worker`. | both above |
| `crates/ono` | The CLI, including `ono hook`. | both above |
| `packages/ono-otp` | The state machine. Pure: `step(state, input) -> { state, effects }`, no I/O and no clock. | |
| `packages/ono-mcp` | Tool schemas and wire mapping. Holds no state. | `ono-otp` |
| `packages/ono-worker` | Durable Object, authentication, host connections. Runs `ono-otp`'s effects. | both above |

The Rust event types are the source of truth; `ts-rs` generates the TypeScript ones.

**Control and data are separate planes.** Lifecycle events drive supervision. Transcripts are only
for people to read. If transcript sync breaks, supervision must not notice.

## 2. `ono` and `onod`: the host

### Lifecycle events

```text
ready                              the agent will take a prompt now
working                            a turn started
blocked { on }                     the turn is waiting for a person
ready { turn: completed | errored | interrupted }
ended { reason: normal | crashed | host_rebooted, stranded: bool }
```

Each event carries an id, the session id and a per-session sequence number. `stranded` means a turn
was open when the tab ended.

Events come from harness hooks and from Rex. `onod` is the only writer of the event log and assigns
the ids and sequence numbers. It sends from the log and removes an entry when `ono-worker`
acknowledges it. The log holds events only. Prompts never wait on the host.

`ono hook` has two paths:

- **`onod` is up:** the hook sends its payload over the socket. `onod` checks that the caller runs
  under the tab's root process, writes the log, then replies. Approvals (section 5) use the same
  connection and wait on it.
- **`onod` is down:** the hook writes the raw payload to a spool directory, with the time and the
  harness's own conversation id, and exits. It assigns no session id or sequence number. When `onod`
  starts, it matches each payload to a session it already knows and drops the rest. Approvals are
  never spooled; the agent asks in its tab.

A spooled payload cannot be checked against a process that has exited, so a program running as the
same user could forge one. The most it can do is misreport a turn: `ended` comes only from Rex, never
from a hook. Section 6 states this boundary.

**Hooks are drained before `ended`.** A worker can finish its turn and exit before `onod` has handled
its last hook. When a tab ends, `onod` first handles that tab's open hook connections and spooled
payloads, for up to two seconds, and only then writes `ended`. If the turn is still open after that,
it was stranded.

### Why a tab ended

A probe against Rex on 2026-12-22, with throwaway tabs, gave:

| What happened | Rex event | `rex wait --json` |
|---|---|---|
| exit 0 | `child_exited {exit_code: 0}`, then `block_closed` | `{"exit_code":0}` |
| exit 7 | `child_exited {exit_code: 7}`, then `block_closed` | `{"exit_code":7,…}` |
| `kill -9` | `child_exited {exit_code: -1, error: "signal: killed"}`, then `block_closed` | `{"exit_code":-1,…}` |
| `rex block close` | `block_closed` only | `{"block_id":…}`, status 1 |

`rex wait`'s status alone cannot tell a closed tab from `exit 1`, so `onod` reads the events:

| Evidence | Reason |
|---|---|
| `child_exited` with 0, or `block_closed` with no `child_exited` | `normal` |
| `child_exited` with anything else | `crashed` |
| Tab missing when `onod` starts, and the machine has a different boot id (`kern.bootsessionuuid`) | `host_rebooted` |
| Tab missing when `onod` starts, same boot id | `crashed`, with the detail `exit not observed` |

The last row can report a crash for a tab the person closed while `onod` was down. That is the safe
direction: a supervisor looks at something fine instead of waiting on something dead.

The probe closed tabs with the CLI, using programs that do not catch the hangup. The driver's tests
must also cover ⌘W in the app and a harness that exits non-zero when hung up on.

### Writing a prompt

`onod` answers a delivery with what it knows right now and remembers nothing for later:

- `Delivered`: the agent was `Ready` and the prompt was pasted and submitted.
- `Busy { state }`: it was starting, working or blocked. Nothing was typed.
- An error if the session has ended. The `ended` event is already on its way.

A delivery is identified by its message and its **target session**. `onod` keeps a receipt for each
one it pasted, so a retry after a lost reply is answered `Delivered` without pasting again.
`ono-worker` confirms after storing the result, and `onod` then deletes the receipt.

The session is part of the key because the role can change hands while a reply is lost. The new
coordinator has not seen the message, so it gets its own delivery. Both coordinators may then have
read it, which is better than neither acting on it.

One window remains: if `onod` dies between the paste and writing that receipt, the retry pastes
twice. We accept it. The signal carries its id, so a duplicate is recognizable, and the
alternative is losing one.

### Readiness

**Launching with the prompt beats waiting for readiness.** All four CLIs take a first prompt as an
argument, so a session created with a prompt never needs a paste at startup:

| Harness (installed) | Launch with a prompt | Resume | First event that proves readiness |
|---|---|---|---|
| Claude Code 2.1.356 | `claude --session-id <id> <prompt>` | `--resume <id>` | `SessionStart` hook |
| Codex 0.179.0 | `codex <prompt>` | `codex resume <id> [prompt]` | none before the first turn |
| `agy` 1.6.2 | `agy --prompt-interactive <prompt>` | `--conversation <id>` | `SessionStart` hook |
| Pi 1.10.0 | `pi <prompt>` | `--session <file>` | the extension connecting |

**Codex cannot use `SessionStart` for readiness.** In its source the hook runs inside the first turn
(`codex-rs/core/src/session/turn.rs`, in a checkout from 2026-09-07), so waiting for it before
sending the first prompt would wait forever. A Codex session is therefore created with its first
prompt, and `agents_create` refuses `codex` without one. A Codex tab opened by hand is adopted at its
first turn. After that, `Stop` marks it ready like the others. The same holds for `codex resume`:
reopening through MCP needs a prompt, and a person can reopen without one in the tab.

**Every way a turn can end must produce an event.** If one is missed, the session looks busy forever
and its mail never moves. Finishing is `Stop`; for Claude Code, Esc is `Interrupt` and an API error is
`StopFailure`. The adapters must handle all of them, and a denied permission too. Herdr, a multiplexer
for agents, stopped using hooks for Claude and Codex state and reads the screen instead (section 8),
so Phase 0 tests this on the installed versions before anything is built on it.

A folder-trust question at startup is not readiness. Until the ready event arrives, the session is
starting and every delivery is `Busy`. Whether Claude's `SessionStart` can fire before its composer
accepts a paste is not established; the adapter's live test must measure it.

Launch arguments are visible to other processes of the same user and Rex saves them with the tab, so
prompts must not carry secrets. That is already true of transcripts.

### Ending and reopening

There is no detached state. `ended` is final. Reopening old work opens a **new session on the same
conversation**: a new session id, the harness's own resume argument, and a `resumedFrom` link. The
new session keeps the project. It does not inherit the coordinator role; someone promotes it.

Restarting `onod` touches no tab. On start it compares its records with Rex and reports what ended.

## 3. `ono-otp`: projects, the role, the mailbox

One state machine per account, in one Durable Object, so moving, promoting and deleting are single
transactions.

### The coordinator is a role

A project has a coordinator or is `vacant`.

- `agents_delete` refuses the current coordinator. Promote another session first.
- If the coordinator's tab closes, crashes or is lost to a reboot, the project becomes `vacant`.
  So does one whose coordinator is moved to another project.
- `projects_coordinate` fills the role or hands it over. The new coordinator receives what is
  waiting, oldest first. If it is in the middle of a turn, that waits for the turn to end.
- `ono-web` shows vacancy as something that needs a person, with the reason the last one ended.
- **A coordinator does not supervise itself.** Signals about the session holding the role are
  acknowledged and dropped, and promoting a worker drops waiting mail about its own turns. Otherwise
  each turn a promoted worker finished would prompt it to start another. `ono-otp` applies this
  rule, since `onod` does not know who holds the role.
- Mail dropped this way does not come back if the role changes hands again. The person who moved the
  role can read the session.
- A coordinator that is replaced while its tab is open becomes an ordinary supervised session.

### Supervision

`agents_create` in a project registers supervision by the project's coordinator **role**, atomically
with the session (`spawn_monitor`). An explicit `supervisor` still names one session; if that
session ends, its mail moves to the role, or if it has no project, is kept readable for 7 days.

| Event | Signal |
|---|---|
| `ready { completed }` | `[Supervision: completed]` |
| `ready { errored }` or `ready { interrupted }` | `[Supervision: failed]` |
| `blocked` | `[Supervision: blocked]` |
| `ended`, `crashed` | `[Supervision: failed]` |
| `ended`, any reason, `stranded` | `[Supervision: failed]`, with the reason |
| `ended`, `normal` or `host_rebooted`, between turns | none; the session shows as ended |

The fifth row goes beyond the original brief, which signals only on a crash. Without it, a person
closing a worker's tab mid-turn leaves the coordinator waiting for a result that will never come.
This extends the original brief and was confirmed on 2026-12-22.

A signal is stored before the session is shown as ended, so nobody sees a dead worker with no
explanation.

### The mailbox

One per project, and the only place a prompt waits. It holds signals and `agents_prompt` messages
when the target is `Busy`, its host is offline or the role is vacant.

- **Order:** a session's events are taken in sequence, so `blocked` cannot arrive after the outcome
  of its turn.
- **Dedup** by event id when a signal arrives. A resent event is acknowledged and not stored again.
- **Coalesce** only `blocked`, which a later signal from the same worker replaces. `completed` and
  `failed` are never dropped or merged away.
- **Settle** only on `Delivered`. `Busy` leaves the message where it is.
- **Retry** on the target's next `ready`, not on a timer.
- **When full**, refuse new `agents_prompt` messages with an error. Signals are always stored.

## 4. Ownership and placement

`project` says who a session works for. `placement` says where its tab goes: `group`, a Rex session,
or `splitWith`, beside another session's pane. A spawn picks the first that is set:

1. an explicit `placement`
2. the project's default placement
3. a Rex session named after the project, created if missing

After that they never affect each other. Moving a session to another project leaves its tab alone,
and dragging a tab elsewhere leaves its project alone. The worker stores placement as given; only
`onod` knows what a Rex session is. This replaces `rexSession` and inheriting the supervisor's Rex
session (`axo:packages/axo-api-worker/src/http/managed-agents-mcp.ts:1233`, `:2343`).

## 5. `ono-mcp` and the viewers

`ono-mcp` keeps the names and result shapes of the tools it serves, so existing coordinators need no
new instructions: `hosts_list`, `agents_*`, `projects_*` and `elicitation_create`. New: `placement`
on `agents_create`, `prompt` on `agents_create`, and `coordinator: vacant` in project results.

The viewers read transcripts and answer approvals. An approval is a blocking hook: `ono hook` waits,
the person answers, and the hook returns the decision. If anything fails, the hook prints nothing and
the agent asks in its own tab. Nothing is ever approved by default, and no screen is scraped.

### Adding a tool

`ono-mcp` coordinates agents. It is not a general toolbox. A tool belongs in it only if both hold:

1. **Coordination needs it:** it acts on sessions, projects, the role or the mailbox.
2. **The agent cannot do it well itself**, with its own tools, the shell or Rex.

| Axo tool | Verdict | Why |
|---|---|---|
| Timers | First candidate, in a narrower form | Supervision reports what happened, never that a worker has been silent for an hour. An agent's own timer belongs to its session; this one must outlive a change of coordinator. So: a message to the role with a due time, in the same mailbox. |
| Files | Not yet | Git moves code. The possible gap is screenshots and logs between machines. |
| Terminals | No | `rex -S HOST` reaches other machines. A remote shell over MCP adds much more risk than use. |
| Computer use | No | It acts on an application, not on agents. Claude Code and Codex bring their own. |

Before a "no" becomes permanent, check how often the Vrai and Spock projects call the tool in Axo.

## 6. Dropping `Axo.app`

### The app holds an authority that must go somewhere

In Axo the only local program that counts as *the person* is `Axo.app`, by code signature
(`axo:crates/axo-ipc/src/peer.rs:8`, `axo:crates/axo-server/src/callers.rs:58`). It answers approvals
and links the machine to an account (`axo:crates/axo-server/src/unix.rs:586`). A CLI cannot take that
over, because an agent can run a CLI.

- **Approvals:** answered in the agent's own tab, or by the signed-in account through `ono-web`.
  `ono` has no approve command.
- **Linking:** an agent running `ono link` could attach the machine to someone else's account. So
  linking needs administrator authorization: `ono link` runs one step under `sudo -k`, which ignores
  a cached password, and writes the worker's address and the account id to a root-owned file. `onod`
  connects to no other worker or account.

**What this does not stop.** `onod`, its plist and its files belong to the user, and so does every
agent. An agent that sets out to replace the binary, edit the plist or forge a spooled hook can. So
could any program the user runs. These rules stop an agent from approving its own request or
re-linking the machine through the tools it is given. They are not a sandbox, and on a machine where
`sudo` asks for no password, the link step protects nothing. Axo's signed app is stronger here,
which is the real price of dropping it.

Caller checks for everything else stay as they are: `onod` trusts process ancestry from the tab's
root process, never `REX_BLOCK` or another environment variable.

### A Mac app later, as a client

Axo's trouble was not having an app. It was that the app contained the daemon, installed it and
updated it. A small app can return after cutover under three rules:

- `onod` works fully without it, and it never contains, installs or updates `onod`.
- `onod` has one check for "a person asked for this". `sudo` is the first way to pass it. The app's
  signature is a second, on macOS only.
- It earns its place by answering approvals, which happen many times a day and for which `sudo` is
  wrong. Linking happens about once per machine and does not justify an app. Quick Open,
  notifications and a vacancy alert would live there too.

A signature proves which program asked, not that a person clicked. An agent with computer use might
click it, so the app must refuse synthetic input or ask for Touch ID.

### The LaunchAgent

Axo's plist finds its binary relative to the app bundle (`BundleProgram`,
`axo:apple/AxoMac/Resources/dev.leostera.axo.axod.plist`) and is registered by the app. `ono daemon
install` writes `~/Library/LaunchAgents/dev.ono-sendai.onod.plist` with an absolute path and loads it
with `launchctl bootstrap`. `ProcessType` no longer matters, since agents are Rex's children.

### Feature triage

Every Swift file in `axo:apple/AxoMac/Sources`, 72 files and 10,927 lines, appears once. About 60% of
the lines are dropped outright. `RexLayoutSync` and `TerminalFocus` were already deleted under
RFD0102 and are not listed. `AxoDaemonManager` (1,802 lines, a separate package) is replaced by
`ono daemon` and the package manager.

#### Keep, in `ono` or launchd

20 files, 2,771 lines.

| Feature | Files | Lines | What replaces it |
|---|---|--:|---|
| Harness hooks | `HarnessHooksSettingsSection` | 271 | `ono hooks install`, `status`, `remove`. The Rust installer already exists in `crates/axo-agent/src/hooks_install.rs`; this Swift copy goes away. |
| Start, stop and restart the daemon | `GeneralSettingsView` | 220 | `ono daemon install`, `restart`, `status` over `launchctl`. The rest of this view is a container for rows below. |
| Install the command | `CLICommandInstallation`, `CLICommandSettingsSection`, `CLICommandSetup` | 230 | The package manager puts `ono` on `PATH`. There is no app bundle to link into. |
| Open and focus a tab | `TerminalLauncher` | 479 | `ono open`, through `ono-rex`. |
| Live session list | `AxodCapabilities`, `AxodClient`, `SessionCatalog`, `SessionsModel`, `TerminalCatalogSync` | 493 | `ono ls` and `ono watch` read `onod` directly. |
| Link this machine to an account | `RemoteAccessModel`, `RemoteAccessSettingsView`, `PairingLinkRouter` | 348 | `ono link`, `ono status`. Needs a new proof that a person asked: see section 6. |
| Setup checks | `AppSetupLive`, `AppSetupModel`, `AppSetupState` | 500 | `ono doctor`: daemon, Rex, hooks, link. The macOS permission steps served computer use and are not needed. |
| System prompt | `SystemPromptSection` | 58 | A Markdown file, as it already is. `ono config path` prints where. |
| Default agent | `DaemonCommandSettingSection` | 121 | A key in `ono`'s config file. |
| Keep the Mac awake | `SleepPreventionController` | 51 | Opt-in config key: `onod` holds a power assertion while any session is working. |

#### Optional later

7 files, 1,636 lines.

| Feature | Files | Lines | What replaces it |
|---|---|--:|---|
| Quick Open (`⌥Space`) | `QuickOpen`, `QuickOpenShortcut` | 624 | Useful daily, and nothing in the protocol depends on it. First candidate for a small menu bar app that is only a client of `onod`. Until then: `ono open` with a picker. |
| Spotlight entries | `SpotlightSessions` | 229 | Needs an app bundle. Same later app. |
| Approvals on this Mac | `ElicitationsModel`, `QuestionsPanel` | 645 | The harness's own prompt in its tab, or `ono-web`. A native panel can return once it has a signed identity (section 6). |
| Native notifications | `AppNotifications`, `ElicitationNotifications` | 138 | `ono-web` push. `onod` posts none itself. |

#### Drop

45 files, 6,520 lines.

| Feature | Files | Lines | What replaces it |
|---|---|--:|---|
| Self-update | `AppAutomaticUpdates`, `AppUpdatePresentation`, `AppUpdateReleaseNotes`, `AppUpdateReminder`, `AppUpgradeDownloadProgress`, `AppUpgradeModel`, `AppUpgradeNotifications`, `AppUpdateSettingsSection` | 883 | The package manager upgrades; `ono daemon restart` picks it up and no tab notices. |
| Ask Axo and dictation | `AskAxoController`, `AskAxoView`, `AssistantDictation`, `AssistantDictationStatus`, `AssistantPCMBuffer`, `AssistantRecording`, `AssistantSpeechEngine`, `AssistantVoiceBridge`, `AssistantShortcut` | 2,596 | No replacement. A web view of the account assistant plus a speech pipeline; talk to the coordinator in its tab. |
| Mascot | `AxoMascot`, `SquishyAxoView`, `SquishyBody`, `SquishyMesh`, `SquishyRenderer`, `MascotFramePlayer`, `RiveMascotAnimation`, `RiveMascotPuppet`, `AboutMascotView`, `AboutSquishyView` | 1,294 | No replacement. |
| Setup windows and permission guides | `AppSetupLayout`, `AppSetupView`, `AppPermissionGuide`, `DeveloperToolsPrompt` | 549 | `ono doctor` covers setup. The guides grant `axod` rights because it was the parent of every agent; Rex is now. |
| Idle Pi limits | `IdlePiLimitsSection` | 110 | No replacement. A tab is open or the session has ended, so nothing sleeps. |
| App shell | `AppLaunchHandover`, `AppWindowPlacement`, `AxoApp`, `AxoAppEnvironment`, `AxoCompanion`, `AxoPreferenceKey`, `AxoURLSchemeDelegate`, `LaunchBoot`, `ObservationLoop`, `AboutSettingsView`, `SettingsView`, `AxoTrace`, `AxoMain` | 1,088 | No app, no shell. `ono --version` and `onod`'s log cover About and tracing. |

## 7. What the models check

`node tools/spock/check.mjs` runs 28 models with Spock v0.18.0. Four are searched in full and hold:

| Model | States | Shows |
|---|--:|---|
| `ono_otp` | 8,458,744 | Every invariant below, for two sessions and one supervised turn each, with crashes, reboots, `onod` restarts and lost replies |
| `coordinator_succession` | 1,700,292 | The same with three sessions, so a coordinator can end or hand over, with replies lost, and a successor inherit its mail; the host stays up |
| `signals_arrive` | 144 | Without faults, and if turns end, every owed signal is eventually delivered |
| `placement` | 35 | Ownership and placement change independently; an explicit placement is honored, then the project's default, then its name |

Twenty-two more each remove one rule and must fail in the stated way:

| Rule removed | What breaks |
|---|---|
| `ono hook` spools when `onod` is down | an owed signal is lost |
| Starting is `Busy` | a prompt is reported delivered that the agent never took |
| Working and blocked are `Busy` | the same |
| Settle only on `Delivered` | the same |
| `onod` remembers what it delivered | a prompt is received twice |
| A receipt names the session | a signal is settled that the new coordinator never saw |
| `blocked` is reported | an owed signal is lost |
| A session's events are taken in order | `blocked` arrives after the outcome |
| A coordinator does not supervise itself | it is prompted about its own turn |
| Dedup by event id | a prompt is received twice |
| A stranded turn signals, even on a normal close | an owed signal is lost |
| Signals are stored before `ended` is shown | a worker is shown as ended with no explanation |
| Coalesce only `blocked` | an outcome is lost |
| Buffer while vacant | an owed signal is lost |
| An ended coordinator leaves the role vacant | the role names a dead session |
| Compare boot ids | a reboot is reported as a crash |
| `agents_delete` refuses the coordinator | a delete vacates the role |
| `ended` is final | an ended session comes back |
| Refiling leaves the tab alone | the tab moves |
| Moving a tab leaves the project alone | the project changes |
| Explicit placement wins | the request is ignored |
| The project's default comes before its name | the default is ignored |

The last two are witnesses that the hard case is reached at all: a coordinator does end with mail
waiting, and
a session spawned, readied and then promoted does receive it.

**Not modeled:** explicit supervisors, mailbox limits and ordering, launch prompts, more than one
project or host, the crash window and hook draining described in section 2, forged hooks, and time.
A turn that blocks twice counts as one event.
Delivery to a session that has ended is never tried, so its error reply is not exercised. The models check these rules, not
the code; the checklist adds trace tests that connect the two.

## 8. How others draw these lines

Read on 2026-12-22 from each project's documentation, and for Codex from its source.

| | Daemon | Mac app | Who gets a worker's result | How it knows an agent's state |
|---|---|---|---|---|
| **OpenClaw** | One Gateway owns sessions, queues, schedules and channels | A client that can also host the Gateway | The session that asked | It runs most agents itself |
| **Codex** | `app-server`, one process per user; the daemon wrapper is experimental | A client of the same protocol | The client | It is the agent |
| **Claude Code agent teams** | None; experimental | None needed | The lead session | It is the agent |
| **Happy** | A per-user daemon that starts sessions and talks to a relay | Phone and web clients | A person | It wraps the agent |
| **Herdr** | A server that owns the terminals | None needed | Whoever is waiting | Reads the screen; hooks for some agents |
| **Tailscale** | A system extension in the Mac app; `tailscaled` in the CLI-only build | Recommended; the CLI-only build is for unattended machines | | |
| **ono** | `onod` reports and types; `ono-worker` decides | Optional client, later | The project's coordinator role | Hooks and exit codes |

**What they agree on.** The daemon is the product and every interface is a client of it. Installing
as a user LaunchAgent and running without the app are normal.

**OpenClaw has moved the app and daemon boundary more than once.** Its 2026.2.25 documentation says the app "no
longer bundles" the Gateway and expects a separate CLI install. By 2026.7.1 the app installed that
CLI itself. The current app bundles the Gateway again, and still attaches to one the user manages.
We did not find a stated reason. The direction suggests that a separate install was hard on people
who are not developers. Our users already run Rex and coding agents, so a separate `onod` is right
for now. If that changes, the app may offer to install `onod`, which would revisit the first rule in
section 6.

**OpenClaw is one trusted process; we have two.** Its Gateway both runs agents and decides what
happens next, on one machine. Its documentation says approvals reduce accidents and are not a
security boundary, which matches section 6, and it refuses by default when nobody can answer. We split
because the coordinator and its workers can be on different machines and a project must outlive any
of them. The price is a network between the two halves, which is why receipts, dedup and ordering
exist here at all.

**Nobody else here addresses results to a role.** In OpenClaw a result goes back to the session that
asked, survives a restart and is retried. In Claude Code's agent teams the lead is fixed for its
lifetime and cannot be handed over. The role is what we add, and it has the least prior art, so it is
the part we modeled.

**Two warnings to act on:**

- **Hooks may have gaps.** Herdr used hooks for Claude and Codex state, then went back to reading the
  screen in 0.6.7, and for Codex again in 0.9.5. It cites missing events for cancelled permissions and interrupts in other agents.
  Claude Code has since documented an `Interrupt` hook. Herdr's way has its own cost: its
  documentation warns that a mistaken idle state can lead automation to type into an approval dialog. If Phase 0 finds a
  gap that a hook cannot close, bring it back here rather than scraping quietly.
- **Silence needs an answer.** OpenClaw stops counting a run as active after two hours without an end.
  We have nothing like it yet. That is the case for the role timer in section 5.

Sources: OpenClaw [Gateway on macOS](https://docs.openclaw.ai/platforms/mac/bundled-gateway)
([2026.2.25](https://cdn.jsdelivr.net/npm/openclaw@2026.2.25/docs/platforms/mac/bundled-gateway.md),
[2026.7.1](https://cdn.jsdelivr.net/npm/openclaw@2026.7.1-2/docs/platforms/mac/bundled-gateway.md)),
[approvals](https://docs.openclaw.ai/tools/exec-approvals),
[announce](https://docs.openclaw.ai/tools/subagents/announce) and
[recovery](https://docs.openclaw.ai/tools/subagents/operations);
[Codex app-server](https://developers.openai.com/codex/app-server) and `codex-rs/app-server-daemon/README.md`
at `4dff574449`; Claude Code [agent teams](https://code.claude.com/docs/en/agent-teams) and
[hooks](https://code.claude.com/docs/en/hooks);
[Happy](https://github.com/slopus/happy/blob/main/docs/cli-architecture.md);
Herdr [agents](https://herdr.dev/docs/agents/) and
[changelog](https://github.com/herdrdev/herdr/blob/master/CHANGELOG.md);
[Tailscale on macOS](https://tailscale.com/kb/1065/macos-variants).

## Drawbacks

- **Two systems for a while.** Axo and `ono` will both be installed, and `axod` adopts every agent it
  finds in any Rex tab. The checklist keeps them on separate Rex servers until cutover.
- **Rex is required** on macOS until a second driver exists.
- **No native approval panel or global shortcut** at cutover.
- **Codex tabs need a prompt to start** from MCP.

## Alternatives

- **Fix Axo in place.** Cheapest per bug, and the first four rows of the table above are worth fixing
  there anyway. It leaves the queues and the app coupling.
- **Keep `Detached`.** It preserves a session id across a closed tab, but every reader then has to
  handle sessions that are neither running nor over, and a coordinator can hold its role with nobody
  there.
- **A queue in `onod` as well.** Lower latency when the worker is unreachable, at the price of two
  owners for one message. That is the current problem.
- **Supervise sessions, not the role.** Simpler links, but each succession has to rewrite all of them
  and anything in flight goes to the old id.

## Decisions

**Open: take agent state from the terminal instead of from hooks.** Hooks report nothing when a Codex
turn fails or an `agy` turn is interrupted, so those sessions would look busy forever. All four agents
report `idle`, `working`, `blocked`, `done` and `error` to the terminal themselves, and Rex exposes it.
Recommended:

- **State comes from Rex's `program_status_changed`.** `done` is completed, `error` is errored, and
  `idle` after `working` is interrupted. Exit reasons still come from `child_exited`.
- **Hooks only answer approvals** and tell `onod` the harness's conversation id.
- **The hook spool goes away.** After a restart, `onod` asks Rex for each tab's current state. It may
  not see every turn that passed while it was down, but no session gets stuck.
- **`Delivered` means the agent reported `working`** after the prompt was submitted, which is stronger
  than "we typed it".
- **Codex no longer needs a first prompt**, since it reports `idle` at startup.

This departs from the original brief, which says events come directly from hooks and exit codes. It
keeps the brief's intent: the agent declares its state, and nothing is guessed from a transcript or
the screen. The costs are that the driver must supply this signal, so tmux on Linux needs its own
answer, and that the models need a restart that skips turns.

Decided on 2026-12-22:

1. **A normal close in mid-turn signals `failed`**, with the reason `tab closed`.
2. **`ono link` uses `sudo` at first**, on macOS and Linux. An optional signed Mac app may become a
   second way to prove a person asked (section 6).
3. **Timers, computer use, files and terminals stay out of `ono-mcp` for now.** Section 5 has the
   rule for adding one. Agents that need them keep Axo's MCP server connected.
