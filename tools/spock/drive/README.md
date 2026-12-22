# Phase 0 drive trial

From the repository root, with Node 24 and Cargo, run the trial alone with

```sh
"$(node tools/spock/ensure-spock.mjs)" test tools/spock/drive/trial.spock --json
```

The default `node tools/spock/check.mjs` also runs it. Passing specific model paths keeps that command focused on those models.

Both stubs hold one tab and one message fixed. Attempt A is delivered once. A retry of A reads the receipt. Attempt B gets Busy while A occupies the tab. Busy is a `took` step whose answer is busy. A disabled action, such as retry before delivery, returns `refused` with unchanged state.

The positive runs require strict coverage of all three actions and all four fields. Use `disabled_every = 4` to mix refusals with enabled steps. At 1, the pinned CLI spent the entire trial probing disabled actions. Both drivers must diverge on a retry with `--ignore-receipt` (wrong answer) or `--paste-twice` (right answer, duplicate paste).

This checks the stdio setup. Phase 1 replaces the in-memory stubs with real state read back from the implementations.
