import { readFile, rename, writeFile } from "node:fs/promises";
import type { Sending, Told, Try } from "#pr-watch/deliver";
import type { Settles, Snapshot } from "#pr-watch/diff";
import { MERGEABLE, REVIEW_STATES } from "#pr-watch/github";
import { fields, integer, json, list, map, matching, oneOf, text } from "#pr-watch/parse";
import type { Parse } from "#pr-watch/parse";

export type RepoState = { /** Older pull requests than this are never news when they first show up. */ baselinedAt: number; prs: Map<number, Snapshot> };
export type State = {
  repos: Map<string, RepoState>;
  /** By project, when it was woken in the last hour. */
  wakes: Map<string, readonly number[]>;
  /** By repository, the commits of its default branch that need no notice any more. Missing until its baseline. */
  told: Map<string, readonly string[]>;
  /** The last heartbeat of host-watch that was told to be too old, or 0 if the file was missing. Null once it beats again. */
  silence: number | null;
  /** Since when its file is missing, in milliseconds since 1970. Saved, because a notice about that is named after it. */
  missingSince: number | null;
  /** By project, what was sent and may have been taken. */
  sending: Map<string, Sending>;
};

export const empty = (): State => ({ repos: new Map(), wakes: new Map(), told: new Map(), silence: null, missingSince: null, sending: new Map() });

const count = integer(0);

const STATES = ["OPEN", "MERGED", "CLOSED"] as const;
const sha = matching(/^[0-9a-f]{40,64}$/);

const snapshot: Parse<Snapshot> = (value, at) => {
  const one = fields(value, at);
  return {
    state: oneOf(...STATES)(one.state, `${at}.state`),
    headSha: sha(one.headSha, `${at}.headSha`),
    checksState: oneOf("pending", "pass", "fail")(one.checksState, `${at}.checksState`),
    mergeable: oneOf(...MERGEABLE)(one.mergeable, `${at}.mergeable`),
    reviewState: oneOf(...REVIEW_STATES)(one.reviewState, `${at}.reviewState`),
    trusted: count(one.trusted, `${at}.trusted`),
    outsiders: count(one.outsiders, `${at}.outsiders`),
    announced: list(text)(one.announced, `${at}.announced`),
  };
};

const repoState: Parse<RepoState> = (value, at) => {
  const { baselinedAt, prs } = fields(value, at);
  return {
    baselinedAt: count(baselinedAt, `${at}.baselinedAt`),
    prs: new Map([...map(snapshot)(prs, `${at}.prs`)].map(([number, one]) => [integer(1)(Number(number), `${at}.prs`), one])),
  };
};

const settles: Parse<Settles> = (value, at) => {
  const { state, mergeable, trusted, outsiders } = fields(value, at);
  return {
    ...(state === undefined ? {} : { state: oneOf(...STATES)(state, `${at}.state`) }),
    ...(mergeable === undefined ? {} : { mergeable: oneOf(...MERGEABLE)(mergeable, `${at}.mergeable`) }),
    ...(trusted === undefined ? {} : { trusted: count(trusted, `${at}.trusted`) }),
    ...(outsiders === undefined ? {} : { outsiders: count(outsiders, `${at}.outsiders`) }),
  };
};

const told: Parse<Told> = (value, at) => {
  const one = fields(value, at);
  const about = oneOf("pull", "branch", "host-watch")(one.about, `${at}.about`);
  const common = { id: text(one.id, `${at}.id`), event: text(one.event, `${at}.event`), repo: text(one.repo, `${at}.repo`) };
  switch (about) {
    case "pull": return {
      ...common, about, pr: integer(1)(one.pr, `${at}.pr`), headSha: sha(one.headSha, `${at}.headSha`), settles: settles(one.settles, `${at}.settles`),
    };
    case "branch": return { ...common, about, headSha: sha(one.headSha, `${at}.headSha`) };
    case "host-watch": return { ...common, about, silence: count(one.silence, `${at}.silence`) };
  }
};

const attempt: Parse<Try> = (value, at) => {
  const one = fields(value, at);
  return { text: text(one.text, `${at}.text`), notices: list(told)(one.notices, `${at}.notices`) };
};

const sending: Parse<Sending> = (value, at) => {
  const { agentId, requestId, tries } = fields(value, at);
  return {
    agentId: text(agentId, `${at}.agentId`), requestId: text(requestId, `${at}.requestId`), tries: list(attempt)(tries, `${at}.tries`),
  };
};

export function parseState(source: string, at: string): State {
  // A file from before there were these does not have them.
  const { version, repos, wakes, told: shas = {}, silence = null, missingSince = null, sending: open = {} } = fields(json(source, at), at);
  integer(1, 1)(version, `${at}: version`);
  return {
    repos: map(repoState)(repos, `${at}: repos`),
    wakes: map(list(count))(wakes, `${at}: wakes`),
    told: map(list(sha))(shas, `${at}: told`),
    silence: silence === null ? null : count(silence, `${at}: silence`),
    missingSince: missingSince === null ? null : count(missingSince, `${at}: missingSince`),
    sending: map(sending)(open, `${at}: sending`),
  };
}

export const writeState = ({ repos, wakes, told, silence, missingSince, sending }: State): string => `${JSON.stringify({
  version: 1,
  repos: Object.fromEntries([...repos].map(([name, { baselinedAt, prs }]) => [name, { baselinedAt, prs: Object.fromEntries(prs) }])),
  wakes: Object.fromEntries(wakes),
  told: Object.fromEntries(told),
  silence,
  missingSince,
  sending: Object.fromEntries(sending),
}, null, 1)}\n`;

/** Whether there is no such file. */
export const isMissing = (error: unknown): boolean => error instanceof Error && "code" in error && error.code === "ENOENT";

/** Empty if there is no file. Any other trouble is thrown: to start over would silently lose what happened meanwhile. */
export async function loadState(path: string): Promise<State> {
  try {
    return parseState(await readFile(path, "utf8"), path);
  } catch (error) {
    if (isMissing(error)) return empty();
    throw error;
  }
}

/** Whole or not at all. */
export async function writeWhole(path: string, text: string): Promise<void> {
  await writeFile(`${path}.new`, text, { mode: 0o600 });
  await rename(`${path}.new`, path);
}

export const saveState = (path: string, state: State): Promise<void> => writeWhole(path, writeState(state));
