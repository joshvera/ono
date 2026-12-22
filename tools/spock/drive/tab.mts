import type { Delivery, DeliveryResult } from "../../../packages/ono-otp/src/generated/event.ts";

const first: Delivery = { message: "m", session: "s", attempt: "a", text: "hello" };
const second: Delivery = { ...first, attempt: "b" };

type Fault = "--ignore-receipt" | "--paste-twice" | undefined;

export class Tab {
  private readonly fault: Fault;

  constructor(fault: Fault) {
    this.fault = fault;
  }

  private receipt: Delivery | undefined;
  private answer: DeliveryResult | undefined;
  private pastes = 0;

  private deliver(input: Delivery): DeliveryResult {
    if (this.receipt) {
      if (this.fault !== "--ignore-receipt" && this.receipt.attempt === input.attempt) {
        if (this.fault === "--paste-twice") this.pastes++;
        return { type: "delivered" };
      }
      return { type: "busy", state: "submitted" };
    }
    this.receipt = input;
    this.pastes++;
    return { type: "delivered" };
  }

  step(action: string) {
    // The protocol distinguishes first call from retry even with identical arguments.
    if (action === "Tab::deliver" && this.receipt) return "refused";
    if (action !== "Tab::deliver" && !this.receipt) return "refused";
    switch (action) {
      case "Tab::deliver":
      case "Tab::retry":
        this.answer = this.deliver(first);
        break;
      case "Tab::second":
        this.answer = this.deliver(second);
        break;
      default:
        throw new Error(action);
    }
    return "took";
  }

  snapshot() {
    return {
      receipt: Boolean(this.receipt),
      delivered: this.answer?.type === "delivered",
      busy: this.answer?.type === "busy",
      pastes: this.pastes,
    };
  }
}
