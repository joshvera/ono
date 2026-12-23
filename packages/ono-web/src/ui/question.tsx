import { useState } from "react";
import type { FormEvent } from "react";
import type { QuestionView } from "ono-worker/view";
import { useLive } from "#ui/live";
import { Ago, Row, SessionLink } from "#ui/parts";
import type { Answer, Outcome } from "#web/api";
import { collect, inputName, parseForm } from "#web/form";
import type { Field } from "#web/form";

const isSafe = (url: string) => URL.parse(url)?.protocol === "https:";

export function Question({ question }: { question: QuestionView }) {
  const { view, isLive, api } = useLive();
  const [state, setState] = useState<"open" | "sending" | Outcome["type"]>("open");
  const [problem, setProblem] = useState<string | null>(null);
  const fields = question.mode === "form" ? parseForm(question.requestedSchema) : [];
  const asker = view.sessions.find(({ id }) => id === question.session);

  const send = async (answer: Answer) => {
    setProblem(null);
    setState("sending");
    const outcome = await api.answer(question.request, answer);
    setState(outcome.type);
    if (outcome.type === "refused") setProblem(outcome.message);
    if (outcome.type === "unknown") setProblem("No answer from the worker. If this is still listed, you can try again.");
  };
  const accept = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!fields) return;
    const collected = collect(fields, new FormData(event.currentTarget));
    if (!collected.ok) return setProblem(collected.reason);
    void send(fields.length === 0 ? { action: "accept" } : { action: "accept", content: collected.content });
  };

  const isBusy = !isLive || state === "sending" || state === "done";
  return (
    <Row tone="alert" label={question.title ?? "Question"}>
      <div className="line">
        {question.title && <strong>{question.title}</strong>}
        {asker ? <SessionLink agentId={asker.agentId} /> : <span>{question.host}</span>}
        <span>asked <Ago at={question.askedAt} /></span>
      </div>
      <p className="question">{question.message}</p>
      <form onSubmit={accept}>
        {question.mode === "url" && (isSafe(question.url)
          ? <p><a href={question.url} target="_blank" rel="noopener noreferrer">{question.url}</a></p>
          : <p className="problem">This address is not https, so it is not a link: <code>{question.url}</code></p>)}
        {fields === null && <p className="problem">This viewer cannot show this form. Answer it on {question.host}, or decline.</p>}
        {fields?.map((field, index) => <Input key={field.name} field={field} name={inputName(index)} />)}
        {problem && <p className="problem" role="alert">{problem}</p>}
        <div className="buttons">
          {fields && <button className="primary" disabled={isBusy}>{fields.length === 0 ? "Accept" : "Send"}</button>}
          <button type="button" disabled={isBusy} onClick={() => void send({ action: "decline" })}>Decline</button>
          {!isLive && <span className="hint">Waits for the connection.</span>}
          {(state === "sending" || state === "done") && <span className="hint" role="status">{state === "done" ? "Sent." : "Sending…"}</span>}
        </div>
      </form>
    </Row>
  );
}

function Input({ field, name }: { field: Field; name: string }) {
  const { label, help, required } = field;
  const hint = help && <span className="hint">{help}</span>;
  const title = <span>{label}{!required && <span className="hint"> (optional)</span>}</span>;
  switch (field.kind) {
    case "boolean":
      return <label className="check"><input type="checkbox" name={name} defaultChecked={field.initial} />{label}{hint}</label>;
    case "choices":
      return (
        <fieldset><legend>{title}</legend>{hint}
          {field.options.map(({ value, label }) => (
            <label key={value} className="check">
              <input type="checkbox" name={name} value={value} defaultChecked={field.initial.includes(value)} />{label}
            </label>
          ))}
        </fieldset>
      );
    case "choice":
      return (
        <label>{title}
          <select name={name} required={required} defaultValue={field.initial}>
            <option value="">Choose…</option>
            {field.options.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}
          </select>{hint}
        </label>
      );
    case "number":
      return (
        <label>{title}
          <input type="number" name={name} required={required} step={field.step} min={field.min} max={field.max} defaultValue={field.initial} />{hint}
        </label>
      );
    case "text":
      return (
        <label>{title}
          <input type={field.input} name={name} required={required} minLength={field.min} maxLength={field.max} defaultValue={field.initial} />{hint}
        </label>
      );
  }
}
