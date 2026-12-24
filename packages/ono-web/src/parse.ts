// Turns untrusted JSON into typed values, or throws Malformed with the place that is wrong.
export class Malformed extends Error {}

export type Parse<T> = (value: unknown, at: string) => T;

const fail = (at: string, expected: string): never => {
  throw new Malformed(`${at} must be ${expected}`);
};

export const text: Parse<string> = (value, at) => typeof value === "string" ? value : fail(at, "a string");
export const flag: Parse<boolean> = (value, at) => typeof value === "boolean" ? value : fail(at, "true or false");
export const number: Parse<number> = (value, at) =>
  typeof value === "number" && Number.isFinite(value) ? value : fail(at, "a number");

export const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
export const record: Parse<Record<string, unknown>> = (value, at) => isRecord(value) ? value : fail(at, "an object");

const isKey = <T extends string>(known: Record<T, unknown>, value: unknown): value is T =>
  typeof value === "string" && Object.hasOwn(known, value);
/** One of the keys of a complete table, so that a new value in the contract is a type error here. */
export const keyOf = <T extends string>(known: Record<T, unknown>): Parse<T> => (value, at) =>
  isKey(known, value) ? value : fail(at, `one of ${Object.keys(known).join(", ")}`);

export const nullable = <T>(inner: Parse<T>): Parse<T | null> => (value, at) => value === null ? null : inner(value, at);
/** null for a field that is left out. */
export const optional = <T>(inner: Parse<T>): Parse<T | null> => (value, at) => value === undefined ? null : inner(value, at);
export const list = <T>(item: Parse<T>): Parse<T[]> => (value, at) =>
  Array.isArray(value) ? value.map((entry: unknown, index) => item(entry, `${at}[${index}]`)) : fail(at, "a list");

/** Reads fields one by one. Those nobody asks for are dropped, so that a newer worker can add some. */
export function fields(value: unknown, at: string): <T>(name: string, parse: Parse<T>) => T {
  const from = record(value, at);
  return (name, parse) => parse(from[name], `${at}.${name}`);
}
