// One definition gives a field its advertised JSON Schema, its check and its type,
// so what tools/list promises and what tools/call accepts cannot drift apart.

export type JsonSchema = { readonly [key: string]: unknown };

// agent: the value cannot name an agent. limit: it is outside a documented bound.
export type IssueKind = "argument" | "agent" | "limit";
export type Issue = { path: string; reason: string; kind: IssueKind; unknownKeys?: readonly string[] };

export type Field<T> = {
  readonly schema: JsonSchema;
  readonly issue: (value: unknown, path: string) => Issue | null;
  readonly is: (value: unknown) => value is T;
};

type Shape = { readonly [key: string]: Field<unknown> };
type Infer<F> = F extends Field<infer T> ? T : never;
type Fields<S extends Shape> = { [K in keyof S]: Infer<S[K]> };
export type NoFields = Record<never, never>;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function field<T>(schema: JsonSchema, issue: Field<T>["issue"]): Field<T> {
  return { schema, issue, is: (value): value is T => issue(value, "") === null };
}

function fail(path: string, reason: string, kind: IssueKind = "argument"): Issue {
  return { path, reason, kind };
}

export function describe<T>(inner: Field<T>, description: string): Field<T> {
  return { ...inner, schema: { ...inner.schema, description } };
}

type StringRules = { min?: number; max?: number; pattern?: string; kind?: IssueKind; notBlank?: boolean };

export function string(rules: StringRules = {}): Field<string> {
  const { min = 0, max, pattern, kind, notBlank } = rules;
  const regex = pattern === undefined ? null : new RegExp(pattern);
  return field(
    {
      type: "string",
      ...(min > 0 ? { minLength: min } : {}),
      ...(max === undefined ? {} : { maxLength: max }),
      ...(pattern === undefined ? {} : { pattern }),
    },
    (value, path) => {
      if (typeof value !== "string") return fail(path, "must be a string", kind);
      // JSON Schema counts code points, not UTF-16 units.
      const length = [...value].length;
      if (length < min) return fail(path, `must have at least ${min} character(s)`, kind);
      if (max !== undefined && length > max) return fail(path, `must have at most ${max} characters`, kind ?? "limit");
      if (regex !== null && !regex.test(value)) return fail(path, `must match ${pattern}`, kind);
      if (notBlank && value.trim() === "") return fail(path, "must not be blank", kind);
      return null;
    },
  );
}

export function integer(min: number, max?: number): Field<number> {
  return field(
    { type: "integer", minimum: min, ...(max === undefined ? {} : { maximum: max }) },
    (value, path) => {
      if (typeof value !== "number" || !Number.isSafeInteger(value)) return fail(path, "must be an integer");
      if (value < min || (max !== undefined && value > max)) {
        return fail(path, max === undefined ? `must be at least ${min}` : `must be between ${min} and ${max}`, "limit");
      }
      return null;
    },
  );
}

export const boolean: Field<boolean> = field({ type: "boolean" }, (value, path) =>
  typeof value === "boolean" ? null : fail(path, "must be a boolean"));

export const record: Field<Record<string, unknown>> = field({ type: "object" }, (value, path) =>
  isRecord(value) ? null : fail(path, "must be an object"));

export function oneOf<const T extends string>(values: readonly T[]): Field<T> {
  const allowed = new Set<unknown>(values);
  return field({ type: "string", enum: values }, (value, path) =>
    allowed.has(value) ? null : fail(path, `must be one of ${values.join(", ")}`));
}

export function nullable<T>(inner: Field<T>): Field<T | null> {
  return field({ anyOf: [inner.schema, { type: "null" }] }, (value, path) =>
    value === null ? null : inner.issue(value, path));
}

export function array<T>(item: Field<T>, min = 0, max?: number): Field<readonly T[]> {
  return field(
    {
      type: "array",
      ...(min > 0 ? { minItems: min } : {}),
      ...(max === undefined ? {} : { maxItems: max }),
      items: item.schema,
    },
    (value, path) => {
      if (!Array.isArray(value)) return fail(path, "must be an array");
      if (value.length < min) return fail(path, `must have at least ${min} item(s)`);
      if (max !== undefined && value.length > max) return fail(path, `must have at most ${max} items`, "limit");
      for (const [index, entry] of value.entries()) {
        const issue = item.issue(entry, `${path}[${index}]`);
        if (issue) return issue;
      }
      return null;
    },
  );
}

export function either<A, B>(left: Field<A>, right: Field<B>, reason: string): Field<A | B> {
  return field({ oneOf: [left.schema, right.schema] }, (value, path) =>
    left.issue(value, path) === null || right.issue(value, path) === null ? null : fail(path, reason));
}

export function object<R extends Shape, O extends Shape = NoFields>(
  required: R,
  optional?: O,
): Field<Fields<R> & Partial<Fields<O>>> {
  const fields = new Map<string, Field<unknown>>([...Object.entries(required), ...Object.entries(optional ?? {})]);
  const names = Object.keys(required);
  return field(
    {
      type: "object",
      properties: Object.fromEntries([...fields].map(([name, inner]) => [name, inner.schema])),
      ...(names.length > 0 ? { required: names } : {}),
      additionalProperties: false,
    },
    (value, path) => {
      const at = (name: string) => (path === "" ? name : `${path}.${name}`);
      if (!isRecord(value)) return fail(path, "must be an object");
      const unknownKeys = Object.keys(value).filter((name) => !fields.has(name));
      if (unknownKeys.length > 0) {
        const allowed = [...fields.keys()].join(", ") || "none";
        return { ...fail(path, `Unknown argument(s): ${unknownKeys.join(", ")}. Allowed arguments: ${allowed}.`), unknownKeys };
      }
      for (const [name, inner] of fields) {
        if (Object.hasOwn(value, name)) {
          const issue = inner.issue(value[name], at(name));
          if (issue) return issue;
        } else if (Object.hasOwn(required, name)) {
          // Let the field choose the kind, so a missing agentId is an unknown agent.
          return fail(at(name), "is required", inner.issue(undefined, at(name))?.kind);
        }
      }
      return null;
    },
  );
}

const ID = "^[A-Za-z0-9_.:-]+$";
export const id = string({ min: 1, max: 128, pattern: ID });
export const key = string({ min: 8, max: 128, pattern: ID });
export const agentId = string({ min: 1, max: 128, pattern: ID, kind: "agent" });
