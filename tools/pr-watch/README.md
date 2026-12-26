# pr-watch

Tells a project's orchestrator when one of its pull requests has news, or, if you [ask for it](#the-default-branch), when the
default branch breaks, so that nobody has to keep a timer for CI. It can also tell when [host-watch](#host-watch) has stopped, and it
tells any agent that [asks with `run-watch`](#run-watch-when-a-workflow-run-ends) when a workflow run has ended.

It is a small program on your own machine. It asks GitHub through `gh`, and prompts the orchestrator through the public MCP
endpoint of `ono-worker` (`projects_get` and `agents_prompt`). `ono-sendai` itself knows nothing about it or about GitHub.
It is also a probe: after a week, [its log](#is-it-worth-it) shows whether such wakes are worth having.

## Set it up

You need Node 24 and a `gh` that is signed in. There is nothing to build, and no package to install.

Write `~/.config/ono-pr-watch/config.json`:

```json
{
  "workerUrl": "https://ono-worker.example.workers.dev",
  "repos": {
    "joshvera/ono-sendai": { "projectId": "<from projects_list>", "trustedActors": ["joshvera"], "defaultBranch": true }
  }
}
```

| Key | Default | What |
|---|---|---|
| `workerUrl` | | `https`, or `http` on this machine, such as `http://127.0.0.1:47800` |
| `mcpTokenFile` | `~/.config/ono/tokens.json` | A JSON file with the token under `mcp` |
| `mcpTokenEnv` | | The environment variable that has the token, instead of a file |
| `intervalSeconds` | 60 | The pause between two looks |
| `maxWakesPerHour` | 30 | How many [messages](#delivery) each project gets, over all its repositories. One message can have many notices |
| `hostWatch` | | Whether [host-watch](#host-watch) is looked at, and whose orchestrator to tell |
| `repos.*.projectId` | | Whose orchestrator to tell. Several repositories can share one |
| `repos.*.trustedActors` | nobody | GitHub logins. Everybody else is an outsider, bots too |
| `repos.*.defaultBranch` | `false` | Whether a failed check on [the default branch](#the-default-branch) is news too |
| `repos.*.mute` | nothing | News about pull requests that you [do not want](#less-news), such as `["merged", "closed"]` |
| `repos.*.passWhen` | | With `"required"`, checks pass only once [all that the base branch requires](#passing-only-with-the-required-checks) have |

Then try it, from the root of this repository:

```sh
node tools/pr-watch/src/main.ts --once      # the first look: writes down how things are, and wakes nobody
node tools/pr-watch/src/main.ts --dry-run   # what it would send now. Sends and writes nothing
node tools/pr-watch/src/main.ts             # until it is stopped
```

All open pull requests of a repository are watched, and those that were merged or closed since the last look. None has to be registered.

## What is news

| Event | When |
|---|---|
| `checks-pass` | Every check has passed or was skipped, for at least 30 seconds. Once for each head commit |
| `checks-fail-<set>` | A check has failed. Once for each head commit and set of failed checks, without waiting for the others |
| `checks-pass-after-<set>` | They pass after a failure on the same commit |
| `checks-missing`, `checks-missing-<set>` | Only with `passWhen`: a required check still has not reported, [half an hour after the others](#passing-only-with-the-required-checks). With the set if there was a failure before |
| `checks-unverified`, `checks-unverified-<set>` | Only with `passWhen`: what is required [could not be read](#passing-only-with-the-required-checks), half an hour after the checks ended. With the set if there was a failure before |
| `conflicting` | It begins to conflict with its base |
| `activity-<set>` | There are more comments or reviews than before |
| `merged`, `closed` | It ended. Nothing else about it is told any more |

- **A growing failure is told more than once.** A job that sums up the others, such as `check` here, fails after them and makes a new set.
- **Agents that share your GitHub login count as you**, so their comments wake the orchestrator too. The hourly cap limits what that can cost.
- Inline comments count as the one review that they belong to. A single answer in a thread is a review of its own for GitHub.
- Runs of one workflow and job name on the same commit count as one, the latest. If a push and a pull request both start it, look with `gh`.
- **The same news about the same commit is told once.** If a check fails, passes and fails again, or a conflict goes away and comes back, the second time is silent until
  the next push.
- Only the newest 200 open pull requests of a repository are watched.

A notice about a pull request is one line. Alone, it is the whole message:

> joshvera/ono-sendai#47 at 1a2b3c4: checks passed (15/15 passed). Mergeable: yes. Notice from pr-watch — verify live state with `gh` before acting.

If there is more to tell, all of it is [one message](#delivery):

```text
pr-watch has 3 notices, the most urgent first:
- joshvera/ono-sendai default branch at 7639bc1: checks failed (2 failed, 9 passed).
- joshvera/ono-sendai#51 at 9f8e7d6: conflicts with its base branch.
- joshvera/ono-sendai#47 at 1a2b3c4: checks passed (15/15 passed). Mergeable: yes.
Notice from pr-watch — verify live state with `gh` before acting.
```

**It has nothing in it that a stranger can write**: no titles, branches, names of checks, logins or comments. An orchestrator reads a prompt as your
words, and it can start other agents. What it then reads with `gh` is still a stranger's text.

## Less news

```json
"joshvera/ono-sendai": { "projectId": "<from projects_list>", "mute": ["merged", "closed"], "passWhen": "required" }
```

`mute` takes `checks-pass`, `checks-fail`, `checks-pass-after`, `checks-missing`, `checks-unverified`, `conflicting`, `activity`,
`merged` and `closed`, the names in the table without their `<set>`. Any other word is an error. What is muted is written to
`state.json` as if it had been told, so unmuting it later tells nothing old. Nothing else about the pull request
changes: after a muted failure, a pass is still `checks-pass-after`. `checks-pass` does not mute that one.
The default branch has a key of its own, `defaultBranch`, and nothing here touches its news.

## Passing only with the required checks

Without `passWhen`, checks pass when everything that has reported so far is done. A required check can begin
later than that, for example a job that waits for all the others. With `"passWhen": "required"`, `checks-pass` and
`checks-pass-after` also wait until every check that the base branch requires has reported and passed, or was
skipped, for that head. Branch protection and rulesets both count, and read access to the repository is enough to see
them. Checks that are not required still have to end, and none may fail: the key only ever makes a pass come later.
Failures, conflicts, activity and merges do not wait. A base branch that requires nothing passes as before, and so
does a pass that was told before the requirement or the key was there.

A pass is not held back without a word, unless you mute that word. Half an hour after the last check of a head ended:

- If a required check has still not reported (its workflow was filtered out, it was renamed, or the service that
  posts it is down), that is told once, as `checks-missing`.
- If what the base branch requires could not be read, that is told once, as `checks-unverified`. Each look tries again;
  the first failure is printed, and `--once` exits with 1.

Neither is a pass, and neither uses it up: once the required checks are in and can be read, the pass is still told. After
a failure of other checks on the same head, each is news again. If the first look of all cannot read what is required, what passed
before it is told later, when it can be read: rather late than never.

Without any check that passed there is no pass to hold back. If none has reported, or all were skipped, and the required
check never starts, nothing is told, with or without the key.

It costs two requests or more for each look and each base branch that has a pull request whose checks pass.

What is not looked at:

- Which app a required check has to come from. A check of the same name from another app counts.
- Rulesets that require whole workflows, code scanning or deployments rather than named checks.
- A private repository on a plan without rulesets may refuse the question about them. Then no pass
  is ever told, only `checks-unverified`, half an hour late: leave the key out there.

## The default branch

With `"defaultBranch": true`, a commit of the default branch that has a failed job or commit status, required or not, is news.
It is told once, at the first failure, without waiting for the other checks, and whatever fails after that is not told again.

> vrai-lang/vrai default branch at 7639bc1: checks failed (2 failed, 9 passed). The branch has newer commits. Notice from pr-watch — verify live state with `gh` before acting.

- **An older commit counts too**, if its checks fail after a newer push. The last sentence before the notice line says so.
- The newest 20 commits of the branch's own line (first parents) are watched. What a merge brought in had the checks of its pull
  request. A run that ends after its commit is no longer among the 20 is missed, and so is news that waited that long for delivery.
- The baseline is of the repository, not of a branch. Another default branch, or one that is reset, can have old failures told.
- **A cancelled run is not a failure**, because a newer push can cancel one. A job that sums up the others, such as `check` here, fails
  when they are cancelled, and that is told.
- A commit that failed and passed on a rerun, both between two looks, is not told.
- The first look after you turn it on is a baseline of its own: what has failed by then is not told, what fails later is, also on a
  commit that was already there. Turning it off and on again starts over.

## host-watch

[host-watch](../host-watch/README.md) watches the memory and disk of this machine. It cannot tell that it has stopped itself, so pr-watch does:

```json
"hostWatch": { "projectId": "<from projects_list>", "heartbeat": "~/.local/state/host-watch/heartbeat" }
```

`heartbeat` can be left out if it is this file. host-watch touches it every ten seconds. If it is older than 5 minutes, or has been missing for that
long, at two looks in a row, that is told once, also across restarts, until host-watch has run again:

> host-watch has given no sign of life for 7 minutes. Until it runs again, nobody is told when this machine runs out of memory or disk. Notice from pr-watch — look at its launchd job and its log before acting.

- One look is not enough, because the file is old right after the machine slept. So `--once` and `--dry-run` never tell it.
- It does not need GitHub, and is told while `gh` fails. If its project has repositories too, the message waits until `gh` has answered or given up, a minute for each call.
- That it runs again is no news.
- If pr-watch has stopped too, nobody tells either.

## run-watch: when a workflow run ends

An agent that has started a workflow asks to be told, ends its turn, and gets one prompt when the run is over:

```sh
node /path/to/ono-sendai/tools/pr-watch/src/run-watch.ts add https://github.com/OWNER/REPO/actions/runs/123456
```

`gh workflow run` prints that URL, or else `gh run list --workflow NAME --limit 1` has the number. The command says whether a
prompt will come. If the run has ended already, it prints how, and none comes.

| Command | What |
|---|---|
| `add RUN` | Asks about a run, by its URL or by its number with `--repo OWNER/REPO` |
| `add RUN --first-failure` | Tells as soon as a job has failed, or at the end if none does. One prompt, not both |
| `add RUN --agent ID` | For another agent, or if the command cannot tell who you are |
| `list` | All requests that are open, and when pr-watch last looked |
| `cancel REQUEST` | Takes one back |
| `whoami` | Your own agent ID, as `agents_prompt` takes it |

> joshvera/ono-sendai run 123456, attempt 1: ended: failure. You asked to be told. Notice from run-watch — verify with `gh run view 123456 --attempt 1 --repo joshvera/ono-sendai` before acting.

To tell your agents, put this into their instructions, with your own path:

> Do not watch a workflow run or wait for it. Run `node /path/to/ono-sendai/tools/pr-watch/src/run-watch.ts add <run URL>`. If it says that you get a prompt, end your turn.

pr-watch does the looking, so it has to run, and nothing has to be configured. The repository need not be in `repos`, which can be `{}`. After an
update to the first version with run-watch, restart pr-watch once. Until then `add` refuses.

- **Whoever asks is told, or hears at once that nobody will.** `add` writes nothing down if pr-watch has not looked for 5 minutes, or if it cannot read the run or
  find the agent. If the run cannot be read later, at 30 looks in a row (half an hour), that is told, and the request ends.
- **A request is about one attempt**, the latest one when it was made, or the one that the URL names (`…/attempts/1`). If somebody runs it again, the end of the first attempt is still told, and the second needs a new request.
  Right after `gh run rerun`, see that `add` names the new attempt.
- A run that waits for an approval has not ended. A cancelled one has.
- A job with `continue-on-error` that fails is a failed job for `--first-failure`.
- **Requests are files**, in `runs/` beside the configuration, so they outlast a restart of pr-watch and of the machine. While pr-watch is stopped nobody is told, and it catches up later.
- The request ID is `run-watch:<request>`, whatever the news. If an answer of `ono-worker` is lost, the second try is not a second prompt.
- **If the agent has ended, was archived or erased, the request is dropped** and logged as `gone`. Nobody else is told instead. An agent that was woken with `agents_wake` has a new ID and has to ask again.
- Each request is one prompt, so `maxWakesPerHour` does not count them. They are in `wakes.jsonl` too, with `run` and `agentId`.
- It costs one request to GitHub for each run and look, and with `--first-failure` one more for each 100 jobs, until one has failed. A look makes no more than 40 of them (at 60 seconds between looks) and
  starts none after a minute. The runs that are left out come first at the next.
- **pr-watch, agents and you share GitHub's 5000 requests an hour.** While fewer than 1000 are left, no run is read, and the news waits. That is said once on stderr, and is not a look that failed.
- Runs and pull requests are looked at side by side, so neither waits while the other hangs.
- The prompt has only numbers and fixed words, and the repository as it was asked for. Any program of yours can write a request, as it can use the token.
- `add` finds out who you are from `ono ls`, by the ID that Claude Code and Codex give to their tools, and by the tab for other harnesses. If it finds the IDs of both, one runs inside the other,
  and it asks for `--agent` rather than guess. A sandbox that keeps an agent from the network
  or from `~/.config/ono-pr-watch` keeps it from asking too.

[What GitHub answers](../../docs/research/2026-12-25-workflow-runs.md) and [the rules](../../specs/run-watch.spock), which are replayed against this code.

## Delivery

- **Each look sends a project one message at most**, with everything that is pending in all its repositories. It is one wake for `maxWakesPerHour`,
  however much is in it. It goes out once all repositories of the project were read. One that cannot be read holds up only its own news.
- **The most urgent comes first**: failures of the default branch, then everything else that failed, is missing or conflicts (and a silent host-watch), then passes,
  and last comments, merges and closes.
- A message has at most 10,000 characters, about 100 notices. `agents_prompt` takes 100,000, but the orchestrator pays for each. What has no room is counted in
  the message, and comes with the next one.
- The orchestrator is looked up right before each message. While the role is vacant or at the cap, the news waits
  for the next look, and is then told **as it is by then**. So a week of vacancy is not a week of messages, and what a push has made out of date is not told any more.
- **The cap holds up everything**, also a failure of the default branch. Where nearly every look has news, 30 messages are used up in half an hour.
- **What `state.json` says was told is what the orchestrators heard, in that order, but for one message of each project.** A message is written down as told,
  with its words and its random request ID, `pr-watch:bundle:<UUID>`, before it is sent. Until it is known that `ono-worker` has it, every look sends it again,
  word for word and under that ID, and nothing else to that project. `ono-worker` takes only one message under an ID.
- **So nothing is told twice because an answer was lost, nothing is lost because a message was, and nothing overtakes a message.** No answer changes what pr-watch
  knows, however late it comes: what it says is written down already.
- The price is that **a message whose answer was lost is told as it was**, also if a push or a second run of the checks has made it out of date by then. The news
  after it comes at the next look and says how things are. A failure that is heard late is followed by the pass, never the other way round.
- If `ono-worker` says for certain that it took nothing, a message that was sent for the first time is taken back, and its news is told as it is by the next look.
  One that was sent before stays, because an earlier copy may have come. While it is refused, the project gets nothing else, and stderr says why.
- That holds for one orchestrator. If the role changes hands while a message is owed, its next holder gets that message too, whether the last one got it or not.
  If it changes hands between lookup and prompt, the old one is told. Only `ono-sendai` could prevent that, by taking a prompt for the role itself.
- A project that is taken out of the configuration still gets the message that is owed to it. If the project itself is gone, that fails at every look, until its
  entry under `sending` is removed from `state.json` while pr-watch is stopped.
- [The rules](../../specs/pr-bundles.spock) are replayed against this code. `run-watch` has nothing to do with them: it prompts whoever asked, once for each request, and no cap counts that.
- The token can do whatever an agent can, also start agents on your machines. **Do not put pr-watch and its token on a CI machine.**

`state.json`, `wakes.jsonl` and `runs/` are beside the configuration. Without `state.json` the next look is a baseline again. If it cannot be read, pr-watch stops,
because starting over would lose what happened meanwhile without a word.

## Is it worth it?

`wakes.jsonl` has a line for each notice, with `result`: `delivered` or `duplicate` (it was known already), `vacant`, `capped` or `failed`. What did
not go out is tried at each look, and logged once until pr-watch restarts. `notice` names the notice, and all that went out in one message have the same `requestId`.
Older lines have the name of the notice as `requestId`, and can have `conflict` for what was known already.

```sh
jq -r '[.result, (.event | sub("-[0-9a-f]{8}$"; ""))] | @tsv' ~/.config/ono-pr-watch/wakes.jsonl | sort | uniq -c
```

The log cannot know whether the orchestrator did anything about it. For that, look at the turn of each `delivered` line, for example with `agents_submission`, which
takes its `orchestrator` and `requestId`. Count each `requestId` once. If fewer than about one in three led to something, stop.

## At every login, on macOS

Save this as `~/Library/LaunchAgents/dev.ono-sendai.pr-watch.plist`, with your own paths. `launchd` expands neither `~` nor variables, and knows no version
managers: take what `node -p process.execPath` prints. Use a checkout that stays, not a worktree of a branch.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.ono-sendai.pr-watch</string>
  <key>ProgramArguments</key>
  <array>
    <string>/path/to/node</string>
    <string>/path/to/ono-sendai/tools/pr-watch/src/main.ts</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>/opt/homebrew/bin:/usr/bin:/bin</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>60</integer>
  <key>StandardErrorPath</key><string>/Users/you/.config/ono-pr-watch/pr-watch.log</string>
</dict>
</plist>
```

`PATH` has to lead to `gh`. Do not put the token in this file: use `mcpTokenFile`.

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.ono-sendai.pr-watch.plist
launchctl kickstart -k gui/$(id -u)/dev.ono-sendai.pr-watch    # after a change of the configuration
launchctl bootout gui/$(id -u)/dev.ono-sendai.pr-watch         # stop it
```

## Test it

```sh
node --test tools/pr-watch/test/*.test.mjs
```

`test/delivery.test.mjs` and `test/runs-delivery.test.mjs` run the real `ono-worker` in `workerd`, so run `pnpm install` first.
