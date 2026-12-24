# Why a turn failed: what each harness says, and when

Program status says that a turn failed (`error`, see [turn endings](2026-12-22-turn-endings.md)). This looks for the reason and for the time at which a usage limit resets, in hooks, extensions and transcripts, and for whether they come before or after the status.

- Date: 2026-12-24, on one Mac (Darwin 27.2.0)
- Claude Code 2.1.358, Codex 0.180.0, `agy` 1.6.4, Pi 1.10.0, Rex 1.1.0-preview.2 (`be7e4df`)
- For [RFD 0008](../rfds/RFD0008-failure-causes.md)

## In short

| | Tells a usage limit from other 429s | Reset time as a field | Evidence and status, which is first |
|---|---|---|---|
| Claude Code | Transcript only, and only with a subscription. The `StopFailure` hook says `rate_limit` for both | Transcript: `quotaLimits.resetsAt` | **Status first, always**: hook about 10 ms later, transcript about 90 ms (up to 292) |
| Codex | Transcript: `codex_error_info` | Transcript, in the `token_count` record before the error, if the provider sent its headers | **Either.** From 47 ms before to 13 ms after |
| `agy` | Only in the free text of the `Stop` hook | No. At most inside that text | Hook first, always |
| Pi | Extension: HTTP status and headers of the response | Extension: the header `anthropic-ratelimit-unified-reset` | Extension first, always. **Pi waits for the extension before it sets the status** |

So the status cannot be relied on to come last, and the cause cannot be relied on to come at all.

## What was measured, and what was not

**Measured:** the real programs, each in a Rex tab with its own empty configuration, against a local server that answered model requests with failures. A recorder wrote down each program status, each hook or extension event with its payload, and each new line of the transcript.

**Not measured: a real limit of a real account.** The failures are mine. Their bodies and headers follow the providers' formats as far as docs, Codex's source and the programs' own reactions show them. What a program *does* with such an answer is a capture. That a provider *sends* exactly this is an inference.

- Keys were dummies. "Subscription" for Claude Code means a dummy `CLAUDE_CODE_OAUTH_TOKEN`. "API key" means a dummy key with a custom base URL.
- Status times are Rex's `updated_at`. A hook's time is when its recorder started, and a transcript line's is when a poll of about 1 ms saw it. **Differences of 1 or 2 ms prove nothing.** This matters for Pi and Codex, where medians are that small.
- Usage limit and overload ran 15 times for the order (`agy` only the usage limit). The other failures ran once with the harness's retries off, and dropped connection, overload and rate limit once more with retries on. For Pi, four mixed sequences of attempts ran once each, and a slow handler once.
- The recordings and the scripts are not in this repository.

## Claude Code

