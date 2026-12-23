import { createHash } from "node:crypto";
import { canonical } from "#otp/request";

// The drive protocol is synchronous.
export function digest(args) {
  return createHash("sha256").update(canonical(args)).digest("hex");
}
