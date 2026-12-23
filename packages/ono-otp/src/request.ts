import type { Commands } from "./contract";

type Create = Omit<Commands["agents_create"]["args"], "digest">;
type Prompt = Omit<Commands["agents_prompt"]["args"], "digest">;

// Only caller arguments participate. Project defaults and role holders can change between retries.
export function canonical(args: Create | Prompt): string {
  const normalized = "requestId" in args ? { delivery: "followUp", ...args } : {
    name: "", emoji: "", superviseOnce: false, superviseDelivery: "followUp", ...args,
    superviseOn: [...new Set(args.superviseOn ?? ["completed", "blocked", "failed"])].sort(),
  };
  return JSON.stringify(Object.entries(normalized).filter(([k, v]) => k !== "quiet" || v === true).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0));
}

export async function withDigest<T extends Create | Prompt>(args: T): Promise<T & { digest: string }> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(canonical(args)));
  const digest = Array.from(new Uint8Array(bytes), byte => byte.toString(16).padStart(2, "0")).join("");
  return { ...args, digest };
}
