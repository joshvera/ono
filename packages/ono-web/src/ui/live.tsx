// What every part of the viewer reads: the newest view, the moment it stands for, and how to decide something.
import { createContext, useContext, useEffect, useState } from "react";
import type { View } from "ono-worker/view";
import type { Api } from "#web/api";
import type { Sightings } from "#web/attention";
import { moment } from "#web/clock";
import type { Moment } from "#web/clock";

export type Live = {
  view: View;
  seen: Sightings;
  now: Moment;
  /** Decisions need a current view, so they wait for the connection. */
  isLive: boolean;
  api: Api;
};

const LiveContext = createContext<Live | null>(null);
export const LiveProvider = LiveContext.Provider;

export function useLive(): Live {
  const live = useContext(LiveContext);
  if (!live) throw new Error("useLive needs a LiveProvider");
  return live;
}

export function useNow(): Moment {
  const [now, setNow] = useState(moment);
  useEffect(() => {
    const timer = setInterval(() => setNow(moment()), 1_000);
    return () => clearInterval(timer);
  }, []);
  return now;
}
