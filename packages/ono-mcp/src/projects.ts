import type { Project, Session } from "ono-otp/contract";
import { OPEN_STATUSES, readBack, STATUSES } from "#src/account";
import type { Account } from "#src/account";
import { invalid, ToolFailure } from "#src/errors";
import { array, boolean, describe, either, id, integer, nullable, object, oneOf, string } from "#src/schema";
import { define } from "#src/tool";
import { wireProject, wireRef } from "#src/wire";

const MAX_SESSIONS = 4096;
const USAGE_BATCH = 8;

type Selector = string | { hostId: string; sessionId: string };

const selector = either(
  describe(string({ min: 1, max: 256 }), "Session/agent handle as '<host>:<sessionId>' or '<hostId>/<sessionId>'."),
  object({ hostId: id, sessionId: id }),
  "must be a '<host>:<sessionId>' string or a { hostId, sessionId } object",
);
export const projectId = describe(id, "Project ID (from projects_list or projects_get).");
const revision = describe(
  integer(0), "Optional directory revision for strict optimistic concurrency. When omitted, the latest revision is used.",
);
const name = string({ min: 1, max: 80, notBlank: true });
const icon = describe(oneOf(["folder", "orbit", "bolt", "cube", "layers", "cloud"]), "Project icon identifier.");
const instructions = string({ max: 32_768 });

function parseSelector(raw: Selector, path: string): { host: string; id: string } {
  if (typeof raw !== "string") return { host: raw.hostId, id: raw.sessionId };
  const match = /^([^:/]+)[:/](.+)$/.exec(raw.trim());
  if (!match?.[1] || !match[2]) throw invalid(path, 'must be "<host>:<sessionId>" or "<hostId>/<sessionId>"');
  return { host: match[1], id: match[2] };
}

async function resolve(account: Account, selectors: readonly Selector[], path: string): Promise<Session[]> {
  if (selectors.length === 0) return [];
  const wanted = selectors.map((raw, index) => parseSelector(raw, `${path}[${index}]`));
  const known = new Map((await account.sessions({ status: STATUSES })).map((session) => [session.id, session]));
  const found = new Map<string, Session>();
  for (const { host, id: sessionId } of wanted) {
    const session = known.get(sessionId);
    if (session?.host !== host) {
      const hosts = await account.hosts();
      throw hosts.some((one) => one.id === host)
        ? new ToolFailure({ type: "unknownAgent", id: `${host}:${sessionId}` })
        : new ToolFailure({ type: "contract", error: { code: "not_found", resource: "host", id: host } });
    }
    if (found.has(sessionId)) throw invalid(path, `has a duplicate session "${host}:${sessionId}"`);
    found.set(sessionId, session);
  }
  return [...found.values()];
}

async function withMembers(account: Account, project: Project) {
  return wireProject(project, await account.sessions({ projectId: project.id, status: OPEN_STATUSES }));
}

