import { useCallback, useState } from "react";
import { ConnectForm } from "#ui/connect-form";
import { Viewer } from "#ui/viewer";
import type { Refusal } from "#web/connection";
import { defaultCredentials, loadCredentials, storeCredentials } from "#web/settings";
import type { Credentials } from "#web/settings";

const storage = () => sessionStorage;

export function App() {
  const [credentials, setCredentials] = useState(() => loadCredentials(storage) ?? defaultCredentials(location.origin));
  const [last, setLast] = useState<{ credentials: Credentials; refusal: Refusal | null } | null>(null);

  const connect = (next: Credentials) => {
    storeCredentials(storage, next);
    setCredentials(next);
  };
  /** Forgets the token, but not the address. */
  const leave = useCallback((left: Credentials, refusal: Refusal | null) => {
    // Without a token there is no secret to forget, and whoever comes back from signing in goes straight on.
    if (left.token !== null || refusal === null) storeCredentials(storage, null);
    setLast({ credentials: left, refusal });
    setCredentials(null);
  }, []);

  if (!credentials) {
    const { endpoint, token } = last?.credentials ?? defaultCredentials(location.origin) ?? { endpoint: location.origin, token: null };
    return <ConnectForm endpoint={endpoint} by={token === null ? "session" : "token"} refusal={last?.refusal ?? null} onConnect={connect} />;
  }
  return <Viewer credentials={credentials} onLeave={leave} />;
}
