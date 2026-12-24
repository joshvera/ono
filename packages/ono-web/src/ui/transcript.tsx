// What was said in a session. Its machine reads it when the page opens and when a person asks again. It is
// kept here only, apart from the view, and nothing else on the page waits for it.
import { useEffect, useRef, useState } from "react";
import { useLive } from "#ui/live";
import { Empty } from "#ui/parts";
import type { TranscriptItem } from "#web/api";

type Shown = { items: readonly TranscriptItem[]; older: string | null; isPartial: boolean };

const WHO = { user: "Prompt", assistant: "Agent" };
const TOOL = { ok: "done", error: "failed", unknown: "no result seen" };

export function Transcript({ agentId }: { agentId: string }) {
  const { api } = useLive();
  const [shown, setShown] = useState<Shown | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [isReading, setReading] = useState(false);
  /** Counts the reads. Only the last one may change what is shown. */
  const latest = useRef(0);

  const read = async (cursor: string | null) => {
    const own = ++latest.current;
    setReading(true);
    const page = await api.transcript(agentId, cursor);
    if (own !== latest.current) return;
    setReading(false);
    if (page.type !== "page") {
      setProblem(page.type === "refused" ? page.message : "No answer from the worker. Try again.");
      return;
    }
    setProblem(null);
    const { items, older, isPartial } = page;
    setShown(before => cursor === null || before === null ? { items, older, isPartial }
      : { items: [...items, ...before.items], older, isPartial: isPartial || before.isPartial });
  };

  useEffect(() => {
    void read(null);
    return () => { latest.current += 1; };
  }, [agentId, api]);

  const older = shown?.older ?? null;
  return (
    <section aria-label="Transcript" aria-busy={isReading}>
      <h3>Transcript</h3>
      <div className="buttons">
        <button disabled={isReading} onClick={() => void read(null)}>Refresh</button>
        {older !== null && <button disabled={isReading} onClick={() => void read(older)}>Load older</button>}
        {isReading && <span className="hint" role="status">Reading…</span>}
      </div>
      {problem !== null && <p className="problem" role="alert">{problem}</p>}
      {shown?.isPartial && <p className="hint">Something is missing here. The agent's tab has all of it.</p>}
      {shown?.items.length === 0 && <Empty>Nothing has been said yet.</Empty>}
      {shown !== null && shown.items.length > 0 && (
        <ol className="transcript">{shown.items.map(item => <Item key={item.id} item={item} />)}</ol>
      )}
    </section>
  );
}

function Item({ item }: { item: TranscriptItem }) {
  if (item.kind === "tool") {
    return <li data-kind="tool"><span className="hint">Tool</span> <code>{item.name}</code> <span className="hint">{TOOL[item.status]}</span></li>;
  }
  return (
    <li data-kind={item.kind}>
      <strong>{WHO[item.kind]}</strong>
      <p className="message">{item.text}</p>
      {item.isCut && <p className="hint">This is only a part of the text.</p>}
    </li>
  );
}
