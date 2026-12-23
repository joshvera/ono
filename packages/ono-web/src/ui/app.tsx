import { useCallback, useState } from "react";
import { ConnectForm } from "#ui/connect-form";
import { Viewer } from "#ui/viewer";
import type { Refusal } from "#web/connection";
import { loadCredentials, storeCredentials } from "#web/settings";
import type { Credentials } from "#web/settings";

const storage = () => sessionStorage;

export function App() {
  const [credentials, setCredentials] = useState(() => loadCredentials(storage));
  const [last, setLast] = useState<{ endpoint: string; refusal: Refusal | null } | null>(null);

  const connect = (next: Credentials) => {
    storeCredentials(storage, next);
    setCredentials(next);
  };
  /** Forgets the token, but not the address. */
  const leave = useCallback((endpoint: string, refusal: Refusal | null) => {
    storeCredentials(storage, null);
    setLast({ endpoint, refusal });
    setCredentials(null);
  }, []);

  if (!credentials) {
    return <ConnectForm endpoint={last?.endpoint ?? location.origin} refusal={last?.refusal ?? null} onConnect={connect} />;
  }
  return <Viewer credentials={credentials} onLeave={leave} />;
}
