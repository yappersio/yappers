// Who speaks in the DM call a view shows (`dm-call-speaking`): read once as the view mounts, then
// followed by the event while it stays. Only a set of the view's own call counts, so an event of
// an earlier call, or a first read that answers after a newer event, never lights a ring.

import { useEffect, useMemo, useState } from "react";

import {
  dmCallSpeakers,
  listenForDmCallSpeaking,
  type DmCallSpeakers,
} from "../../../bridge/dmCallsBridge";

import { dmCallSpeakingKey } from "./dmCallModel";

/** The accounts that speak in call `callId` now, this device's own included. */
export function useDmCallSpeakers(callId: string): readonly string[] {
  const [key, setKey] = useState("");
  useEffect(() => {
    if (callId === "") return;
    let live = true;
    let heard = false;
    const take = (speakers: DmCallSpeakers) => setKey(dmCallSpeakingKey(speakers, callId));
    const unlisten = listenForDmCallSpeaking((speakers) => {
      if (!live) return;
      heard = true;
      take(speakers);
    });
    dmCallSpeakers().then(
      (speakers) => {
        if (live && !heard) take(speakers);
      },
      () => {},
    );
    return () => {
      live = false;
      setKey("");
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [callId]);
  return useMemo(() => (key === "" ? [] : key.split(",")), [key]);
}
