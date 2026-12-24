// Turns untrusted JSON into typed values, or throws Malformed with the place that is wrong.
export class Malformed extends Error {}

export type Parse<T> = (value: unknown, at: string) => T;

const fail = (at: string, expected: string): never => {
  throw new Malformed(`${at} must be ${expected}`);
};

export const text: Parse<string> = (value, at) => typeof value === "string" ? value : fail(at, "a string");
export const flag: Parse<boolean> = (value, at) => typeof value === "boolean" ? value : fail(at, "true or false");
export const count: Parse<number> = (value, at) =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : fail(at, "a whole number");
export const integer: Parse<number> = (value, at) =>
  typeof value === "number" && Number.isSafeInteger(value) ? value : fail(at, "an integer");

export const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
export const record: Parse<Record<string, unknown>> = (value, at) => isRecord(value) ? value : fail(at, "an object");

export const oneOf = <const T extends string>(...allowed: readonly T[]): Parse<T> => (value, at) =>
  allowed.find(other => other === value) ?? fail(at, `one of ${allowed.join(", ")}`);

export const nullable = <T>(inner: Parse<T>): Parse<T | null> => (value, at) => value === null ? null : inner(value, at);

/** For a field that an older sender does not have. */
export const optional = <T>(inner: Parse<T>): Parse<T | undefined> => (value, at) =>
  value === undefined ? undefined : inner(value, at);

export const list = <T>(item: Parse<T>): Parse<T[]> => (value, at) =>
  Array.isArray(value) ? value.map((entry: unknown, index) => item(entry, `${at}[${index}]`)) : fail(at, "a list");

/** Fields not named here are dropped, so that a newer sender can add some. */
export const object = <T extends object>(fields: { [K in keyof T]: Parse<T[K]> }): Parse<T> => (value, at) => {
  const from = record(value, at);
  const parsed: Partial<T> = {};
  for (const name in fields) parsed[name] = fields[name](from[name], `${at}.${name}`);
  return parsed as T; // Every field was just parsed.
};

export function json(source: string): unknown {
  try {
    return JSON.parse(source);
  } catch {
    throw new Malformed("the message must be JSON");
  }
}