export const projectTools = [
  define({
    name: "projects_list",
    description: "List all projects on this account with their instructions, coordinator and member sessions (<host>:<sessionId>).",
    family: "projects",
    effect: "read",
    input: object({}, { includeArchived: describe(boolean, "Include archived projects (default: true).") }),
    async run(account, { includeArchived = true }) {
      const [projects, sessions] = await Promise.all([
        account.query("projects_list", { includeArchived }), account.sessions({ status: OPEN_STATUSES }),
      ]);
      const members = new Map<string | null, Session[]>();
      for (const session of sessions) {
        const filed = members.get(session.assignment.projectId);
        if (filed) filed.push(session);
        else members.set(session.assignment.projectId, [session]);
      }
      return { projects: projects.map((project) => wireProject(project, members.get(project.id) ?? [])) };
    },
  }),
  define({
    name: "projects_get",
    description: "Fetch one project by projectId or case-insensitive name, including its current member sessions and coordinator.",
    family: "projects",
    effect: "read",
    input: object({}, { projectId, name: describe(name, "Case-insensitive project name.") }),
    async run(account, args) {
      if (args.projectId === undefined) {
        if (args.name === undefined) throw invalid("projectId", "or name is required");
        return { project: await withMembers(account, await account.query("projects_get", { name: args.name.trim() })) };
      }
      const project = await account.query("projects_get", { projectId: args.projectId });
      // With both given, both must match.
      if (args.name !== undefined && fold(args.name) !== fold(project.name)) {
        throw new ToolFailure({ type: "contract", error: { code: "not_found", resource: "project", id: args.projectId } });
      }
      return { project: await withMembers(account, project) };
    },
  }),
  define({
    name: "projects_create",
    description: "Create a new project on this account with optional instructions, icon, pin state, and initial member sessions.",
    family: "projects",
    effect: "write",
    input: object({ name }, {
      icon, instructions, pinned: boolean, revision,
      sessions: describe(array(selector, 0, MAX_SESSIONS), "Optional initial sessions to file into the new project."),
    }),
    async run(account, { sessions = [], ...fields }) {
      const members = await resolve(account, sessions, "sessions");
      const project = await account.command("projects_create", {
        icon: "folder", instructions: "", pinned: false, ...fields, sessions: members.map((session) => session.id),
      });
      return { project: await readBack(() => withMembers(account, project)) };
    },
  }),
  define({
    name: "projects_update",
    description: "Update a project's name, icon, instructions, pinned state, or archived state.",
    family: "projects",
    effect: "write",
    input: object({ projectId }, { name, icon, instructions, pinned: boolean, archived: boolean, revision }),
    async run(account, args) {
      const { projectId: _project, revision: _revision, ...changes } = args;
      if (Object.keys(changes).length === 0) throw invalid("", "must include at least one field to update");
      const project = await account.command("projects_update", args);
      return { project: await readBack(() => withMembers(account, project)) };
    },
  }),
  define({
    name: "projects_move",
    description:
      "Add or move one or more sessions (<host>:<sessionId> or <hostId>/<sessionId>) into a project, or pass projectId: null to remove them from any project.",
    family: "projects",
    effect: "write",
    input: object({
      projectId: describe(nullable(projectId), "Destination project ID, or null to unfile sessions back to standalone."),
      sessions: array(selector, 1, MAX_SESSIONS),
    }, { revision }),
    async run(account, args) {
      const members = await resolve(account, args.sessions, "sessions");
      await account.command("projects_move", { ...args, sessions: members.map((session) => session.id) });
      const target = args.projectId;
      const project = target === null ? null : await readBack(async () =>
        withMembers(account, await account.query("projects_get", { projectId: target })));
      return { project, moved: members.map(wireRef) };
    },
  }),
  define({
    name: "projects_coordinate",
    description:
      "Assign a project's initial coordinator (mode='coordinate') or hand off coordination to an existing member session without moving either session (mode='promote'). When mode is omitted, assigns if vacant or promotes if a coordinator already exists.",
    family: "projects",
    effect: "write",
    input: object({ projectId, session: selector }, {
      mode: describe(oneOf(["coordinate", "promote"]), "Optional explicit operation mode."), revision,
    }),
    async run(account, args) {
      const { host, id: sessionId } = parseSelector(args.session, "session");
      const session = await account.session(`${host}:${sessionId}`);
      const project = await account.command("projects_coordinate", { ...args, session: session.id });
      return { project: await readBack(() => withMembers(account, project)) };
    },
  }),
  define({
    name: "projects_usage",
    description: "Read token usage for a project's member sessions without changing any session.",
    family: "projects",
    effect: "read",
    input: object({ projectId }, {
      sessions: describe(
        array(selector, 1, USAGE_BATCH), "Optional subset of up to 8 member sessions to meter. Omit to meter all members of the project.",
      ),
    }),
    async run(account, args) {
      const chosen = await resolve(account, args.sessions ?? [], "sessions");
      const usage = await account.query("projects_usage", {
        projectId: args.projectId, ...(args.sessions ? { sessions: chosen.map((session) => session.id) } : {}),
      });
      const rows = await Promise.all(usage.map(async ({ session, tokens }) => ({
        ...wireRef(chosen.find((one) => one.id === session) ?? await account.query("agents_get", { agentId: session })),
        usage: { totalTokens: tokens },
      })));
      const totalTokens = usage.reduce((sum, { tokens }) => sum + tokens, 0);
      return { projectId: args.projectId, rows, totals: { sessions: rows.length, totalTokens } };
    },
  }),
];

function fold(text: string): string {
  return text.trim().normalize("NFC").toLowerCase();
}
