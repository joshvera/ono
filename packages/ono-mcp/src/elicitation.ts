import { invalid } from "#src/errors";
import { checkForm } from "#src/form";
import { onlineHost } from "#src/hosts";
import { agentId, describe, integer, object, oneOf, record, string } from "#src/schema";
import type { Field } from "#src/schema";
import { define } from "#src/tool";

const MAX_WAIT_MS = 300_000;

const bounded = integer(1_000, MAX_WAIT_MS);
const timeoutMs: Field<number> = {
  schema: {
    type: "integer", anyOf: [{ const: 0 }, { minimum: 1_000, maximum: MAX_WAIT_MS }],
    description: "Set to 0 to wait until the person answers or the request is cancelled. Defaults to 300000 ms.",
  },
  issue: (value, path) => (value === 0 ? null : bounded.issue(value, path)),
  is: (value) => value === 0 || bounded.is(value),
};

function checkUrl(raw: string): string {
  const url = raw.trim();
  if (/[\s\p{Cc}]/u.test(url)) throw invalid("url", "must not contain whitespace or control characters");
  // Compare the text itself: URL.parse repairs input such as "https:host".
  const parsed = /^https:\/\/[^/?#]/.test(url) ? URL.parse(url) : null;
  if (!parsed) throw invalid("url", "must be an https:// URL with a host");
  const authority = url.slice("https://".length).split(/[/?#\\]/)[0] ?? "";
  if (authority.includes("@")) throw invalid("url", "must not embed credentials");
  return url;
}

export const elicitationTools = [
  define({
    name: "elicitation_create",
    description:
      "Ask the human a yes/no confirmation, structured form (requestedSchema), or HTTPS URL prompt on their devices (standard MCP elicitation/create request/result shape; strictly human-only).",
    family: "elicitation",
    effect: "write",
    input: object({ message: string({ min: 1, max: 4_000, notBlank: true }) }, {
      host: describe(string({ min: 1, max: 128 }), "Machine to ask on. Required when several are online and no sessionId is given."),
      sessionId: describe(agentId, "Optional session/agent ID (<host>:<sessionId>) to associate the prompt with."),
      mode: oneOf(["form", "url"]),
      requestedSchema: describe(record, 'Flat JSON Schema object of primitive fields for mode="form".'),
      url: describe(string({ min: 8, max: 2_048 }), 'Strict https:// URL for out-of-band human action (mode="url").'),
      title: string({ min: 1, max: 120 }),
      timeoutMs,
    }),
    async run(account, { host, sessionId, mode, requestedSchema, url, ...rest }) {
      if (mode === "url" && url === undefined) throw invalid("url", 'is required by mode="url"');
      if (mode === "form" && url !== undefined) throw invalid("url", 'cannot be used with mode="form"');
      if (url !== undefined && requestedSchema !== undefined) throw invalid("requestedSchema", "cannot be used with url");
      if (requestedSchema !== undefined) checkForm(requestedSchema);
      const question = url === undefined
        ? { mode: "form" as const, ...(requestedSchema ? { requestedSchema } : {}) }
        : { mode: "url" as const, url: checkUrl(url) };
      const session = sessionId === undefined ? null : await account.session(sessionId);
      const target = await onlineHost(account, session?.host ?? host);
      const answer = await account.command("elicitation_create", {
        ...rest, ...question, host: target.id, ...(session ? { sessionId: session.id } : {}),
      });
      return { action: answer.action, ...(answer.content ? { content: answer.content } : {}) };
    },
  }),
];
