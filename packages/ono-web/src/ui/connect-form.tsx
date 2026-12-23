import { useState } from "react";
import type { FormEvent } from "react";
import type { Refusal } from "#web/connection";
import { checkCredentials, signInUrl } from "#web/settings";
import type { Credentials } from "#web/settings";

type By = "token" | "session";
const REFUSALS: Record<By, Record<Refusal, string>> = {
  token: {
    unauthorized: "The worker does not accept this token. It may have been revoked.",
    forbidden: "This token is for something else. Use one with the role “viewer”.",
  },
  session: {
    unauthorized: "You are not signed in to Cloudflare Access, or your session has ended.",
    forbidden: "You are signed in, but this worker has no account for your email address. Its CF_ACCESS secret lists who has one.",
  },
};

type Props = { endpoint: string; by: By; refusal: Refusal | null; onConnect: (credentials: Credentials) => void };

export function ConnectForm({ endpoint, by, refusal, onConnect }: Props) {
  const [problem, setProblem] = useState<{ field: By | "endpoint"; reason: string } | null>(
    refusal && { field: by, reason: REFUSALS[by][refusal] },
  );

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const checked = checkCredentials(String(data.get("endpoint")), String(data.get("token")));
    if (checked.ok) onConnect(checked.value);
    else setProblem(checked);
  };

  return (
    <main className="connect">
      <h1>Connect to your ono worker</h1>
      <p>See your projects and agents, and decide what waits for you.</p>
      {problem?.field === "session" && (
        <>
          <p className="problem" role="alert">{problem.reason}</p>
          {refusal === "unauthorized" && <a className="button primary" href={signInUrl(endpoint)}>Sign in</a>}
        </>
      )}
      <form onSubmit={submit} noValidate>
        <label>Worker address
          <input name="endpoint" type="url" inputMode="url" defaultValue={endpoint} autoCapitalize="none" spellCheck={false}
            aria-invalid={problem?.field === "endpoint"} />
        </label>
        <label>Viewer token <span className="hint">Leave this empty to use your Cloudflare Access sign-in.</span>
          <input name="token" type="password" autoComplete="off" autoFocus aria-invalid={problem?.field === "token"} />
        </label>
        {problem && problem.field !== "session" && <p className="problem" role="alert">{problem.reason}</p>}
        <button className="primary">Connect</button>
      </form>
      <p className="hint">
        Make a token with <code>pnpm --filter ono-worker token &lt;account&gt; viewer</code>. It stays in this browser tab and
        is forgotten when you close it.
      </p>
    </main>
  );
}
