// The keyboard. Focus is the selection: j and k move it between [data-row], and a letter presses the
// button with that data-key in the focused row.
import { useEffect } from "react";
import { navigate } from "#ui/router";
import { parseRoute, pathOf, SECTIONS } from "#web/route";

export const KEYS = [
  ["1 to 5", "Projects, Sessions, Deliveries, Tabs, Inbox"],
  ["j, k", "Next or previous row"],
  ["Enter", "Open the session"],
  ["/", "Filter sessions"],
  ["r, s, l", "Read, resend or release the delivery"],
  ["c", "Clear the tab"],
  ["p", "Promote an orchestrator"],
  ["a", "Adopt the agent"],
  ["Esc", "Close or go back"],
  ["?", "These keys"],
] as const;

const isTyping = (target: EventTarget | null) =>
  target instanceof HTMLElement && target.matches("input:not([type=checkbox], [type=radio]), textarea, select");

export function useKeys(toggleHelp: (open?: boolean) => void): void {
  useEffect(() => {
    // Where to go on from when the focused row was just settled and is gone.
    let last = 0;
    const rows = () => [...document.querySelectorAll<HTMLElement>("[data-row]")];
    const rowOf = (element: Element | null) => element?.closest<HTMLElement>("[data-row]") ?? null;
    const focused = (event: FocusEvent) => {
      const row = event.target instanceof Element ? rowOf(event.target) : null;
      if (row) last = rows().indexOf(row);
    };
    const move = (step: 1 | -1) => {
      const all = rows();
      const row = rowOf(document.activeElement);
      const next = row ? all.indexOf(row) + step : last;
      all[Math.min(all.length - 1, Math.max(0, next))]?.focus();
    };
    const pressed = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      const { key, target } = event;
      if (key === "Escape") {
        const cancel = rowOf(document.activeElement)?.querySelector<HTMLElement>("[data-cancel]");
        toggleHelp(false);
        if (cancel) return cancel.click();
        if (isTyping(target) && target instanceof HTMLElement) return target.blur();
        if (parseRoute(location.pathname).agentId !== null) navigate(pathOf("sessions"));
        return;
      }
      if (isTyping(target) || event.repeat && !"jk".includes(key)) return;
      const section = /^[1-5]$/.test(key) ? SECTIONS[Number(key) - 1] : undefined;
      const press = () => {
        if (section) return navigate(pathOf(section));
        switch (key) {
          case "j": return move(1);
          case "k": return move(-1);
          case "?": return toggleHelp();
          case "/": {
            navigate(pathOf("sessions"));
            // The list may only be there after this event.
            return requestAnimationFrame(() => document.querySelector<HTMLElement>("[data-filter]")?.focus());
          }
        }
        const buttons = rowOf(document.activeElement)?.querySelectorAll<HTMLElement>("[data-key]") ?? [];
        const button = [...buttons].find(({ dataset }) => dataset.key === key);
        if (!button) return false;
        button.click();
      };
      if (press() !== false) event.preventDefault();
    };
    addEventListener("keydown", pressed);
    addEventListener("focusin", focused);
    return () => {
      removeEventListener("keydown", pressed);
      removeEventListener("focusin", focused);
    };
  }, [toggleHelp]);
}
