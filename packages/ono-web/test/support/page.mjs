// The built viewer in a page, talking to the real worker of ono-worker's tests as a browser would.
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { JSDOM, VirtualConsole } from "jsdom";
import { build } from "../../build.mjs";
import { eventually, tokenOf, WEB } from "../../../ono-worker/test/support/worker.mjs";

/** Where ono-web finds its worker by itself, with Cloudflare Access in front of both. */
export const PRODUCTION = { web: "https://ono.joshvera.dev", endpoint: "https://ono-api.joshvera.dev" };
/** What the dashboard leaves public there. */
const isPublic = pathname => pathname === "/mcp" || pathname.startsWith("/api/hosts/");

const outdir = await mkdtemp(join(tmpdir(), "ono-web-"));
export const files = await build(outdir);
export const html = await readFile(join(outdir, "index.html"), "utf8");
export const script = await readFile(join(outdir, "assets", files.find(({ file }) => file.endsWith(".js")).file), "utf8");
await rm(outdir, { recursive: true });

export const ENDPOINT = "https://ono.test";
export const VIEWER = tokenOf("vera", "viewer");

export class Page {
  /** Milliseconds that have passed for this page beyond the real ones. */
  ahead = 0;
  /** How far its time of day was corrected, with no time passing. */
  corrected = 0;
  isOffline = false;
  /** The JWT of whoever is signed in to Cloudflare Access in this browser. */
  jwt = null;
  /** Whether the browser also has the cookie for the worker's own address. */
  hasWorkerCookie = true;
  /** Everything that the page logged, and every request it made. */
  logged = [];
  requests = [];

  static async open(t, cloud, { path = "/projects", token = VIEWER, isStorageBlocked = false, web = WEB, jwt = null, hasWorkerCookie = true, ahead = 0 } = {}) {
    const page = new Page();
    Object.assign(page, { jwt, hasWorkerCookie, ahead });
    const virtualConsole = new VirtualConsole();
    for (const kind of ["log", "info", "warn", "error", "debug", "jsdomError"]) {
      virtualConsole.on(kind, (...args) => page.logged.push([kind, ...args.map(String)].join(" ")));
    }
    page.dom = new JSDOM(html.replace(/<script.*<\/script>/, ""), {
      url: web + path, runScripts: "outside-only", pretendToBeVisual: true, virtualConsole,
    });
    const { window } = page.dom;
    // What browsers have and jsdom does not.
    Object.assign(window, { AbortController, AbortSignal, TextDecoder, TextEncoder, URL, fetch: page.#fetch(cloud, web) });
    window.Date.now = () => Date.now() + page.ahead + page.corrected;
    Object.defineProperty(window, "performance", { value: { now: () => performance.now() + page.ahead } });
    if (isStorageBlocked) {
      Object.defineProperty(window, "sessionStorage", { get() { throw new window.DOMException("blocked", "SecurityError"); } });
    } else if (token) window.sessionStorage.setItem("ono-web.credentials", JSON.stringify({ endpoint: ENDPOINT, token }));
    window.eval(`(() => {${script}\n})()`);
    t.after(() => window.close());
    return page;
  }

  /**
   * With the browser's rules for another origin: a preflight, and no answer without permission to read it. And with
   * Cloudflare Access where it stands. The worker always hears the one web origin that it was started with.
   */
  #fetch(cloud, web) {
    return async (url, init) => {
      if (this.isOffline) throw new TypeError("Failed to fetch");
      const { origin, pathname, search } = new URL(url, web);
      if (origin === web) return new Response(null, { status: web === PRODUCTION.web && !this.jwt ? 401 : 200 });
      const isGated = origin === PRODUCTION.endpoint;
      if (origin !== ENDPOINT && !isGated) throw new TypeError(`unexpected request to ${origin}`);
      this.requests.push({
        path: pathname + search, method: init.method ?? "GET", body: init.body && JSON.parse(init.body), signal: init.signal,
      });
      const preflight = await cloud.fetch(pathname, { method: "OPTIONS", headers: { origin: WEB } });
      const allowed = preflight.headers.get("access-control-allow-headers")?.split(", ") ?? [];
      if (!preflight.ok || !Object.keys(init.headers).every(name => allowed.includes(name))) throw new TypeError("Failed to fetch");
      const { method, body, signal, credentials } = init;
      const jwt = credentials === "include" && this.hasWorkerCookie ? this.jwt : null;
      // Access answers with its login page, which this origin may not read.
      if (isGated && !isPublic(pathname) && !jwt) throw new TypeError("Failed to fetch");
      const access = {
        ...(jwt ? { cookie: `CF_Authorization=${jwt}` } : {}), ...(jwt && isGated && !isPublic(pathname) ? { "cf-access-jwt-assertion": jwt } : {}),
      };
      const response = await cloud.fetch(pathname, { method, body, signal, headers: { ...init.headers, ...access, origin: WEB } });
      if (response.headers.get("access-control-allow-origin") !== WEB) throw new TypeError("Failed to fetch");
      if (credentials === "include" && response.headers.get("access-control-allow-credentials") !== "true") throw new TypeError("Failed to fetch");
      return response;
    };
  }

  get document() { return this.dom.window.document; }
  get text() { return this.document.body.textContent; }

  /** Waits until the page says this. */
  shows(what) {
    return eventually(() => (what instanceof RegExp ? what.test(this.text) : this.text.includes(what)), `the page to show ${what}; it shows: ${this.text}`);
  }
  hides(what) {
    return eventually(() => !this.text.includes(what), `the page to stop showing ${what}`);
  }

  row(text) {
    return [...this.document.querySelectorAll("[data-row]")].find(row => row.textContent.includes(text)) ?? null;
  }

  /** The button or link that starts with this label, whatever its shortcut. */
  find(label, within = this.document) {
    return [...within.querySelectorAll("button, a")].find(({ textContent }) => textContent.startsWith(label)) ?? null;
  }

  async press(label, within) {
    const button = await eventually(() => {
      const found = this.find(label, within?.() ?? this.document);
      return found && !found.disabled && found;
    }, `an enabled button ${label}`);
    button.click();
  }

  key(key, target = this.document.activeElement) {
    target.dispatchEvent(new this.dom.window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  }

  type(input, value) {
    const { window } = this.dom;
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value").set.call(input, value);
    input.dispatchEvent(new window.Event(input.localName === "select" ? "change" : "input", { bubbles: true }));
  }
}
