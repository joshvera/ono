// The label of a tab, made from its agent's name and emoji, and read back after a person has changed it.
// The label of what was read is the same label, so ono corrects what somebody has typed in Rex in one case only: the emoji is missing.
import type { Session } from "./contract";

type Named = Pick<Session, "name" | "emoji">;

/** What Rex takes, in code points. */
const LABEL_MAX = 128;
/** Like the tools' input, in code points. */
const EMOJI_MAX = 16;

const graphemes = new Intl.Segmenter("en", { granularity: "grapheme" });
/** Not a literal, which TypeScript would only allow in a build for ES2024. */
const isEmoji = new RegExp("^\\p{RGI_Emoji}$", "v");
const lengthOf = (text: string) => [...text].length;

/** Rex refuses control characters, and nothing outside JavaScript can hold half a surrogate pair. */
const clean = (text: string) => text.replace(/[\p{Cc}\p{Cs}]/gu, " ").trim();

/** null for an agent without a name. Its tab keeps the default that Rex gave it. */
export function labelOf({ name, emoji }: Named): string | null {
  const label = clean(`${emoji} ${name}`);
  if (label === "") return null;
  return lengthOf(label) <= LABEL_MAX ? label : cut(label, clean(emoji));
}

/** Between two graphemes, so that a family stays whole or goes. The space after the emoji stays, or it would read as another label. */
function cut(label: string, emoji: string): string {
  let kept = "";
  let length = 0;
  for (const { segment } of graphemes.segment(label)) {
    length += lengthOf(segment);
    if (length > LABEL_MAX - 1) break;
    kept += segment;
  }
  const end = kept.trimEnd();
  return end !== "" && end === emoji ? `${end} …` : `${end}…`;
}

/** The emoji that a label starts with, or none. */
function emojiOf(label: string): string {
  const [first] = graphemes.segment(label);
  const emoji = first?.segment ?? "";
  return lengthOf(emoji) <= EMOJI_MAX && isEmoji.test(emoji) ? emoji : "";
}

/** An emoji counts only in front of a space and something else. Otherwise all of it is the name. */
export function readLabel(label: string | null): Named {
  if (label === null) return { name: "", emoji: "" };
  const emoji = emojiOf(label);
  const rest = label.slice(emoji.length);
  return emoji !== "" && /^ \S/.test(rest) ? { name: rest.slice(1), emoji } : { name: label, emoji: "" };
}

/** What follows an emoji that stands alone at the start of a label, or null if it does not. */
const after = (emoji: string, label: string) => label === emoji ? "" : label.startsWith(`${emoji} `) ? label.slice(emoji.length).trim() : null;
/** A heart can be drawn as text or in color. A person may type the plain one for that of the agent. */
const undrawn = (text: string) => text.replaceAll("\u{fe0f}", "");

/**
 * What an agent is called after a person has renamed its tab. A name without an emoji leaves the agent the one it has, and labelOf puts that
 * back on the tab. Only a cleared label takes it away. The tools take any short text for an emoji, so the agent's own is looked for first.
 */
export function readRename(label: string | null, { emoji: kept }: Named): Named {
  const shown = clean(kept);
  if (label === null || shown === "") return readLabel(label);
  const name = after(shown, label);
  if (name !== null) return { name, emoji: kept };
  const emoji = emojiOf(label);
  if (emoji !== "") return { name: label.slice(emoji.length).trim(), emoji };
  return { name: after(undrawn(shown), label) ?? label, emoji: kept };
}
