// Server-sent events from text in pieces. EventSource cannot send a token, so the stream is read with fetch.
export type ServerEvent = { event: string; data: string };

export class EventParser {
  #rest = "";
  #event = "";
  #data: string[] = [];

  /** The events that this piece completes. Comments and unknown fields are skipped. */
  push(piece: string): ServerEvent[] {
    const lines = (this.#rest + piece).split("\n");
    this.#rest = lines.pop() ?? "";
    const done: ServerEvent[] = [];
    for (const raw of lines) {
      const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
      if (line === "") {
        if (this.#data.length > 0) done.push({ event: this.#event || "message", data: this.#data.join("\n") });
        this.#event = "";
        this.#data = [];
        continue;
      }
      const colon = line.indexOf(":");
      const name = colon < 0 ? line : line.slice(0, colon);
      const value = colon < 0 ? "" : line.slice(colon + 1).replace(/^ /, "");
      if (name === "event") this.#event = value;
      if (name === "data") this.#data.push(value);
    }
    return done;
  }
}
