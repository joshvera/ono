# What a Durable Object's alarm promises, on Cloudflare and in `workerd`

Measured on 2026-12-23 with `workerd` 1.20261217.1 on macOS (arm64), run as `workerd serve` with `localDisk` storage, as the local worker is. The probe was
throwaway code outside the repository: one Durable Object whose `alarm()` logs its call and throws on request. Cloudflare itself was not measured. Its column is from
[its documentation](https://developers.cloudflare.com/durable-objects/api/alarms/), read on the same day.

| | `workerd`, measured | Cloudflare, documented |
|---|---|---|
| How many alarms | one for each object. A new `setAlarm` replaces the old one | the same |
| An alarm comes due while the process is dead (`kill -9`) | It came when `workerd` ran again, 3.1 s after its time, without any request | at least once, at or after its time |
| `alarm()` throws | 7 calls in 2 min 34 s: at 0, 2, 7, 17, 36, 75 and 154 s | up to 6 retries, from 2 s on, with exponential backoff |
| After the last retry | `getAlarm()` is `null`. Mending the handler did not bring the alarm back | not run again "until the next time you call `setAlarm`" |
| `setAlarm` with a time in the past | It came within 2 ms | not stated |

## What follows for `ono-worker`

`Store.commit` keeps its own copy of the alarm's time (`packages/ono-worker/src/store.ts`), and calls `setAlarm` only if that time changes. If the runtime has given up on an alarm, the copy still has its time, which has passed. Every
later deadline is later than that, so the earliest time never changes and `setAlarm` is never called again, also not after a restart, since the copy is stored. **From then on the account has no alarm at all.** Today that would stop the day-long
limits on attempts, receipts and kept mail.

This is read from the code and the measurement above. It was not reproduced with `ono-worker`, and no case of it is known: `alarm()` has to fail for two and a half minutes first.
[RFD 0005](../rfds/RFD0005-role-timer-and-silence.md) has the rule that repairs it, which is built since 2026-12-24.

## Not measured

- A machine that sleeps. An alarm can then be late by as long as the sleep, or longer.
- A crash of the process inside `alarm()`, and how it counts as a retry.
- Anything on Cloudflare.
