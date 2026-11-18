// The start of a screen share (#191): a remote tile's Watch is the standing prompt, and this
// hook adds the one-off toast when a share appears in a call the reader is not watching it in. A
// DM opens the friend's stream on its own (`selectSubscriptions` in `callMediaModel.ts`), so it
// expands the call's stage instead of offering a Watch. The first answer of a call only seeds the
// known sharers: a stream that was already live when the call opened was told before, or is no news.

import { useEffect, useMemo, useRef } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";

import { callMediaRuntime } from "./callMediaRuntime";
import { callPeer } from "./callPeopleModel";
import type { CallStripModel } from "./useCallStrip";

export function useScreenShareStartNotice(model: CallStripModel | null): void {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const live = useMemo(
    () => model?.people.filter((person) => person.live && !person.isLocal && !person.blocked) ?? [],
    [model],
  );
  const liveKey = live.map((person) => person.key).sort().join("|");
  const latest = useRef(model);
  latest.current = model;
  const seenCall = useRef<string | null>(null);
  const seen = useRef<Set<string>>(new Set());
  useEffect(() => {
    const keys = new Set(liveKey.length === 0 ? [] : liveKey.split("|"));
    const current = latest.current;
    if (current === null) {
      seenCall.current = null;
      seen.current = new Set();
      return;
    }
    if (seenCall.current !== current.key) {
      seenCall.current = current.key;
      seen.current = keys;
      return;
    }
    const fresh = live.filter((person) => !seen.current.has(person.key));
    seen.current = keys;
    for (const person of fresh) {
      if (current.scope.kind === "dm") {
        current.expand();
        continue;
      }
      const peer = callPeer(person);
      let id: string;
      id = toast.show({
        tone: "info",
        title: text.startedSharing(person.name),
        action: {
          label: text.watch,
          onAction: () => {
            toast.dismiss(id);
            latest.current?.expand();
            void callMediaRuntime.watchScreen(peer);
          },
        },
        dedupeKey: `screen-share-start:${person.key}`,
        owner: "screen-share",
      });
    }
  }, [liveKey, text]);
}
