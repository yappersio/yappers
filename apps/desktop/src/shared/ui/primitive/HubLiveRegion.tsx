import { useCallback, useEffect, type ReactNode } from "react";
import { useStore } from "zustand";

import { announceMessage, liveAnnouncerStore, registerLiveRegion, type AnnouncePriority } from "./liveAnnouncer";
import { HubVisuallyHidden } from "./HubVisuallyHidden";

/**
 * The app's one live announcer (design-system 6.45): a polite and an
 * assertive `aria-live` region. Mount it once, near the app root (or, for a
 * screen tested in isolation such as a gallery section, around that
 * screen); `announceMessage` (or `useLiveAnnouncer()`) works immediately
 * even before this mounts -- announcements just queue until it does.
 */
export function HubLiveRegion({ children }: { children?: ReactNode }) {
  const polite = useStore(liveAnnouncerStore, (state) => state.polite);
  const politeId = useStore(liveAnnouncerStore, (state) => state.politeId);
  const assertive = useStore(liveAnnouncerStore, (state) => state.assertive);
  const assertiveId = useStore(liveAnnouncerStore, (state) => state.assertiveId);

  useEffect(() => registerLiveRegion(), []);

  return (
    <>
      {children}
      <HubVisuallyHidden
        as="div"
        role="status"
        aria-live="polite"
        aria-atomic="true"
        data-scope="live-region"
        data-part="polite" className="hub-has-scope hub-scope-live-region hub-has-part hub-part-polite"
      >
        {/* Keyed by the write id: a repeated message still replaces the node, so it is spoken again. */}
        <span key={politeId}>{polite}</span>
      </HubVisuallyHidden>
      <HubVisuallyHidden
        as="div"
        role="alert"
        aria-live="assertive"
        aria-atomic="true"
        data-scope="live-region"
        data-part="assertive" className="hub-has-scope hub-scope-live-region hub-has-part hub-part-assertive"
      >
        <span key={assertiveId}>{assertive}</span>
      </HubVisuallyHidden>
    </>
  );
}

/**
 * `announce(message, priority)` (default `"polite"`): the React-hook form of
 * `announceMessage`, for compatibility with call sites that already have a
 * component. Deduplicated within 1 second (design-system 6.45); never
 * throws, with or without a `HubLiveRegion` mounted yet.
 */
export function useLiveAnnouncer(): (message: string, priority?: AnnouncePriority) => void {
  return useCallback((message: string, priority: AnnouncePriority = "polite") => {
    announceMessage(message, { politeness: priority });
  }, []);
}
