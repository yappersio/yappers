// The sharer's draw requests (`drawStore.ts`): each viewer's request to draw on this device's screen
// is a toast saying who asks, with Allow; closing it declines. Ignored, it expires with the request
// after 30 seconds, and one answered or gone (the viewer left, the share stopped) closes. Renders
// nothing itself.

import { useEffect, useRef } from "react";

import { answerDrawRequest } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast, type ToastId } from "../../shared/ui/overlay/toast";

import { useDrawRequests } from "./drawStore";
import { peerKey } from "./streamersStore";

/** A request waits this long on the host before it expires. */
const REQUEST_MS = 30_000;

export function DrawRequestToasts({ nameOf }: { nameOf(accountId: string): string }): null {
  const text = useI18n().messages.screenShare;
  const requests = useDrawRequests();
  const shown = useRef(new Map<string, ToastId>());

  useEffect(() => {
    const waiting = new Set(requests.map(peerKey));
    for (const [key, id] of shown.current) {
      if (waiting.has(key)) continue;
      toast.dismiss(id);
      shown.current.delete(key);
    }
    for (const peer of requests) {
      const key = peerKey(peer);
      if (shown.current.has(key)) continue;
      let answered = false;
      const answer = (allow: boolean) => {
        if (answered) return;
        answered = true;
        void answerDrawRequest(peer, allow).catch(() => undefined);
      };
      const id = toast.show({
        tone: "info",
        title: text.drawRequest(nameOf(peer.accountId)),
        duration: REQUEST_MS,
        owner: "screen-share-draw",
        action: {
          label: text.drawAllow,
          onAction: () => {
            answer(true);
            toast.dismiss(id);
          },
        },
        closeLabel: text.drawDecline,
        onClose: () => answer(false),
      });
      shown.current.set(key, id);
    }
  }, [requests, nameOf, text]);

  useEffect(() => () => {
    for (const id of shown.current.values()) toast.dismiss(id);
    shown.current.clear();
  }, []);

  return null;
}
