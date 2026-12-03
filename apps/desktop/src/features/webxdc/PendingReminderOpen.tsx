// A tapped Yapp reminder opens its Yapp (2026-11-29): the conversation opens first, then whatever
// shows that Yapp here -- its card, the pinned strip or the app room -- opens it once, through the
// one gated open path. Renders nothing.

import { useEffect } from "react";

import { takePendingOpen, useWebxdcStore } from "./webxdcStore";

export function PendingReminderOpen({ instance, ready, open }: { instance: string; ready: boolean; open(): void }) {
  const pending = useWebxdcStore((state) => state.pendingOpen?.instance === instance);
  useEffect(() => {
    if (pending && ready && takePendingOpen(instance)) open();
    // `open` is a fresh closure each render; the take keeps it to one call.
  }, [pending, ready, instance]); // eslint-disable-line react-hooks/exhaustive-deps
  return null;
}
