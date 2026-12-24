// The label of a tab, made from its agent's name and emoji, and read back after a person has changed it.
// The label of what was read is the same label, so ono never corrects what somebody has typed in Rex.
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
  return lengthOf(label) <= LABEL_MAX ? label : cut(label);
}

/** Between two graphemes, so that a family stays whole or goes. */
function cut(label: string): string {
  let kept = "";
  let length = 0;
  for (const { segment } of graphemes.segment(label)) {
    length += lengthOf(segment);
    if (length > LABEL_MAX - 1) break;
    kept += segment;
  }
  return `${kept.trimEnd()}…`;
}

/** An emoji counts only in front of a space and something else. Otherwise all of it is the name. */
export function readLabel(label: string | null): Named {
  if (label === null) return { name: "", emoji: "" };
  const [first] = graphemes.segment(label);
  const emoji = first?.segment ?? "";
  const rest = label.slice(emoji.length);
  return lengthOf(emoji) <= EMOJI_MAX && isEmoji.test(emoji) && /^ \S/.test(rest)
    ? { name: rest.slice(1), emoji } : { name: label, emoji: "" };
}
