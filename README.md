# ono-sendai

Run coding agents in terminal tabs you own, and let them supervise each other.

`ono-sendai` is a durable control plane for the coding agents on your machines: Claude Code (`claude`), Codex (`codex`), Antigravity
(`agy`) and Pi (`pi`). The agents stay ordinary interactive programs in [Rex](https://www.superlogical.com/rex) tabs that you can read, type into and close.
Around them, `ono-sendai` keeps what a tab cannot: which project an agent belongs to, who orchestrates it, and what still has to be delivered to whom.

**It is for you if** you run several agents at once, want one of them to hand out work and be woken when a worker finishes, blocks, fails or goes quiet, and
want to be able to walk up to any of them and take over the keyboard.

**It is not** a hosted service, a sandbox, an issue tracker or a new agent.

> **Status: early.** Version 0.1.0, run from a checkout. macOS is where it is developed and measured.
**Contents:** [Mental model](#mental-model) · [Quick start](#quick-start) · [Day to day](#day-to-day) · [Reliability](#what-makes-it-reliable) ·
[Harnesses and trade-offs](#how-the-harness-integration-works) · [Prior art](#where-the-ideas-came-from) · [Future](#future-mcp-events-and-notices) · [RFDs](#rfds-and-research) · [Development](#development)

## Mental model

```text
 your machine                                          Cloudflare, or workerd on your machine
┌─────────────────────────────────────────┐           ┌──────────────────────────────────────┐
│ Rex tabs: claude │ codex │ agy │ pi     │  events   │ ono-worker                           │
│     ▲ paste + Enter      │ status, exit │ ────────► │   projects, orchestrator role,       │
│     │                    ▼              │           │   supervision, timers, one mailbox   │
│   onod: looks, types, reports           │ ◄──────── │                                      │
└─────────────────────────────────────────┘  prompts  └───────▲──────────────────────▲───────┘
                                                              │ MCP                  │ view, decisions
                                                           agents            ono-web (you)
```

- **A tab is a session.** Close the tab and the session ends, once Rex can no longer undo the close (about a minute).
- **The orchestrator is a role, not a session.** Mail goes to the project's role. If its holder ends, the mail waits for the next one.
- **The worker decides, the daemon types.** `ono-worker` owns state and queues. `onod` reports what happened and types a prompt only when the agent can take it.
- **"Completed" means that a turn ended**, not that the task is done. The orchestrator still has to look at the work.

| Piece | Runs | Does |
|---|---|---|
| `ono`, `onod` | your machine | The CLI and the daemon. Open and follow agents in Rex tabs, and deliver prompts |
| [`ono-worker`](packages/ono-worker/README.md) | Cloudflare (one Durable Object per account), or plain `workerd` | Projects, the role, supervision and the mailbox. Serves the MCP tools |
| [`ono-web`](packages/ono-web/README.md) | browser | See every project and agent, answer questions, settle uncertain deliveries, read transcripts unless you turn that off |

## Quick start

There are two ways to run the worker. Steps 1 and 2 are the same for both.

| | [Local](#3a-local-without-cloudflare) | [Cloudflare](#3b-deployed-to-cloudflare) |
|---|---|---|
| Account needed | none | Cloudflare |
| Machines | one, viewed from others through `rex forward` | several can link to one worker |
| You sign in with | a passkey (Touch ID) | Cloudflare Access, or a viewer token |
| Start here if | you want to try it | your agents run on more than one machine |

### 1. Build

You need Rex, Rust, Node 24, pnpm, and at least one of the four agents on your `PATH`. Rex 1.1.0-preview.2 is what it is tested with.

```sh
git clone https://github.com/joshvera/ono-sendai && cd ono-sendai
cargo install --path crates/ono
pnpm install
```

### 2. Start the daemon and install the hooks

Use your normal Rex server and agent configuration. The two `--default` flags say that you mean it: without them, `ono` leaves your everyday setup alone.

```sh
ono daemon install --default-rex               # now and at every login (macOS)
ono hooks install --harness claude --default   # and codex, agy or pi
ono doctor
```

**To try it apart from your everyday setup**, give it a Rex server and a configuration directory of its own instead:

```sh
mkdir -m 700 ~/ono-rex
rex server run --restore=false --state-dir ~/ono-rex --listen unix://$HOME/ono-rex/rex.sock   # leave it running
ono daemon install --rex ~/ono-rex/rex.sock    # in another terminal
ono hooks install --harness claude --config-dir ~/ono-claude
ono doctor
```

`rex -S unix://$HOME/ono-rex/rex.sock` then shows its tabs. For `agy` and `pi`, `--config-dir` is a whole home directory. Run the agent's own commands
with that directory too, for example `CLAUDE_CONFIG_DIR=~/ono-claude claude mcp add …` below.

This is already enough to run agents on one machine: `ono open --harness claude "Say hello"`. Projects and supervision need a worker.

<a id="or-keep-everything-on-one-machine-without-cloudflare"></a>

### 3a. Local, without Cloudflare

`ono local` runs the worker and `ono-web` in `workerd`, on loopback only.

```sh
pnpm --filter ono-worker build:local
ono local init --from packages/ono-worker/dist/local --host work   # asks for an administrator's password
ono local up                                                       # now and at every login (macOS)
ono doctor
```

1. **Connect your agents.** `init` shows a token once. For Claude Code:

   ```sh
   claude mcp add --scope user --transport http ono http://127.0.0.1:47800/mcp --header "Authorization: Bearer <token>"
   ```

   `--scope user` adds it for every folder. Any other MCP client needs the same address and header. `ono doctor` flags a harness that has
   ono's hooks but not this server.
2. **Let your browser in.** Open <http://localhost:47800> and make a passkey. The page shows one line, `ono local allow <name> <passkey>`. Run it on this machine, and compare
   the ID that it prints with the one in your browser before you enter the password: an agent could show you a line of its own.

Outside macOS there is no `ono local up`. Let your own service manager run `ono local run`.

<details><summary>View it from another machine, upgrade, revoke, stop</summary>

**From another machine**, forward the port through Rex. `work` is the server as `rex hosts` shows it:

```sh
rex -S work forward open --port 47800 http://127.0.0.1:47800    # opens http://localhost:47800
```

Always name the port and keep to the same one, since a passkey is good for one port of `localhost`. If 47800 is taken, use another fixed one.

```sh
ono local status             # the server, the link, and who may get in
ono local revoke laptop      # takes a passkey or a token back at once
ono local token claude       # another token for agents
ono local down               # stops it, also for the next login. Everything is kept
```

- **Upgrade:** build again and repeat `ono local init --from packages/ono-worker/dist/local`. If `workerd` has another version, the data is first copied to
  `local/data.<old version>.<time>` in the state directory. To go back, run `ono local down`, then `init` with the old build, put the copy in place of `local/data`, and run `ono local up`.
- **Every restart of the server drops questions that agents have asked and nobody has answered**, and nothing else. `allow`, `revoke`, `token` and upgrades restart it. A sign-in lasts 12 hours or until a restart.
- **If the machine is linked to another worker**, `init` stops unless you pass `--replace-link`.
- **Log:** `local/server.log` in the state directory (`~/Library/Application Support/ono` on macOS).
- **Stop using it:** `ono local down` and `ono link --remove`.

[How it works, and what it does not protect against](docs/research/2026-12-23-local-stack.md).

</details>

### 3b. Deployed to Cloudflare

[`packages/ono-worker/README.md`](packages/ono-worker/README.md) is the full guide, with Cloudflare Access and `ono-web`. In short:

1. **Use your own names.** The two `wrangler.jsonc` files (in `packages/ono-worker` and `packages/ono-web`) name this project's domains. Change `routes` and `WEB_ORIGIN`.
2. **Deploy the worker:** `pnpm --filter ono-worker exec wrangler deploy`.
3. **Make a token for each role.** Each command prints a token for the client, and an entry with its hash for the worker:

   ```sh
   pnpm --filter ono-worker token you mcp      # for your agents
   pnpm --silent --filter ono-worker token you host mac | ono link --worker https://ono-worker.example.workers.dev --host mac
   ```

   `ono link` takes the token on stdin, so that no history or process list has it. It asks for an administrator's password, because an agent could run it too.
4. **Give the worker the entries**, as one JSON list: `pnpm --filter ono-worker exec wrangler secret put ONO_ACCESS`.
5. **Check:** `ono daemon status` says whether the machine is connected.
6. **Connect your agents** as in 3a, with `https://<your worker>/mcp` and the `mcp` token.

### 4. Make your first orchestrator

Start `claude` yourself, in a tab of the Rex server that `onod` uses and with the hooks and the MCP server from above. In another tab:

```sh
ono trust add ~/path/to/your/repository      # so that its workers do not stop to ask about the folder
ono ls                                       # your agent is marked (by hand)
ono adopt <session> --name "Orchestrator"
```

Then ask it, in your own words: *"Create an ono project called demo, make yourself its orchestrator, and start a worker in this repository that fixes the flaky test."* It has the tools for that.
When the worker has news, `onod` types a wake into the orchestrator's tab, the first time together with short instructions for the role.

## Day to day

### The CLI

| Command | What it is for |
|---|---|
| `ono doctor` | Is everything in place? Checks the daemon, Rex, the link, the local server, the hooks, each harness's ono MCP server and the agents' programs, and says who can read transcripts |
| `ono daemon install\|restart\|status\|remove\|run` | The daemon. A restart touches no tab |
| `ono ls [--all] [--json]` | The sessions on this machine, and what each one waits for |
| `ono watch [SESSION]` | Follow what they report |
| `ono open --harness NAME [PROMPT]` | Start an agent in a new tab. **It stays local:** the worker does not know it. For a project, use `agents_create` |
| `ono open SESSION` | Go to its tab |
| `ono adopt [SESSION] [--name NAME]` | Put an agent that you started by hand under `ono` |
| `ono trust add\|remove\|list` | Repositories in which new agents do not ask whether to trust the folder, linked worktrees included |
| `ono hooks install\|status\|remove` | The hooks of each harness |
| `ono link`, `ono local` | Which worker this machine belongs to, and running one here |
| `ono restart PROJECT`, `ono restart --all-orchestrators` | Restart orchestrators so that they load new mods or MCP servers, with the same conversation and role. Waits until each is idle, and asks for an administrator's password |
| `ono settle SESSION --read\|--retry\|--release` | Decide about a prompt that may not have arrived. Shows it, and asks for an administrator's password |
| `ono settle SESSION --no-tab` | For the rare open that Rex never answered: say that it has no tab |

`ono <command> --help` has the options.

**Adopting** leaves a tab as it is: nothing is typed, nothing is reopened, and earlier turns are not reported. `ono` cannot close, wake or resume an adopted agent, since the tab is yours. You can also adopt in `ono-web`, under
Sessions, or let an agent do it with `agents_adopt`, which files it into a project in the same step.

### The MCP tools

Agents get these from `ono-worker`. The schemas are in [`packages/ono-mcp/src`](packages/ono-mcp/src).

| To | Tools |
|---|---|
| Set up a project | `projects_create`, `projects_update`, `projects_list`, `projects_get`, `projects_move` |
| Fill the role or hand it over | `projects_orchestrate` |
| Start, find and adopt agents | `hosts_list`, `agents_create`, `agents_list`, `agents_get`, `agents_adoptable`, `agents_adopt` |
| Talk to them | `agents_prompt`, `agents_submission`, `agents_cancel` |
| Read what was said | `agents_history` |
| Rename, change the model, reopen, archive | `agents_update`, `agents_configure`, `agents_wake`, `agents_delete` |
| Watch agents outside the role | `agents_supervise`, `agents_unsupervise`, `agents_supervisions` |
| Leave a note for later | `projects_timer_set`, `projects_timer_cancel` |
| Ask you something | `elicitation_create` |

- **Workers of a project are supervised by its orchestrator role** from the start. Nobody has to poll.
- **A project's instructions can differ by role.** Everybody in it is given `instructions`. `orchestratorInstructions` are only for the session with the role, and `workerInstructions` only for the others. After a handover each side gets
  the text of its new role with its next prompt. An edit of one role's text does not disturb the other role. Any agent can read all three with `projects_get`, so they are no place for secrets.
- **`agents_prompt` waits by default** until the agent is ready, and `waitsBehind` in its answer says whether that is behind a turn. `delivery: "interrupt"` asks the current turn to stop first, and `quiet: true` skips the wake for a routine completion.
- **`agents_create` takes `model` and `effort`.**
- **Not there yet:** `projects_usage` and `agents_models` answer `unsupported`.

**Timers belong to the role.** `projects_timer_set` leaves a note for 1 minute to 7 days from now. Whoever holds the role then gets it, once, also after a handover. It waits if the role is vacant.

**Transcripts can be read by default**, by you in `ono-web` (`viewer`) and by agents over MCP (`mcp`). `agents_history` reads one page (at most 8 KiB) from the agent's own transcript on its machine, for one answer. The worker stores none of it.

- **Any agent with the account's token can read the transcripts of the agents on every linked machine**, not only of its own workers, because all agents share that token.
- Reasoning and the contents of tool calls are never shown. **Secrets are found by their pattern only**, so one with an unusual shape, or a private sentence, is shown.

To turn a reader off, say so on each machine, in `config.json` in `onod`'s state directory (`~/Library/Application Support/ono` on macOS). `ono link` prints the path. It counts from the next read, without a restart:

```json
"history": { "viewer": false, "mcp": false }
```

**Before v0.1.0 this was off by default.** The upgrade turns on each reader that `config.json` does not set to `false`: both if it has no `history`, and the other one if `history` names only one. So `{ "viewer": true }` now lets agents read too, until you add `"mcp": false`. [Details](packages/ono-worker/README.md#transcripts).

### Pull requests: `pr-watch`, optional

[`tools/pr-watch`](tools/pr-watch/README.md) is a small program on your machine that polls GitHub through `gh` and prompts a project's orchestrator once when checks, reviews, conflicts or merges change.
It is a probe to find out whether such wakes are worth having, and `ono-sendai` itself knows nothing about it or GitHub.
With [`run-watch`](tools/pr-watch/README.md#run-watch-when-a-workflow-run-ends) any agent can ask it for one prompt when a workflow run ends, instead of watching the run.

```sh
node tools/pr-watch/src/main.ts --dry-run   # what it would send. Needs its configuration first
```

### Memory and disk: `host-watch`, optional

[`tools/host-watch`](tools/host-watch/README.md) runs on your Mac, records which programs use its memory, and prompts one orchestrator when the disk or the memory runs out, or when Rex or ono is not usable. It stops nothing.

### Large jobs: `heavy`, optional

[`tools/heavy`](tools/heavy/README.md) is one queue for the builds, proofs and model checks of all agents on a machine. A job waits until the memory and cores that it reserves are free, and is stopped if it uses more. It works without ono.

### When something waits for you

`ono-web` shows what needs a person: a vacant role, a delivery that may not have arrived, a tab whose composer holds mail back, and questions from agents. Permission prompts are shown there too, but you answer them in the agent's own tab.

## What makes it reliable

### The rules are a pure state machine, checked by models

[`packages/ono-otp`](packages/ono-otp/README.md) decides everything about projects, the role, supervision and the mailbox. It is one deterministic function without I/O or a clock: state and input in, new state and effects out. The worker
stores the state before the effects go out, so after a crash it asks again instead of losing a message.

The rules are written down as [Spock](https://github.com/leostera/spock) models in [`specs/`](specs), and CI does three things with them:

- **Checks the designs**, including variants with one rule taken out that have to fail.
- **Drives the shipped code.** Spock picks the steps, and the real Rust and TypeScript have to agree with the model after each one
  ([host](crates/onod/drive/README.md), [state machine](packages/ono-otp/README.md#drive-models)).
- **Breaks the shipped code on purpose.** Each mutant drops one rule, and the run has to notice.

That covers bounded models of the protocol. It does not prove that Rex, Cloudflare or the next version of an agent behaves as measured: the worker's tests run in `workerd` on one machine, not on Cloudflare. Not every spec has a driver, and the end-to-end checks with real agents are
[still partly open](docs/rfds/RFD0001-implementation-checklist.md).

### Prompts are not lost, and not typed twice on a guess

Typing into a terminal gives no receipt, so `onod` builds one ([RFD 0001](docs/rfds/RFD0001-ono-sendai-architecture.md#writing-a-prompt)):

1. **Is the agent ready?** Its own status has to say that it rests, and nothing may wait for an approval. If not, the prompt stays in the mailbox.
2. **Is the composer empty?** `onod` reads the styled screen right before the paste. Your draft, an open menu or anything that it does not recognize means `Busy { composer }`, and nothing is typed.
3. **Paste and Enter are one write**, so nothing can come between them. A second Enter follows only if our own text is still seen waiting there.
4. **The agent's own prompt hook confirms it.** Only a prompt with this attempt's markers counts as delivered.
5. **No confirmation means `unresolved`.** A prompt is then neither dropped nor blindly sent again: you choose `read`, `resend` or `release` in `ono-web`, or with `ono settle` in a terminal. An agent cannot choose for you: `ono settle` needs an administrator's password. A late confirmation still settles it. A supervision wake is told once more by itself, since reading a line twice does no harm.
6. **The tab recovers by itself.** Once a turn has ended cleanly in it and the composer is seen empty twice, it takes mail again. The unresolved message still waits for your answer.

In tests with a simulated person typing, pasting without the look spoiled their prompt in 80 of 80 deliveries. With it, both texts arrived whole in 80 of 80 ([measurements](docs/research/2026-12-23-delivery-recovery-and-composer-wipe.md#a-person-who-is-typing)).
A small gap between look and paste remains. Rex cannot yet check and write in one step.

### The orchestrator can change, and is not flooded

- **Mail outlives the session.** Wakes and timers are addressed to the role. They survive `/clear`, a closed tab and a handover, and wait while the role is vacant. After `/clear` or a compaction, the agent is given its assignment again.
- **One wake for many workers** ([RFD 0004](docs/rfds/RFD0004-wake-batching.md)). A busy orchestrator gets one message for what has gathered, blocks and failures first, with at most 8 workers and about 1,500 characters. The rest is counted and comes in the next one.
- **A crash loop does not become a wake loop.** Repeated unprompted failures of one worker are held for 15 minutes and folded into one line. The first is always told at once, and so is one with a new kind of cause.
- **A failure comes with its cause, if it is known** ([RFD 0008](docs/rfds/RFD0008-failure-causes.md)): a usage limit and when it resets, a rejected login, an overloaded provider or no connection. The failure never waits for it, so the cause can follow in a second wake. No text of a provider is passed on, and nothing resumes by itself at the reset: the orchestrator decides.
- **Silence is reported** ([RFD 0005](docs/rfds/RFD0005-role-timer-and-silence.md)). A worker that gives no event and writes nothing to its transcript for 30 minutes in a turn is reported once. That is a fact and not a verdict: a long build looks like a hang. One that goes on writing is left alone for 3 hours, or for the limit if that is longer, and then reported in case it is a loop ([RFD 0009](docs/rfds/RFD0009-transcript-activity.md)). `silentAfterMinutes` changes the limit for a project, and `null` turns both reports off.
- **A stuck prompt is reported** ([RFD 0007](docs/rfds/RFD0007-stuck-prompts.md)). If a prompt has waited for 5 minutes for a person's draft, an offline host or a decision about an unconfirmed delivery, the orchestrator hears of it once for each of these. Waiting for a worker's turn is normal and is not one of them.
- **So are prompts behind a long turn** ([RFD 0012](docs/rfds/RFD0012-waiting-prompts.md)). Once one has waited for 20 minutes, the orchestrator hears of all that wait for this worker, by ID and once each. A notice of a silence names them too.
- **Timers, silence, stuck and waiting prompts use the Durable Object's alarm**, so they do not depend on any agent's session being alive.

## How the harness integration works

There is no private API in this. `onod` runs the same interactive programs as you do, and combines four things:

| | Where | What for |
|---|---|---|
| **Rex** as the terminal | [`crates/ono-rex`](crates/ono-rex) | Opens tabs, pastes, reads the screen, and passes on each agent's [status reports](https://www.superlogical.com/rex/docs/build/program-status) (working, blocked, done) and exit codes |
| **Hooks and an extension** | [`crates/ono-harnesses`](crates/ono-harnesses) | Confirm that a prompt was taken, and add the agent's role and project instructions |
| **The composer reader** | [`composer.rs`](crates/ono-harnesses/src/composer.rs) | Tells an empty composer from a draft. It can only hold `onod` back, and never says what an agent is doing |
| **Transcript readers** | [`history/`](crates/ono-harnesses/src/history) | Read one page of the harness's own file when asked. They keep no copy and play no part in supervision |

| Harness | Confirms a prompt with | An empty composer shows |
|---|---|---|
| `claude` | `UserPromptSubmit` hook | `❯` between two rules, perhaps with a suggestion: dim in dark themes, gray in light ones |
| `codex` | `UserPromptSubmit` hook | `›` with a dim placeholder. A bare `›` means a draft |
| `agy` | `PreInvocation` hook | `>` between two rules, perhaps with a mode hint in a colour of its own |
| `pi` | `before_agent_start`, in an extension that `ono` installs | one blank row between two rules |

### The trade-offs

- **Reading a terminal is fragile.** An agent's update or theme can change what an empty composer looks like. This has happened twice: `agy`'s mode hint and the gray suggestions of Claude Code's light themes were both taken for drafts, until they were
  [measured](docs/research/2026-12-23-delivery-recovery-and-composer-wipe.md#seeing-that-it-is-empty) and added. With `NO_COLOR` or an unusual custom theme, a suggestion still looks like typed text.
- **It fails closed.** When in doubt, `onod` types nothing. The price is that mail can wait for an idle agent, because of a forgotten draft or a layout that it does not know. `ono-web` shows this after a minute. The other choice is
  to paste into your half-written sentence, or into a menu: in a test, a delivery into an open `/model` menu changed the default model.
- **We type because there is no inbox to use.** We know of no push channel that works in all four interactive programs and outlives a session. Claude Code has some of its own. Starting agents through an API would avoid the terminal, but then they would not be the tabs that you work in.
- **Transcripts are pulled, not mirrored.** They are large, private and in four formats that change. So nothing is copied ahead of time, the switch to turn it off is on your machine, and a turn whose text cannot be identified for certain is refused and not guessed.
- **Rex is required.** Other multiplexers lack something that is needed here ([comparison](docs/rfds/RFD0001-ono-sendai-architecture.md#multiplexers)).
- **It is not a security boundary.** Agents run as you. The administrator's password keeps them from linking your machine or letting a browser in with the tools that they are given, not from replacing the binary.

## Where the ideas came from

The [prior-art note](docs/research/2026-12-23-shared-state-and-prior-art.md) compares how others share state and supervise. It reads source and documentation, and none of those tools was run. Little here is new by itself. What is uncommon is the combination:
durable wakes to a *role*, for unmodified interactive terminals of four different agents, confirmed by the agent's own hook, with the rules modeled.
Its proposals led to RFDs 0004 and 0005 and to `pr-watch`.

| From | What we took | What we do differently |
|---|---|---|
| **[Axo](https://github.com/leostera/axo)** | The direct ancestor: a daemon on each host, a Durable Object as control plane, agents managed over MCP, and the names of most tools | One mailbox instead of four queues, a role instead of a session as the address, and no Mac app that owns the daemon ([why](docs/rfds/RFD0001-ono-sendai-architecture.md#why)) |
| **T3 Code** | An example of waking a coordinator instead of letting it poll, and of a pull request watch that wakes an agent once per change (Plannotator has one too) | It drives agents through their APIs. We keep the terminal, and the watch stays outside in `tools/pr-watch` |
| **Plannotator** | One report after 30 minutes of silence, a fixed size for a wake however much has happened, and a brake on workers that crash again and again. Its coordinators can also pass from one agent to another | What does not fit in a wake is not settled. It comes in the next one |
| **Beads**, **Gas Town** and others | Mostly warnings: status that agents have to keep up to date goes stale, and keystrokes without a receipt get lost | |

**Left out on purpose:**

- **A shared task board.** The board that we studied had gone stale by copying what Git and GitHub already know. So durable state is what the system can observe: sessions, roles, signals. Decisions and handoffs belong in a pushed Git repository.
- **An issue tracker**, with its statuses, assignees and dependencies.
- **GitHub inside the worker.** `pr-watch` uses only the public MCP tools, and can be deleted without a trace.
- **A supervisor that patrols.** Spending turns to ask "are you done?" is what the events are for.

## Future: MCP Events and notices

> **Nothing in this section is built.** [RFD 0006](docs/rfds/RFD0006-role-notices.md) is a draft, and says that it should wait for a concrete user.

Today a program that is not an agent has to look up the orchestrator and call `agents_prompt`, with a token that can also start agents on your machines. `pr-watch` does that. If the role changes hands in between, the wrong agent is told.

**What RFD 0006 proposes** is a narrow way in: `POST /api/projects/:id/events` with `{ subject, text }`, and a `notifier` token that can do this for one project and nothing else.

- **It is addressed to the role**, so a notice would survive `/clear`, an exit and a handover, and wait while the role is vacant.
- **It says how things are**, so "checks passed" replaces a "checks failed" that nobody was sent yet.
- **It is a claim, never an instruction.** The worker would frame it as such. That limits what a leaked token can do, but it could still lie to an orchestrator.

**Where MCP Events come in.** [SEP-3415](https://modelcontextprotocol.io/seps/3415-events-extension) defines the extension `io.modelcontextprotocol/events`, with which a server can push events to a client. The two fit together, but solve different halves:

| | Native MCP Events in a harness | A role notice |
|---|---|---|
| Reaches | that session, if its harness supports them | whoever holds the role, in all four harnesses |
| After `/clear` or an exit | gone in Claude Code's beta, and has to be subscribed to again | still waiting |
| Arrives | without the composer | typed by `onod`, like any mail |

- **The step in the RFD is a bridge:** a program outside the worker that subscribes to MCP Events for a project and posts notices. It makes delivery outlive a session. It does *not* remove the typing.
- **The step beyond it is a hope, not a design:** where a harness takes pushed events reliably, `onod` could deliver that way, and need the composer reader only for the others. The delivery would still need a receipt.
  How `codex`, `agy` and `pi` handle MCP Events has not been looked at.

## RFDs and research

The status is that of the code on `main`. The headers of RFDs 0001 to 0003 still say "Draft", although most of what they describe is built.

| RFD | Title | Status |
|---|---|---|
| [0001](docs/rfds/RFD0001-ono-sendai-architecture.md) | ono-sendai architecture | **Mostly built.** Live end-to-end checks are open ([checklist](docs/rfds/RFD0001-implementation-checklist.md)) |
| [0002](docs/rfds/RFD0002-supervision-and-model-selection.md) | Quieter supervision, and choosing a model | **Partly built.** `effort`, `quiet` and merged completions are in. Read receipts are not: no harness reports them yet ([checklist](docs/rfds/RFD0002-implementation-checklist.md), not up to date) |
| [0003](docs/rfds/RFD0003-tab-adoption-and-rename-sync.md) | Adopting a tab, and one name for an agent and its tab | **Built.** A few checks with the Rex app are open ([checklist](docs/rfds/RFD0003-implementation-checklist.md)) |
| [0004](docs/rfds/RFD0004-wake-batching.md) | One wake for many workers | **Built** |
| [0005](docs/rfds/RFD0005-role-timer-and-silence.md) | Silent workers, and a timer for the orchestrator role | **Built.** One check with real agents is open ([checklist](docs/rfds/RFD0005-implementation-checklist.md)) |
| [0006](docs/rfds/RFD0006-role-notices.md) | Notices for the orchestrator role, from outside | **Draft, deferred.** Nothing is built |
| [0007](docs/rfds/RFD0007-stuck-prompts.md) | The orchestrator hears of a stuck prompt | **Built.** One check with real agents is open ([checklist](docs/rfds/RFD0007-implementation-checklist.md)) |
| [0008](docs/rfds/RFD0008-failure-causes.md) | Why a turn failed, and when a usage limit resets | **Built.** Not yet compared with a real limit ([checklist](docs/rfds/RFD0008-implementation-checklist.md)) |
| [0009](docs/rfds/RFD0009-transcript-activity.md) | A busy worker is not silent | **Built.** Not yet tried with a real long turn |
| [0010](docs/rfds/RFD0010-restart.md) | Restarting orchestrators | **Built.** Tried with Claude Code and a stand-in model, not with the other harnesses or a deployed worker |
| [0011](docs/rfds/RFD0011-heavy.md) | One queue for the large jobs of a machine | **Built.** Not yet installed anywhere |
| [0012](docs/rfds/RFD0012-waiting-prompts.md) | The orchestrator hears of prompts that wait behind a long turn | **Built.** Not yet tried with a real long turn |

Research worth reading first. The rest is in [`docs/research/`](docs/research):

- [Shared project state, and what others do](docs/research/2026-12-23-shared-state-and-prior-art.md)
- [Recovering a delivery and emptying a composer](docs/research/2026-12-23-delivery-recovery-and-composer-wipe.md)
- [How each agent reports the end of a turn](docs/research/2026-12-22-turn-endings.md)
- [Reading an agent's transcript when somebody asks](docs/research/2026-12-23-agents-history.md)
- [The whole stack on one machine, without Cloudflare](docs/research/2026-12-23-local-stack.md)
- [What a Durable Object's alarm promises](docs/research/2026-12-23-durable-object-alarms.md)

## Development

```sh
cargo test --workspace --locked
pnpm typecheck && pnpm test                       # the worker's tests run it in workerd. No Cloudflare account needed
node tools/spock/check.mjs specs/composer.spock   # one model
node tools/spock/check.mjs                        # every drive and every model
```

The last one takes a lot of time and memory. The largest model peaks around 17 GiB, so CI splits the work. On first use the script downloads Spock v0.18.0, pinned by checksum.
Tests with the real agents, such as `crates/ono/tests/first_idle.rs`, are ignored by default and say what they need.
