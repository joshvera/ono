import type { HostReport, Session, State } from "./contract";

// Apply after restoring the session directory. Ignore incoming holds for
// unknown sessions because their ownership cannot be verified. The snapshot
// only replaces stored entries known to belong to the reporting host.
export function replaceHostHolds(
  state: { sessions: ReadonlyMap<string, Pick<Session, "host">>; uncleared: State["uncleared"] },
  report: Extract<HostReport, { type: "tab_holds" }>,
): State["uncleared"] {
  const belongsToHost = (hold: State["uncleared"][number]) =>
    state.sessions.get(hold.key.session)?.host === report.host;
  return [
    ...state.uncleared.filter(hold => !belongsToHost(hold)),
    ...report.holds.filter(belongsToHost),
  ];
}
