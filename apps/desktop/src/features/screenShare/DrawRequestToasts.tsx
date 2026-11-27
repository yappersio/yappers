// The sharer's draw requests (`drawStore.ts`): each viewer's request to draw on this device's screen
// is a toast saying who asks, with Allow; closing it declines. Ignored, it expires with the request
// after 30 seconds, and one answered or gone (the viewer left, the share stopped) closes. Mounted
// once by the shell beside the other screen share toasts, so a request outlives any panel. The
// asker is named as the app knows the account: a Space member's name, a contact's profile name,
// else a short tag. Renders nothing itself.

import { useEffect, useRef } from "react";

import { answerDrawRequest } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast, type ToastId } from "../../shared/ui/overlay/toast";
import { knownContactProfile } from "../people/knownContactProfiles";
import { useKnownMemberNames } from "../people/personName";

import { useDrawRequests } from "./drawStore";
import { peerKey } from "./streamersStore";

/** A request waits this long on the host before it expires. */
const REQUEST_MS = 30_000;

export function DrawRequestToasts(): null {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const requests = useDrawRequests();
  const names = useKnownMemberNames();
  const shown = useRef(new Map<string, ToastId>());
  const nameOf = (accountId: string): string =>
    names.get(accountId)
    ?? (knownContactProfile(accountId)?.displayName.trim()
      || messages.people.unnamedPerson(accountId.slice(0, 4).toUpperCase()));
  const nameRef = useRef(nameOf);
  nameRef.current = nameOf;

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
        title: text.drawRequest(nameRef.current(peer.accountId)),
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
  }, [requests, text]);

  useEffect(() => () => {
    for (const id of shown.current.values()) toast.dismiss(id);
    shown.current.clear();
  }, []);

  return null;
}
