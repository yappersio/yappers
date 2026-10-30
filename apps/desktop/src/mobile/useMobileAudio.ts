import { useEffect, useMemo, useSyncExternalStore } from "react";
import { mobileAudioSetSpeaker, mobileAudioState } from "../bridge/mobileAudioBridge";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { createMobileAudioOwner } from "./mobileAudioOwner";

export function useMobileAudio(identity: string, live: boolean) {
  const owner = useMemo(() => createMobileAudioOwner(live, {
    read: mobileAudioState, speaker: mobileAudioSetSpeaker,
    visible: () => isMobileRuntime() && document.visibilityState === "visible",
    onVisibility(changed) {
      document.addEventListener("visibilitychange", changed);
      return () => document.removeEventListener("visibilitychange", changed);
    },
    every(tick) { const timer = setInterval(tick, 250); return () => clearInterval(timer); },
    later(tick) { const timer = setTimeout(tick, 600); return () => clearTimeout(timer); },
  }), [identity, live]);
  useEffect(() => owner.start(), [owner]);
  return { ...useSyncExternalStore(owner.subscribe, owner.getSnapshot, owner.getSnapshot),
    live, toggle: owner.toggle, refresh: owner.refresh, recover: owner.recover };
}
