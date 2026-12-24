// From untyped JSON to typed values. An error names the place and never the value, which may be secret or a stranger's.
export type Parse<T> = (value: unknown, at: string) => T;
type Fields = Record<string, unknown>;

export class Malformed extends Error {}

const isFields = (value: unknown): value is Fields => typeof value === "object" && value !== null && !Array.isArray(value);

export const fields: Parse<Fields> = (value, at) => {
  if (!isFields(value)) throw new Malformed(`${at} must be an object`);
  return value;
};

export const text: Parse<string> = (value, at) => {
  if (typeof value !== "string" || value === "") throw new Malformed(`${at} must be a string that is not empty`);
  return value;
};

export const matching = (pattern: RegExp): Parse<string> => (value, at) => {
  const given = text(value, at);
  if (!pattern.test(given)) throw new Malformed(`${at} must match ${pattern.source}`);
  return given;
};

export const integer = (min: number, max: number = Number.MAX_SAFE_INTEGER): Parse<number> => (value, at) => {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min || value > max) {
    throw new Malformed(`${at} must be an integer from ${min} to ${max}`);
  }
  return value;
};

export const oneOf = <const T extends string>(...allowed: T[]): Parse<T> => (value, at) => {
  const found = allowed.find(one => one === value);
  if (found === undefined) throw new Malformed(`${at} must be one of ${allowed.join(", ")}`);
  return found;
};

export const list = <T>(item: Parse<T>): Parse<T[]> => (value, at) => {
  if (!Array.isArray(value)) throw new Malformed(`${at} must be a list`);
  return value.map((one: unknown, index) => item(one, `${at}[${index}]`));
};

export const map = <T>(item: Parse<T>): Parse<Map<string, T>> => (value, at) =>
  new Map(Object.entries(fields(value, at)).map(([key, one]) => [key, item(one, `${at}.${key}`)]));

/** Milliseconds since 1970. */
export const time: Parse<number> = (value, at) => {
  const at1970 = Date.parse(text(value, at));
  if (Number.isNaN(at1970)) throw new Malformed(`${at} must be a time`);
  return at1970;
};

export function json(source: string, at: string): unknown {
  try {
    return JSON.parse(source);
  } catch {
    // JSON.parse quotes the source in its message.
    throw new Malformed(`${at} is not JSON`);
  }
}
