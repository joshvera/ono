import { useCallback, useEffect, useState } from "react";
import { SignInForm } from "#ui/sign-in-form";
import { Viewer } from "#ui/viewer";
import type { Refusal } from "#web/connection";
import { loadSession, SESSION_KEY, signOut, storeSession } from "#web/passkey";
import type { LocalSession } from "#web/settings";

const storage = () => localStorage;

/** ono-web as a local worker serves it: one worker, at this page's own address, and a passkey to get in. */
export function LocalApp() {
  const [session, setSession] = useState(() => loadSession(storage));
  const [hasEnded, setHasEnded] = useState(false);

  // Another tab signed in or out. The cookie is already the new one here too.
  useEffect(() => {
    const follow = ({ key }: StorageEvent) => {
      if (key !== SESSION_KEY && key !== null) return;
      setHasEnded(false);
      setSession(loadSession(storage));
    };
    addEventListener("storage", follow);
    return () => removeEventListener("storage", follow);
  }, []);

  const enter = (next: LocalSession) => {
    storeSession(storage, next);
    setHasEnded(false);
    setSession(next);
  };
  const leave = useCallback((left: LocalSession, refusal: Refusal | null) => {
    if (refusal === null) void signOut(left);
    const stored = loadSession(storage);
    // An old session was refused, and another tab has a new one.
    if (refusal !== null && stored !== null && stored.key !== left.key) return setSession(stored);
    storeSession(storage, null);
    setHasEnded(refusal !== null);
    setSession(null);
  }, []);

  if (!session) return <SignInForm hasEnded={hasEnded} onSignedIn={enter} />;
  return <Viewer key={session.key} credentials={session} onLeave={leave} />;
}
