// The address of what is on screen. It never holds the token.
export const SECTIONS = ["projects", "sessions", "deliveries", "tabs", "inbox"] as const;
export type Section = typeof SECTIONS[number];
export type Route = { section: Section; agentId: string | null };

export const pathOf = (section: Section, agentId: string | null = null) =>
  agentId === null ? `/${section}` : `/${section}/${encodeURIComponent(agentId)}`;

export function parseRoute(pathname: string): Route {
  const [first, second] = pathname.split("/").filter(Boolean);
  const section = SECTIONS.find(known => known === first) ?? "projects";
  return { section, agentId: section === "sessions" && second !== undefined ? decode(second) : null };
}

function decode(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}