The [hooks page](https://code.claude.com/docs/en/hooks) lists for `StopFailure`: `error`, one of `rate_limit`, `authentication_failed`, `oauth_org_not_allowed`, `account_on_hold`, `billing_error`, `invalid_request`, `model_not_found`, `server_error`, `max_output_tokens`, `cloud_credential_error` or `unknown`; optional `error_details`; and optional `last_assistant_message`, the error's text. It says that a 529 is a `server_error`. It names no reset time.

Captured keys: `session_id`, `transcript_path`, `cwd`, `prompt_id`, `effort`, `model`, `context_window`, `hook_event_name`, `error`, `last_assistant_message`. `error_details` was never there.

| Failure | Status | `error` in the hook | Transcript line (`type: assistant`, `isApiErrorMessage: true`) |
|---|---|---|---|
| Usage limit, subscription | `error` | `rate_limit` | `apiError: usage_limit_reached`, `apiErrorStatus: 429`, `quotaLimits: { resetsAt, rateLimitType: five_hour or seven_day, … }` |
| The same without a reset header | `error` | `rate_limit` | The same without `resetsAt` |
| The same answer, API key | `error` | `rate_limit` | `apiErrorStatus: 429`, no `apiError`, no `quotaLimits`. **Like any 429** |
| Short rate limit | `error` | `rate_limit` | `apiErrorStatus: 429`, `apiErrorType: rate_limit_error`, no `apiError` |
| Overload (529) | `error` | `server_error` | `apiErrorStatus: 529`, `apiErrorType: overloaded_error` |
| Rejected key (401) | **`blocked:auth`** | `authentication_failed` | `apiErrorStatus: 401`, `apiErrorType: authentication_error` |
| Dropped connection | `error` | `server_error` | `apiError: connection_failed`, `apiErrorParams.connection_code: ECONNRESET` |

- **The hook is not enough.** It has one word for a usage limit and a rate limit, and one for an overload and a dropped connection. The transcript tells all four apart.
- `resetsAt` is in seconds since 1970. The line does not have `prompt_id`. The line of the prompt before it does, as `promptId`.
- A rejected key does not end the turn for ono-sendai. It is a block, and is reported as one today.
- After `error`, in 30 runs: the hook 6.9 to 32.7 ms later, the transcript 13.3 to 292.3 ms later. None before. With a turn that succeeds it is the other way round: `Stop` comes before `done`.
- With retries on (three requests), the hook and the line came once, after the last attempt.
- Seen once: after the *weekly* limit a dialog opened by itself (`blocked` without a kind, about 0.8 s after `error`). The next prompt's keys went into it, and no request was made. It did not follow any of the five-hour limits. It is a matter for delivery, not for the cause.

## Codex

There is no hook for a failed turn. The transcript has an `event_msg` with `task_complete`, whose `error` is `{ message, codex_error_info }`, next to the `turn_id`.

| Failure | `codex_error_info` |
|---|---|
| Usage limit | `"usage_limit_exceeded"` |
| Rate limit (429) | `{ "response_too_many_failed_attempts": { "http_status_code": 429 } }` |
| Overload (503, `server_is_overloaded`) | `"server_overloaded"` |
| Rejected key (401) | `{ "http_connection_failed": { "http_status_code": 401 } }` |
| Dropped connection | `"other"`. Only the text says that the stream was cut |

- **Order.** Usage limit: the line came first in 13 of 15 (20.5 ms before to 1.6 ms after). Overload: in 10 of 15 (47.2 ms before to 12.7 ms after). The source has the same race: at tag `rust-v0.180.0` the event is published first, and the transcript is flushed after it.
- **Reset time.** `task_complete` has none, except as local time in its text ("try again at 12:55 PM"). The `token_count` record before it has `rate_limits.primary` and `.secondary`, each `{ used_percent, window_minutes, resets_at }`, in seconds since 1970. It came before the status in 15 of 15.
- That record is filled from the `x-codex-*` headers. With the time only in the body of the answer, both windows were `null`.
- With the five-hour window at 40% and the weekly one at 100%, both had a `resets_at`. The one that counts is the one that is used up.
- *From the source, not captured:* `usage_limit_exceeded` also stands for a quota that is used up and a plan without usage. `unauthorized` is for a login that cannot be renewed. There are more kinds, for spending limits and server errors.

## `agy`

The `Stop` hook has `terminationReason: "ERROR"` and `error`, a free text:

| Failure | Text, shortened | Requests |
|---|---|---|
| Usage limit | `generating and executing: Error 429, … Status: RESOURCE_EXHAUSTED, Details: […]` | 1 |
| Rejected key | `… Error 401, … Status: UNAUTHENTICATED …` | 1 |
| Rate limit | `… Error 429, … Status: RESOURCE_EXHAUSTED …` | 9, in 141 s |
| Overload | `… Error 503, … Status: UNAVAILABLE …` | 9, in 130 s |
| Dropped connection | `… doRequest: error sending request … EOF` | 9, in 133 s |

- The hook came 5.7 to 38.9 ms before `error`, in 15 of 15.
- The text contains the provider's own message, and its details as a printed Go map. A reset time showed up there because my answer had one. It is not a field.
- The usage limit failed at once because my answer had the reason `QUOTA_EXHAUSTED`. Whether Google sends it for each kind of quota is not known.
- The transcript has the errors of attempts that were tried again, and not the one that ended the turn.

## Pi

- `message_end` has `stopReason: "error"` and `errorMessage`, the raw answer as text (`429 {…}`), then `agent_settled` comes. Both were before `error` in 30 of 30, by 0.6 ms or more for `message_end`. The transcript line came before in 10 and after in 20, by up to 340 ms.
- `after_provider_response` has the HTTP status and all headers, so also `anthropic-ratelimit-unified-reset` and `retry-after`. It is the only place with a time. It was not called for a dropped connection.
- With retries on, each failed attempt has its own `message_end` with an error (four in 14 s), while the status stays `working`. **An error in an event is not yet the end of the turn.** Pi's status changes only once it has given up.
- **The order within one attempt**, the same in all 13 failed attempts of the mixed runs: `before_provider_request`, then `after_provider_response` if there was an answer, then `message_start` and `message_end` of the assistant, `turn_end`, `agent_end`. After the last one `agent_before_settle` and `agent_settled` follow. So `message_start` is too late to forget the answer of the attempt before: it comes after the new one.
- **Attempts that differ:** 429 and then dropped connections gave `after_provider_response` only for the first. An extension that keeps the last answer would report a rate limit that did not end the turn. A stream that was cut after its headers gave 200 and then `stopReason: "error"`.
- **Pi waits for the handler of `agent_settled`.** One that took 400 ms delayed `error` (and `done`) by 400 ms. A report that is awaited there holds back the status. One that is not awaited has only the 0.2 to 10 ms until the status, less than starting a program is likely to take.

## What follows

1. A `failed` signal has to go out when the status fires. For Claude Code it would otherwise always wait, and if evidence is missing, for ever.
2. The cause can come before that or after it, so both have to work, and also neither.
3. A cause belongs to a turn. All four try again by themselves for some errors, so the error of an attempt that was followed by another proves nothing.
4. All four mix the provider's text into what they report, Rex's `msg` too. The kinds and the time have to be parsed, and the text left behind.
5. A usage limit cannot always be recognized (Claude Code with an API key), and its time is often missing.

## Not covered

- Real limits, and what providers send with them. The first real one should be compared with this.
- Claude Code: `billing_error`, `account_on_hold`, `oauth_org_not_allowed`, `model_not_found`, `max_output_tokens`, Bedrock, Vertex and gateways. A billing error was tried, but the dialog above took the prompt.
- Codex: spending limits, signing in with ChatGPT, an expired login, the app server.
- Pi with other providers than Anthropic, whose headers have other names.
- Errors in subagents.
- Other versions. None of these transcript formats is a documented interface.
