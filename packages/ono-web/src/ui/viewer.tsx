import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { Deliveries } from "#ui/deliveries";
import { Inbox } from "#ui/inbox";
import { KEYS, useKeys } from "#ui/keys";
import { LinkStatus } from "#ui/link-status";
import { LiveProvider, useNow } from "#ui/live";
import { Projects } from "#ui/projects";
import { Link, useRoute } from "#ui/router";
import { Sessions } from "#ui/sessions";
import { Tabs } from "#ui/tabs";
import { Api } from "#web/api";
import { countAttention } from "#web/attention";
import { asOf, Connection } from "#web/connection";
import type { Refusal } from "#web/connection";
import { pathOf, SECTIONS } from "#web/route";
import type { Route, Section } from "#web/route";
import { isLocal } from "#web/settings";
import type { Access } from "#web/settings";

const TITLES: Record<Section, string> = {
  projects: "Projects", sessions: "Sessions", deliveries: "Deliveries", tabs: "Tabs", inbox: "Inbox",
};

type Props<A extends Access> = { credentials: A; onLeave: (credentials: A, refusal: Refusal | null) => void };

export function Viewer<A extends Access>({ credentials, onLeave }: Props<A>) {
  const [connection] = useState(() => new Connection(credentials));
  // A passkey's session ends after hours, and an open stream does not notice. The first decision after that does.
  const [api] = useState(() => new Api(credentials, undefined, isLocal(credentials) ? () => onLeave(credentials, "unauthorized") : undefined));
  const snapshot = useSyncExternalStore(connection.subscribe, connection.snapshot);
  const now = asOf(snapshot, useNow());
  const route = useRoute();
  const [isHelpOpen, setHelpOpen] = useState(false);
  useKeys(useCallback(open => setHelpOpen(before => open ?? !before), []));

  useEffect(() => {
    const wake = () => document.visibilityState === "visible" && connection.wake();
    // A page kept for the back button would hold its stream, and a browser allows only a few for each address.
    const leave = () => connection.stop();
    const enter = () => connection.start();
    connection.start();
    addEventListener("pagehide", leave);
    addEventListener("pageshow", enter);
    addEventListener("online", wake);
    document.addEventListener("visibilitychange", wake);
    return () => {
      removeEventListener("pagehide", leave);
      removeEventListener("pageshow", enter);
      removeEventListener("online", wake);
      document.removeEventListener("visibilitychange", wake);
      connection.stop();
    };
  }, [connection]);

  const { link, view, seen } = snapshot;
  const refusal = link.type === "refused" ? link.refusal : null;
  useEffect(() => {
    if (refusal) onLeave(credentials, refusal);
  }, [refusal, credentials, onLeave]);

  const counts = view && countAttention(view, seen, now);
  const total = counts ? Object.values(counts).reduce((sum, count) => sum + count, 0) : 0;
  useEffect(() => {
    document.title = `${total > 0 ? `(${total}) ` : ""}${TITLES[route.section]} · ono`;
  }, [total, route.section]);

  return (
    <div className="viewer">
      <nav aria-label="Sections">
        {SECTIONS.map(section => {
          const count = counts?.[section] ?? 0;
          return (
            <Link key={section} to={pathOf(section)} aria-current={section === route.section ? "page" : undefined}>
              {TITLES[section]}{count > 0 && <b aria-label={`${count} need you`}>{count}</b>}
            </Link>
          );
        })}
      </nav>
      <LinkStatus snapshot={snapshot} credentials={credentials} onRetry={() => connection.wake()}
        onLeave={() => onLeave(credentials, null)} />
      <main data-section={route.section}>
        {view ? (
          <LiveProvider value={{ view, seen, now, isLive: link.type === "live", api }}><Content route={route} /></LiveProvider>
        ) : <p className="empty">Waiting for the worker’s first answer.</p>}
      </main>
      {isHelpOpen && (
        <aside className="help" aria-label="Keyboard shortcuts">
          <dl>{KEYS.map(([keys, what]) => <div key={keys}><dt>{keys}</dt><dd>{what}</dd></div>)}</dl>
          <button onClick={() => setHelpOpen(false)}>Close</button>
        </aside>
      )}
    </div>
  );
}

function Content({ route: { section, agentId } }: { route: Route }) {
  switch (section) {
    case "projects": return <Projects />;
    case "sessions": return <Sessions agentId={agentId} />;
    case "deliveries": return <Deliveries />;
    case "tabs": return <Tabs />;
    case "inbox": return <Inbox />;
  }
}
