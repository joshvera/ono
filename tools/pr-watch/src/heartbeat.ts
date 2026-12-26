// Whether host-watch (tools/host-watch) still runs. It touches a file every ten seconds.
import { stat } from "node:fs/promises";
import type { Notice } from "#pr-watch/diff";

export const SILENT_AFTER = 5 * 60_000;

/** When the file was last touched, in seconds since 1970, or null if there is none. */
export async function readHeartbeat(path: string): Promise<number | null> {
  try {
    return Math.floor((await stat(path)).mtimeMs / 1_000);
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return null;
    throw error;
  }
}

/** `since` is when it was first missed, for a file that is not there. */
export function silent(beat: number | null, since: number, now: number): Notice {
  const minutes = Math.floor((now - (beat === null ? since : beat * 1_000)) / 60_000);
  const facts = beat === null ? `has no heartbeat file, for ${minutes} minutes or more` : `has given no sign of life for ${minutes} minutes`;
  return {
    id: `pr-watch:host-watch:${beat === null ? `missing-${Math.floor(since / 1_000)}` : beat}:silent`,
    kind: "host-watch-silent", event: "host-watch-silent",
    facts: `host-watch ${facts}. Until it runs again, nobody is told when this machine runs out of memory or disk.`,
    note: "Notice from pr-watch — look at its launchd job and its log before acting.",
  };
}
