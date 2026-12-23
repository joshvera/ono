// Open elicitations. They live as long as the call that asked, so they are not stored: if the Durable
// Object goes away, so does the caller.
import type { Commands, Effect } from "ono-otp/contract";
import type { Answer } from "#worker/protocol";

type Asked = Extract<Effect, { type: "elicit" }>;
export type Question = Asked & { request: string; askedAt: number };

const DEFAULT_WAIT_MS = 300_000;

export class Questions {
  readonly #open = new Map<string, { question: Question; answer: (answer: Answer) => void }>();

  get open(): readonly Question[] {
    return [...this.#open.values()].map(({ question }) => question);
  }

  /** The first answer counts, from the host or a viewer. No answer in time is a cancel. A timeout of 0 waits. */
  ask(question: Question): Promise<Answer> {
    const { timeoutMs = DEFAULT_WAIT_MS }: Commands["elicitation_create"]["args"] = question.command.args;
    return new Promise(resolve => {
      const timer = timeoutMs === 0 ? undefined
        : setTimeout(() => this.answer(question.request, { action: "cancel" }), timeoutMs);
      this.#open.set(question.request, { question, answer: answer => {
        clearTimeout(timer);
        this.#open.delete(question.request);
        resolve(answer);
      } });
    });
  }

  /** False if nobody waits for it any more. */
  answer(request: string, answer: Answer): boolean {
    const asked = this.#open.get(request);
    asked?.answer(answer);
    return asked !== undefined;
  }
}
