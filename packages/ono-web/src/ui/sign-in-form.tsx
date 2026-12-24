import { useEffect, useState } from "react";
import type { FormEvent } from "react";
import { ask, isName, loadPending, make, signIn, storePending } from "#web/passkey";
import type { Made, Offer, Pending, SignIn } from "#web/passkey";
import type { LocalSession } from "#web/settings";

const storage = () => localStorage;
const LOOK_AGAIN_MS = 2_000;

const SIGN_IN_PROBLEMS: Record<Exclude<SignIn["type"], "signed_in">, string | null> = {
  declined: "The browser did not sign you in. Either you cancelled, it took too long, or this browser has no passkey for this page.",
  refused: "The worker did not accept this passkey. Try again.",
  unsupported: "This browser cannot use passkeys. Open this page in another one.",
  // The offer itself is shown.
  no_offer: null,
};
const MAKE_PROBLEMS: Record<Exclude<Made["type"], "made">, string> = {
  exists: "This device already has a passkey that is allowed here. Sign in with it.",
  declined: "The browser made no passkey. Either you cancelled, or it took too long.",
  unsupported: "This browser cannot make a passkey for this page.",
};

type Props = { hasEnded: boolean; onSignedIn: (session: LocalSession) => void };

export function SignInForm({ hasEnded, onSignedIn }: Props) {
  const [offer, setOffer] = useState<Offer | null>(null);
  const [pending, setPending] = useState(() => loadPending(storage));
  const [problem, setProblem] = useState(hasEnded ? "Your session has ended. Sign in again." : null);
  const [isBusy, setIsBusy] = useState(false);
  const [isAdding, setIsAdding] = useState(false);
  const [round, setRound] = useState(0);

  // Until someone can sign in here. A new passkey is allowed elsewhere, and that restarts the worker.
  useEffect(() => {
    let isOver = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const look = async () => {
      const next = await ask();
      if (isOver) return;
      setOffer(next);
      if (next.type !== "ready" || (pending && !next.ids.includes(pending.id))) timer = setTimeout(look, LOOK_AGAIN_MS);
    };
    void look();
    return () => {
      isOver = true;
      clearTimeout(timer);
    };
  }, [pending, round]);

  const wait = (next: Pending | null) => {
    storePending(storage, next);
    setPending(next);
    setIsAdding(false);
  };
  const enter = async () => {
    setIsBusy(true);
    setProblem(null);
    const result = await signIn().finally(() => setIsBusy(false));
    if (result.type === "signed_in") {
      storePending(storage, null);
      return onSignedIn(result.session);
    }
    setProblem(SIGN_IN_PROBLEMS[result.type]);
    setRound(before => before + 1);
  };
  const add = async (name: string, known: readonly string[]) => {
    setIsBusy(true);
    setProblem(null);
    const result = await make(name, known).finally(() => setIsBusy(false));
    if (result.type === "made") return wait(result.pending);
    if (result.type === "exists") setIsAdding(false);
    setProblem(MAKE_PROBLEMS[result.type]);
  };

  const ids = offer?.type === "ready" ? offer.ids : null;
  const content = () => {
    // Also while a passkey waits: allowing it may have been the mistake. It waits on once that is mended.
    if (offer?.type === "misconfigured") return (
      <p role="status">Nobody can sign in, because the worker’s list of passkeys has a mistake. The worker’s log says where.</p>
    );
    if (pending && !ids?.includes(pending.id)) return <Allow command={pending.command} onStartOver={() => wait(null)} />;
    if (ids === null) return <p role="status">{offer
      ? "Cannot reach the worker. It may be restarting, or the forward to it is closed. Trying again…" : "Looking for the worker…"}</p>;
    if (ids.length === 0 || isAdding) return (
      <NewPasskey isBusy={isBusy} onMake={name => add(name, ids)} onCancel={isAdding ? () => setIsAdding(false) : null} />
    );
    return (
      <>
        {pending && <p role="status">This browser is allowed now.</p>}
        <div className="buttons">
          <button className="primary" disabled={isBusy} onClick={enter} autoFocus>Sign in with your passkey</button>
          {!pending && <button className="plain" disabled={isBusy} onClick={() => setIsAdding(true)}>Set up this browser</button>}
        </div>
      </>
    );
  };

  return (
    <main className="connect">
      <h1>Sign in to ono</h1>
      <p>See your projects and agents, and decide what waits for you.</p>
      {problem && <p className="problem" role="alert">{problem}</p>}
      {content()}
    </main>
  );
}

type NewPasskeyProps = { isBusy: boolean; onMake: (name: string) => void; onCancel: (() => void) | null };

function NewPasskey({ isBusy, onMake, onCancel }: NewPasskeyProps) {
  const [isWrong, setIsWrong] = useState(false);
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const name = String(new FormData(event.currentTarget).get("name")).trim();
    setIsWrong(!isName(name));
    if (isName(name)) onMake(name);
  };
  return (
    <form onSubmit={submit} noValidate>
      <p>This browser needs a passkey, such as Touch ID. You make it here, and then allow it once on the computer where the worker runs.</p>
      <label>Name of this browser
        <input name="name" defaultValue="laptop" autoCapitalize="none" autoComplete="off" spellCheck={false} aria-invalid={isWrong} />
      </label>
      {isWrong && <p className="problem" role="alert">Use letters, digits, “.”, “_” or “-”, and start with a letter or a digit.</p>}
      <div className="buttons">
        <button className="primary" disabled={isBusy}>Make a passkey</button>
        {onCancel && <button type="button" className="plain" onClick={onCancel}>Cancel</button>}
      </div>
    </form>
  );
}

function Allow({ command, onStartOver }: { command: string; onStartOver: () => void }) {
  const [isCopied, setIsCopied] = useState(false);
  const copy = () => navigator.clipboard.writeText(command).then(() => setIsCopied(true), () => {});
  return (
    <>
      <p>Now allow this passkey. Run this line on the computer where the worker runs. It asks for an administrator’s password and restarts
        the worker.</p>
      <pre className="command">{command}</pre>
      <div className="buttons">
        <button className="primary" onClick={copy}>{isCopied ? "Copied" : "Copy"}</button>
        <button className="plain" onClick={onStartOver}>Start over</button>
      </div>
      <p className="hint" role="status">Waiting. This page goes on by itself. Nothing in the line is secret.</p>
    </>
  );
}
