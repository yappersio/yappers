import { useEffect } from "react";

import { canonicalStore } from "../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useUtilityStore, type FocusOrigin } from "../../state/utility/utilityStore";
import { ConfirmHost } from "../ui/overlay/ConfirmHost";
import { ToastHost } from "../ui/overlay/ToastHost";
import { FeedbackHost } from "./FeedbackHost";
import { FloatingHost } from "./FloatingHost";
import { InspectorHost } from "./InspectorHost";
import { ModalHost } from "./ModalHost";

/** A confirmation's target goes stale in the canonical snapshot or the Space queries. */
function subscribeInvalidation(listener: () => void): () => void {
  const stopCanonical = canonicalStore.subscribe(listener);
  const stopSpaces = scopedSpaceQueryStore.subscribe(listener);
  return () => {
    stopCanonical();
    stopSpaces();
  };
}

/**
 * The Utility Layer: inspector, floating help, modal, confirmation and toast
 * hosts. Escape reaches its surfaces through the layer stack (design-system
 * 7.2) and the stack owns inertness while a modal is open (7.1); this only
 * returns focus to the recorded origin when a utility closes.
 */
export function UtilityLayer() {
  const focusReturn = useUtilityStore((state) => state.focusReturn);
  const focusReturnTarget = useUtilityStore(
    (state) => state.focusReturnTarget,
  );
  const clearFocusReturn = useUtilityStore(
    (state) => state.clearFocusReturn,
  );

  useEffect(() => {
    if (focusReturn === null) return;
    const timeout = window.setTimeout(() => {
      const target = focusTarget(focusReturn, focusReturnTarget);
      target?.focus();
      clearFocusReturn();
    }, 0);
    return () => window.clearTimeout(timeout);
  }, [clearFocusReturn, focusReturn, focusReturnTarget]);

  return (
    <>
      <InspectorHost />
      <FloatingHost />
      <ModalHost />
      <ConfirmHost subscribeInvalidation={subscribeInvalidation} />
      <FeedbackHost />
      <ToastHost />
    </>
  );
}

function focusTarget(
  origin: FocusOrigin,
  exactTarget: string | null,
): HTMLElement | null {
  if (exactTarget !== null) {
    const exact = [
      ...document.querySelectorAll<HTMLElement>("[data-focus-target]"),
    ].find((candidate) => candidate.dataset.focusTarget === exactTarget);
    if (exact?.isConnected) return exact;
  }
  if (origin === "messages-appearance-trigger") {
    const appearanceTrigger = document.querySelector<HTMLElement>(
      '[data-appearance-focus-return="true"]',
    );
    if (appearanceTrigger?.isConnected) return appearanceTrigger;
  }
  if (origin === "people-row-actions-trigger") {
    const peopleLandmark = document.querySelector<HTMLElement>(
      "[data-people-focus-fallback]",
    );
    if (peopleLandmark?.isConnected) return peopleLandmark;
  }
  if (origin !== "route-fallback") {
    const opener = document.querySelector<HTMLElement>(
      `[data-focus-origin="${origin}"]`,
    );
    if (opener?.isConnected) return opener;
    if (origin === "conversation-clear-trigger") {
      const profileTrigger = document.querySelector<HTMLElement>(
        '[data-focus-origin="conversation-profile-trigger"]',
      );
      if (profileTrigger?.isConnected) return profileTrigger;
    }
  }
  return document.querySelector<HTMLElement>("[data-route-focus-fallback]");
}
