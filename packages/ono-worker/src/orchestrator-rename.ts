// Temporary. The orchestrator was called coordinator, also in stored rows. Each account rewrites its own once.
// Remove this file, and drop the table `entries_before_rename`, once every account has done it.
import type { DurableObjectStorage } from "@cloudflare/workers-types";

const DONE = "orchestrator-rename";

type Fields = Readonly<Record<string, unknown>>;

const isFields = (value: unknown): value is Fields =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** Throws on anything unexpected. Then nothing is committed, and the version before this one still runs. */
function fields(value: unknown, what: string): Fields {
  if (!isFields(value)) throw new Error(`a stored ${what} is not an object`);
  return value;
}

/** The field keeps its place, so that the row differs in nothing else. */
const renamed = (value: Fields, from: string, to: string): Fields =>
  Object.fromEntries(Object.entries(value).map(([name, part]) => [name === from ? to : name, part]));

const withTarget = (value: Fields): Fields =>
  ({ ...value, target: renamed(fields(value.target, "target"), "coordinatorOf", "orchestratorOf") });

const withMail = (value: Fields): Fields => ({ ...value, mail: withTarget(fields(value.mail, "mail")) });

function withRole(session: Fields): Fields {
  const assignment = fields(session.assignment, "assignment");
  return assignment.role === "coordinator"
    ? { ...session, assignment: { ...assignment, role: "orchestrator" } } : session;
}

/** By field and never by text: names, instructions and prompts can have the word in them. */
const CONVERSIONS: ReadonlyMap<string, (value: Fields) => Fields> = new Map([
  ["projects", (project: Fields) => renamed(project, "coordinator", "orchestrator")],
  ["sessions", withRole],
  ["supervisions", withTarget],
  ["mailbox", withTarget],
  ["inFlight", withMail],
  ["unresolved", withMail],
  ["retained", withMail],
]);

/**
 * All of it or nothing. Rows are updated in place, since their positions are the order of the mail. The old ones
 * stay in a second table, from which a later version can repair a wrong conversion: the version before this one
 * cannot read the new rows.
 */
export function renameCoordinator(storage: DurableObjectStorage): void {
  const { sql } = storage;
  if (sql.exec("SELECT value FROM meta WHERE key = ?", DONE).toArray().length > 0) return;
  storage.transactionSync(() => {
    sql.exec(`CREATE TABLE entries_before_rename (
      position INTEGER PRIMARY KEY, field TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL
    )`);
    for (const [field, convert] of CONVERSIONS) {
      sql.exec(
        "INSERT INTO entries_before_rename SELECT position, field, key, value FROM entries WHERE field = ?", field);
      const rows = sql.exec<{ position: number; value: string }>(
        "SELECT position, value FROM entries WHERE field = ?", field).toArray();
      for (const { position, value } of rows) {
        const next = JSON.stringify(convert(fields(JSON.parse(value), field)));
        if (next !== value) sql.exec("UPDATE entries SET value = ? WHERE position = ?", next, position);
      }
    }
    sql.exec("INSERT INTO meta (key, value) VALUES (?, ?)", DONE, "done");
  });
}
