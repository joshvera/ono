// The workspace compiles against the DOM library. This adds the few workerd globals used here;
// loading all of @cloudflare/workers-types would redeclare Request and Response for every package.
import type * as workers from "@cloudflare/workers-types";

declare global {
  interface ResponseInit {
    webSocket?: workers.WebSocket;
  }
  const WebSocketPair: typeof workers.WebSocketPair;
  const WebSocketRequestResponsePair: typeof workers.WebSocketRequestResponsePair;
}
