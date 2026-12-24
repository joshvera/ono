// The shipped Worker with a clock that runs faster, and an alarm that a test can break. workerd's own alarm still
// calls at the time that it was given.
import { env } from "cloudflare:workers";
import worker, { Account as Shipped } from "../../src/index.ts";

const { start, speed } = JSON.parse(env.CLOCK);
const real = Date.now.bind(Date);
Date.now = () => Math.floor(start + (real() - start) * speed);
const realTime = at => Math.ceil(start + (at - start) / speed);

export class Account extends Shipped {
  #failures = 0;
  #lastPing = null;

  constructor(ctx, bindings) {
    const { storage } = ctx;
    const setAlarm = storage.setAlarm.bind(storage);
    storage.setAlarm = at => setAlarm(realTime(at));
    // Ninety seconds are soon over. The host is taken to have sent its ping, until a test stops that.
    ctx.getWebSocketAutoResponseTimestamp = () => new Date(this.#lastPing ?? Date.now());
    super(ctx, bindings);
  }

  async alarm() {
    const { storage } = this.ctx;
    if (this.#failures > 0) {
      this.#failures -= 1;
      storage.transactionSync = () => { throw new Error("the disk is full"); };
    }
    try {
      await super.alarm();
    } finally {
      delete storage.transactionSync;
    }
  }

  /** How it is once the runtime has given up on an alarm. */
  loseAlarm() { return this.ctx.storage.deleteAlarm(); }
  failAlarms(count) { this.#failures = count; }
  /** As when a laptop goes to sleep: the socket stays open. */
  stopPings() { this.#lastPing = Date.now(); }
}

export default {
  ...worker,
  async fetch(request, bindings, ctx) {
    const [, call, argument] = /^\/test\/(loseAlarm|failAlarms|stopPings)\/(\d+)$/.exec(new URL(request.url).pathname) ?? [];
    if (call === undefined) return worker.fetch(request, bindings, ctx);
    await bindings.ACCOUNTS.get(bindings.ACCOUNTS.idFromName("vera"))[call](Number(argument));
    return new Response();
  },
};
