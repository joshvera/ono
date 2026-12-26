# What GitHub says about a workflow run

Read with `gh` 2.103.2 on 2026-12-25, for `run-watch` in [`tools/pr-watch`](../../tools/pr-watch/README.md#run-watch-when-a-workflow-run-ends). Nothing was started or run again for it.

| Question | Answer | Seen on |
|---|---|---|
| Does `actions/runs/<id>` keep an attempt that was run again? | No. It has the latest one only: `run_attempt: 2`, `success` | Run 51833384907 of this repository, which failed and then passed |
| Does `actions/runs/<id>/attempts/1`? | Yes, also after the second one: `completed`, `failure`. So do its `/jobs`: 2 failed, 19 passed | The same run |
| Can the latest attempt be read there while it runs? | Yes. `status` and `conclusion` were those of `actions/runs/<id>` | Runs in progress in three large public repositories |
| What has a run that goes on? | `conclusion: null`. Its jobs that have ended have their own `conclusion` already | The same |
| What about a run, a repository or an attempt that is not there? | `HTTP 404` for each, with the same words. `gh` exits with 1 and says `gh: Not Found (HTTP 404)` | Made-up numbers |
| How many calls are left, and does it cost one to ask? | `rate_limit` says `limit: 5000`, `remaining` and `used` for `core`. Four in a row left `remaining` as it was | This account |

So `run-watch` asks for the attempt and never for the run, except once to find out which is the latest. A 404 cannot say whether a run was deleted or access to it was lost.

**Not seen:** a run whose workflow lets a failed job pass (`continue-on-error`), and how soon after `gh run rerun` the new attempt is there.

## What `ono-worker` says to a prompt

From its source, and checked against it in `tools/pr-watch/test/runs-delivery.test.mjs`:

| The agent | `agents_prompt` |
|---|---|
| has ended, or was archived | `agentUnavailable`, `retry: "never"` |
| was erased | `unknownAgent`, `retry: "never"` |
| is on a machine that is offline | Taken, and delivered once it is back |
| had a prompt with this request ID | `duplicate`, or `idempotencyConflict` if the text is another one. It looks for that first, also if the agent is gone |

So `retry: "never"` is what ends a request without a prompt, and the code alone is not enough: an agent whose machine does not answer has `agentUnavailable` too.
