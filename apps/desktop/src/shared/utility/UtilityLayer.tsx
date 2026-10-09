import { useEffect } from "react";

import { canonicalStore } from "../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { utilityStore, useUtilityStore, type FocusOrigin } from "../../state/utility/utilityStore";
import { uiLayoutStore } from "../../state/layout/uiLayoutStore";
import { ConfirmHost } from "../ui/overlay/ConfirmHost";
import { FeedbackHost } from "./FeedbackHost";
import { FloatingHost } from "./FloatingHost";
import { InspectorHost } from "./InspectorHost";
import { ModalHost } from "./ModalHost";

/** A confirmation's target can leave its account, Space, layout or modal session. */
function subscribeInvalidation(listener: () => void): () => void {
  const stopCanonical = canonicalStore.subscribe(listener);
  const stopSpaces = scopedSpaceQueryStore.subscribe(listener);
  const stopLayout = uiLayoutStore.subscribe(listener);
  const stopUtility = utilityStore.subscribe(listener);
  return () => {
    stopCanonical();
    stopSpaces();
    stopLayout();
    stopUtility();
  };
}

/**
 * The Utility Layer: inspector, floating help, modal and confirmation hosts.
 * App owns the shared toast host across startup and product states.
 * Escape reaches its surfaces through the layer stack (design-system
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
