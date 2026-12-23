// MCP's flat forms: what to draw for a requestedSchema, and the content that goes back.
import { isRecord } from "#web/parse";

type Option = { value: string; label: string };
export type Field = { name: string; label: string; help: string | null; required: boolean } & (
  | { kind: "text"; input: "text" | "email" | "url" | "date" | "datetime-local"; min?: number; max?: number; initial: string }
  | { kind: "number"; step: "1" | "any"; min?: number; max?: number; initial: string }
  | { kind: "boolean"; initial: boolean }
  | { kind: "choice"; options: readonly Option[]; initial: string }
  | { kind: "choices"; options: readonly Option[]; min: number; max: number; initial: readonly string[] }
);

const INPUTS = { email: "email", uri: "url", date: "date", "date-time": "datetime-local" } as const;
const isFormat = (value: unknown): value is keyof typeof INPUTS => typeof value === "string" && Object.hasOwn(INPUTS, value);

const asText = (value: unknown) => typeof value === "string" ? value : null;
const limits = (min: unknown, max: unknown): { min?: number; max?: number } => ({
  ...(typeof min === "number" ? { min } : {}), ...(typeof max === "number" ? { max } : {}),
});

/** Null if there is something in it that this viewer cannot draw. Then nobody is asked half a question. */
export function parseForm(schema: Record<string, unknown> | null): Field[] | null {
  if (schema === null) return [];
  if (!isRecord(schema.properties)) return null;
  const required = Array.isArray(schema.required) ? schema.required : [];
  const fields = Object.entries(schema.properties).map(([name, property]) => parseField(name, property, required.includes(name)));
  return fields.every(field => field !== null) ? fields : null;
}

function parseField(name: string, property: unknown, required: boolean): Field | null {
  if (!isRecord(property)) return null;
  const base = { name, required, label: asText(property.title) ?? name, help: asText(property.description) };
  const initial = property.default;
  switch (property.type) {
    case "string": {
      const options = parseOptions(property.enum ?? property.oneOf, property.enumNames);
      if (options) return { ...base, kind: "choice", options, initial: asText(initial) ?? "" };
      const input = isFormat(property.format) ? INPUTS[property.format] : "text";
      return {
        ...base, kind: "text", input, ...limits(property.minLength, property.maxLength),
        // A time with a zone does not fit the browser's field, and must not be shown shifted.
        initial: input === "datetime-local" ? "" : asText(initial) ?? "",
      };
    }
    case "number":
    case "integer":
      return {
        ...base, kind: "number", step: property.type === "integer" ? "1" : "any",
        ...limits(property.minimum, property.maximum),
        initial: typeof initial === "number" ? String(initial) : "",
      };
    case "boolean": return { ...base, kind: "boolean", initial: initial === true };
    case "array": {
      const items = isRecord(property.items) ? property.items : {};
      const options = parseOptions(items.enum ?? items.anyOf, undefined);
      if (!options) return null;
      const { minItems, maxItems } = property;
      return {
        ...base, kind: "choices", options, min: typeof minItems === "number" ? minItems : required ? 1 : 0,
        max: typeof maxItems === "number" ? maxItems : options.length,
        initial: Array.isArray(initial) ? initial.filter(entry => typeof entry === "string") : [],
      };
    }
    default: return null;
  }
}

/** Either plain strings, perhaps with a list of names, or { const, title } objects. */
function parseOptions(raw: unknown, names: unknown): Option[] | null {
  if (!Array.isArray(raw)) return null;
  return raw.flatMap((entry: unknown, index) => {
    if (typeof entry === "string") return [{ value: entry, label: (Array.isArray(names) && asText(names[index])) || entry }];
    const value = isRecord(entry) ? asText(entry.const) : null;
    return value === null ? [] : [{ value, label: (isRecord(entry) && asText(entry.title)) || value }];
  });
}

type Content = { ok: true; content: Record<string, unknown> } | { ok: false; reason: string };

/** The browser has checked types and limits already, except for multiple choices. Empty optional fields are left out. */
export function collect(fields: readonly Field[], data: FormData): Content {
  const content: [string, unknown][] = [];
  for (const [index, field] of fields.entries()) {
    const given = data.getAll(inputName(index)).filter(value => typeof value === "string");
    const [first = ""] = given;
    if (field.kind === "boolean") content.push([field.name, given.length > 0]);
    else if (field.kind === "choices") {
      if (given.length === 0 && !field.required) continue;
      if (given.length < field.min) return { ok: false, reason: `${field.label}: choose at least ${field.min}.` };
      if (given.length > field.max) return { ok: false, reason: `${field.label}: choose at most ${field.max}.` };
      content.push([field.name, given]);
    } else if (first === "") {
      if (field.required) return { ok: false, reason: `${field.label} is required.` };
    } else if (field.kind === "number") {
      const value = Number(first);
      if (!Number.isFinite(value)) return { ok: false, reason: `${field.label} must be a number.` };
      content.push([field.name, value]);
    } else if (field.kind === "text" && field.input === "datetime-local") {
      const time = new Date(first);
      if (Number.isNaN(time.getTime())) return { ok: false, reason: `${field.label} must be a date and time.` };
      content.push([field.name, time.toISOString()]);
    } else content.push([field.name, first]);
  }
  // Not an assignment: a field may be called __proto__.
  return { ok: true, content: Object.fromEntries(content) };
}

/** Its own names, since a schema may call a field anything. */
export const inputName = (index: number) => `field-${index}`;
