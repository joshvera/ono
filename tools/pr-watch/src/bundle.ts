// One message with everything that is pending for a project. Pure.
import { NOTE } from "#pr-watch/diff";
import type { Notice } from "#pr-watch/diff";

/**
 * In characters. agents_prompt takes 100,000, but the reader pays for each, and not every agent takes a paste of
 * hundreds of lines well. This is room for about 100 notices.
 */
export const LONGEST = 10_000;
/** More than what is around the notices. */
const FRAME = 250;

/** The most urgent first. */
const ORDER: readonly (readonly Notice["kind"][])[] = [
  ["default-checks-fail"],
  ["host-watch-silent", "checks-fail", "checks-missing", "checks-unverified", "conflicting"],
  ["checks-pass", "checks-pass-after"],
  ["activity", "merged", "closed"],
];
const rank = ({ kind }: Notice): number => ORDER.findIndex(kinds => kinds.includes(kind));

const lineOf = ({ facts, note }: Notice): string => `- ${facts}${note === NOTE ? "" : ` ${note}`}`;

/** `pending` is not empty. `told` is what the message has room for, at least one. The rest has to wait for the next. */
export function bundle<T extends Notice>(pending: readonly T[], longest = LONGEST): { text: string; told: T[] } {
  const sorted = [...pending].sort((a, b) => rank(a) - rank(b));
  const [first] = sorted;
  if (first !== undefined && sorted.length === 1) return { text: `${first.facts} ${first.note}`, told: sorted };
  const lines: string[] = [];
  let length = FRAME;
  for (const one of sorted) {
    const line = lineOf(one);
    length += line.length + 1;
    if (lines.length > 0 && length > longest) break;
    lines.push(line);
  }
  const left = sorted.length - lines.length;
  const text = [
    `pr-watch has ${sorted.length} notices, the most urgent first:`,
    ...lines,
    ...(left > 0 ? [`${left} more had no room here. A later message has them, as they are by then.`] : []),
    NOTE,
  ].join("\n");
  return { text, told: sorted.slice(0, lines.length) };
}
