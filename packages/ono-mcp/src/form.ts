import { invalid } from "#src/errors";
import { isRecord } from "#src/schema";

const MAX_FIELDS = 16;
const MAX_NAME = 64;
const FORMATS = new Set<unknown>(["email", "uri", "date", "date-time"]);

function choices(raw: unknown, path: string, isChoice: (entry: unknown) => boolean, kind: string): void {
  if (!Array.isArray(raw) || raw.length === 0 || !raw.every(isChoice)) throw invalid(path, `must be a non-empty array of ${kind}`);
}

const isText = (entry: unknown) => typeof entry === "string";
const isConst = (entry: unknown) => isRecord(entry) && typeof entry.const === "string";

function checkField(field: unknown, path: string): void {
  if (!isRecord(field)) throw invalid(path, "must be an object");
  if (Object.hasOwn(field, "$ref")) throw invalid(path, "must not use $ref");
  switch (field.type) {
    case "string":
      if (field.enum !== undefined) choices(field.enum, `${path}.enum`, isText, "strings");
      else if (field.oneOf !== undefined) choices(field.oneOf, `${path}.oneOf`, isConst, "objects with a string const");
      if (field.format !== undefined && !FORMATS.has(field.format)) {
        throw invalid(`${path}.format`, `must be one of ${[...FORMATS].join(", ")}`);
      }
      return;
    case "number":
    case "integer":
    case "boolean":
      return;
    case "array": {
      const { items } = field;
      if (!isRecord(items)) throw invalid(`${path}.items`, "must be an object");
      if (items.enum !== undefined) return choices(items.enum, `${path}.items.enum`, isText, "strings");
      return choices(items.anyOf, `${path}.items.anyOf`, isConst, "objects with a string const, unless enum is given");
    }
    default:
      throw invalid(`${path}.type`, "must be string, number, integer, boolean, or array for a multiple choice");
  }
}

// MCP forms are flat. The viewers cannot draw anything else, so refuse it before a person is asked.
export function checkForm(schema: Record<string, unknown>): void {
  const path = "requestedSchema";
  if (schema.type !== "object") throw invalid(`${path}.type`, 'must be "object"');
  const { properties, required } = schema;
  if (!isRecord(properties)) throw invalid(`${path}.properties`, "must be an object");
  const fields = Object.entries(properties);
  if (fields.length === 0 || fields.length > MAX_FIELDS) {
    throw invalid(`${path}.properties`, `must have 1 to ${MAX_FIELDS} fields`);
  }
  for (const [name, field] of fields) {
    if (name === "" || [...name].length > MAX_NAME || /\p{Cc}/u.test(name)) {
      throw invalid(`${path}.properties`, `has an invalid field name ${JSON.stringify(name)}`);
    }
    checkField(field, `${path}.properties.${name}`);
  }
  if (required === undefined) return;
  if (!Array.isArray(required) || !required.every((name) => typeof name === "string" && Object.hasOwn(properties, name))) {
    throw invalid(`${path}.required`, "must be an array of names from properties");
  }
}
