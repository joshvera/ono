import { useSyncExternalStore } from "react";
import type { ComponentProps, MouseEvent } from "react";
import { parseRoute } from "#web/route";
import type { Route } from "#web/route";

const MOVED = "ono-web:moved";

export function navigate(path: string): void {
  if (path !== location.pathname) history.pushState(null, "", path);
  dispatchEvent(new Event(MOVED));
}

function subscribe(listener: () => void): () => void {
  addEventListener("popstate", listener);
  addEventListener(MOVED, listener);
  return () => {
    removeEventListener("popstate", listener);
    removeEventListener(MOVED, listener);
  };
}

export const useRoute = (): Route => parseRoute(useSyncExternalStore(subscribe, () => location.pathname));

/** A real link, so it can be copied and opened in a new tab. */
export function Link({ to, ...rest }: { to: string } & Omit<ComponentProps<"a">, "href" | "onClick">) {
  const follow = (event: MouseEvent) => {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    navigate(to);
  };
  return <a {...rest} href={to} onClick={follow} />;
}
