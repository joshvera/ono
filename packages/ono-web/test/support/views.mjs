// Complete values with only the interesting part written out in a test.
export const session = (id, more = {}) => ({
  id, agentId: `mac:${id}`, host: "mac", name: id, emoji: "🤖", harness: "claude", workspace: "/w", status: "idle",
  placement: null, role: "worker", projectId: "p", createdAt: 0, resumedFrom: null, turn: null, subagents: 0, ended: null, waiting: 0, ...more,
});
export const project = (id, more = {}) => ({
  id, name: id, icon: "folder", instructions: "", pinned: false, archived: false, harness: null, placement: null,
  orchestrator: null, vacancyReason: null, waiting: 0, ...more,
});
export const view = (more = {}) => ({
  revision: 1, hosts: [{ id: "mac", online: true }], projects: [], sessions: [], adoptable: [], approvals: [], questions: [],
  unresolved: [], uncleared: [], waits: [], stops: [], retained: [], ...more,
});
export const submitted = (attempt, more = {}) => ({
  session: "s", agentId: "mac:s", states: ["submitted"], clear: { session: "s", attempt }, clearing: false, failed: false, ...more,
});
export const wait = (more = {}) => ({ session: "s", agentId: "mac:s", reason: "composer", since: 5, ...more });
export const stop = (more = {}) => ({ session: "s", agentId: "mac:s", turn: "t", requestedAt: 5, result: "sent", ...more });
