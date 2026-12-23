import { useState } from "react";
import type { FormEvent } from "react";
import type { Refusal } from "#web/connection";
import { checkCredentials } from "#web/settings";
import type { Credentials } from "#web/settings";

const REFUSALS: Record<Refusal, string> = {
  unauthorized: "The worker does not accept this token. It may have been revoked.",
  forbidden: "This token is for something else. Use one with the role “viewer”.",
};

type Props = { endpoint: string; refusal: Refusal | null; onConnect: (credentials: Credentials) => void };

export function ConnectForm({ endpoint, refusal, onConnect }: Props) {
  const [problem, setProblem] = useState(refusal ? { field: "token", reason: REFUSALS[refusal] } : null);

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
      <form onSubmit={submit} noValidate>
        <label>Worker address
          <input name="endpoint" type="url" inputMode="url" defaultValue={endpoint} autoCapitalize="none" spellCheck={false}
            aria-invalid={problem?.field === "endpoint"} />
        </label>
        <label>Viewer token
          <input name="token" type="password" autoComplete="off" autoFocus aria-invalid={problem?.field === "token"} />
        </label>
        {problem && <p className="problem" role="alert">{problem.reason}</p>}
        <button className="primary">Connect</button>
      </form>
      <p className="hint">
        Make a token with <code>pnpm --filter ono-worker token &lt;account&gt; viewer</code>. It stays in this browser tab and
        is forgotten when you close it.
      </p>
    </main>
  );
}
