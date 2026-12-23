import type { Host } from "ono-otp/contract";
import type { Account } from "#src/account";
import { invalid, ToolFailure } from "#src/errors";
import { object } from "#src/schema";
import { define } from "#src/tool";

export const hostTools = [
  define({
    name: "hosts_list",
    description: "List every machine on this account, whether it is online, and its file://<host>/ workspace prefix for agents_create.",
    family: "agents",
    effect: "read",
    input: object({}),
    async run(account) {
      const hosts = await account.hosts();
      return {
        hosts: hosts.map(({ id, online }) => ({ name: id, hostId: id, online, workspacePrefix: `file://${id}/` })),
      };
    },
  }),
];

function unavailable(reason: string): ToolFailure {
  return new ToolFailure({ type: "contract", error: { code: "unavailable", reason } });
}

function unknown(id: string): ToolFailure {
  return new ToolFailure({ type: "contract", error: { code: "not_found", resource: "host", id } });
}

// For a call that needs a machine now: the named one, or the only one online.
export async function onlineHost(account: Account, named: string | undefined): Promise<Host> {
  const hosts = await account.hosts();
  if (named !== undefined) {
    const host = hosts.find(({ id }) => id === named);
    if (!host) throw unknown(named);
    if (!host.online) throw unavailable(`Machine "${named}" is currently offline.`);
    return host;
  }
  const [only, ...others] = hosts.filter(({ online }) => online);
  if (!only) throw unavailable("No machine is currently online.");
  if (others.length > 0) {
    throw invalid("host", `is required (online machines: ${[only, ...others].map(({ id }) => id).join(", ")})`);
  }
  return only;
}

// Accepts Axo's spellings: file://<host>/<path>, file://<host>:/<path>, <host>:/<path>, <host> and /<path>.
export async function parseWorkspace(account: Account, raw: string): Promise<string> {
  const text = raw.trim();
  if (text.startsWith("/")) return text;
  const match = /^file:/i.test(text)
    ? /^file:\/\/([^/:]+)(?::?(\/.*))?$/i.exec(text)
    : /^([^/:]+)(?::(\/.*)?)?$/.exec(text);
  const host = match?.[1];
  if (!match || host === undefined) throw invalid("workspace", "must be file://<host>/<path> or an absolute path");
  const hosts = await account.hosts();
  if (!hosts.some(({ id }) => id === host)) throw unknown(host);
  return `file://${host}${(match[2] ?? "").replace(/^\/+/, "/")}`;
}
