// ono-web as build:local bundles it, in a browser with cookies and passkeys, talking to the local worker that serves it.
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { JSDOM, VirtualConsole } from "jsdom";
import { Authenticator } from "../../../ono-worker/test/support/authenticator.mjs";
import { Local } from "../../../ono-worker/test/support/local.mjs";
import { Page } from "./page.mjs";

/** What build:local embeds. */
export async function localFiles() {
  const files = JSON.parse(await readFile(join(Local.directory, "web.json"), "utf8"));
  const script = Object.keys(files).find(path => path.endsWith(".js"));
  return { html: files["/index.html"].body, script: files[script].body };
}

/** What outlives a page: cookies by name, storage, and passkeys. Several pages of it are several tabs. */
export class Browser {
  cookies = new Map();
  stored = {};
  passkeys = [];
  /** The person presses Cancel in the browser's dialog. */
  cancels = false;
  /** The options of every dialog. */
  dialogs = [];
}

export class LocalPage extends Page {
  copied = null;

  static async open(t, local, browser, { path = "/projects" } = {}) {
    const page = new LocalPage();
    page.browser = browser;
    const { html, script } = await localFiles();
    const virtualConsole = new VirtualConsole();
    for (const kind of ["log", "info", "warn", "error", "debug", "jsdomError"]) {
      virtualConsole.on(kind, (...args) => page.logged.push([kind, ...args.map(String)].join(" ")));
    }
    page.dom = new JSDOM(html.replace(/<script.*<\/script>/, ""), {
      url: local.origin + path, runScripts: "outside-only", pretendToBeVisual: true, virtualConsole,
    });
    const { window } = page.dom;
    Object.assign(window, { AbortController, AbortSignal, TextDecoder, TextEncoder, URL, fetch: page.#fetch(local) });
    Object.defineProperty(window, "performance", { value: { now: () => performance.now() } });
    Object.defineProperty(window.navigator, "clipboard", { value: { writeText: async text => { page.copied = text; } } });
    page.#addPasskeys(window);
    for (const [key, value] of Object.entries(browser.stored)) window.localStorage.setItem(key, value);
    window.eval(`(() => {${script}\n})()`);
    t.after(() => window.close());
    return page;
  }

  /** Leaves its storage to the next page of this browser. */
  close() {
    this.browser.stored = { ...this.dom.window.localStorage };
    this.dom.window.close();
  }

  /** What another tab wrote to the storage that all tabs share. */
  hears(key, value) {
    const { localStorage, StorageEvent } = this.dom.window;
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
    this.dom.window.dispatchEvent(new StorageEvent("storage", { key, newValue: value }));
  }

  #fetch(local) {
    return async (url, { headers = {}, ...init } = {}) => {
      if (this.isOffline) throw new TypeError("Failed to fetch");
      const { origin, pathname } = new URL(url);
      if (origin !== local.origin) throw new TypeError(`unexpected request to ${origin}`);
      const { cookies } = this.browser;
      const cookie = [...cookies].map(pair => pair.join("=")).join("; ");
      this.requests.push({ path: pathname, method: init.method ?? "GET", headers, credentials: init.credentials });
      const response = await fetch(url, { ...init, headers: {
        ...headers, ...(init.method === "POST" ? { origin } : {}), ...(cookie && init.credentials === "same-origin" ? { cookie } : {}),
      } });
      for (const line of response.headers.getSetCookie()) {
        const [, name, value] = /^([^=]+)=([^;]*)/.exec(line);
        if (/Max-Age=0/.test(line)) cookies.delete(name);
        else cookies.set(name, value);
      }
      return response;
    };
  }

  /** As browsers do it for localhost. jsdom has none of this. */
  #addPasskeys(window) {
    const { browser } = this;
    class PublicKeyCredential { constructor(id, response) { Object.assign(this, { id, response }); } }
    class AuthenticatorAttestationResponse { constructor(more) { Object.assign(this, more); } }
    class AuthenticatorAssertionResponse { constructor(more) { Object.assign(this, more); } }
    const text = bytes => Buffer.from(bytes).toString("base64url");
    const bytes = source => new Uint8Array(Buffer.from(source, "base64url")).buffer;
    const has = list => browser.passkeys.find(({ entry }) => list.some(({ id }) => text(id) === entry.id));
    const refuse = name => { throw new window.DOMException("refused", name); };
    const dialog = (publicKey, rpId) => {
      browser.dialogs.push(publicKey);
      if (rpId !== window.location.hostname) refuse("SecurityError");
    };
    Object.assign(window, { PublicKeyCredential, AuthenticatorAttestationResponse, AuthenticatorAssertionResponse });
    Object.defineProperty(window.navigator, "credentials", { value: {
      create: async ({ publicKey }) => {
        dialog(publicKey, publicKey.rp.id);
        if (has(publicKey.excludeCredentials)) refuse("InvalidStateError");
        if (browser.cancels) refuse("NotAllowedError");
        const passkey = new Authenticator(window.location.origin);
        browser.passkeys.push(passkey);
        return new PublicKeyCredential(passkey.entry.id, new AuthenticatorAttestationResponse({
          getPublicKey: () => bytes(passkey.entry.publicKey), getPublicKeyAlgorithm: () => publicKey.pubKeyCredParams[0].alg,
        }));
      },
      get: async ({ publicKey }) => {
        dialog(publicKey, publicKey.rpId);
        const passkey = has(publicKey.allowCredentials);
        if (!passkey || browser.cancels) refuse("NotAllowedError");
        const { response } = passkey.assert(text(publicKey.challenge));
        return new PublicKeyCredential(passkey.entry.id, new AuthenticatorAssertionResponse(
          Object.fromEntries(Object.entries(response).map(([name, value]) => [name, bytes(value)]))));
      },
    } });
  }
}
