import { useEffect } from "react";

import {
  useUtilityStore,
  utilityStore,
  type FocusOrigin,
} from "../../state/utility/utilityStore";
import { FeedbackHost } from "./FeedbackHost";
import { FloatingHost } from "./FloatingHost";
import { InspectorHost } from "./InspectorHost";
import { ModalHost } from "./ModalHost";

export function UtilityLayer() {
  const focusReturn = useUtilityStore((state) => state.focusReturn);
  const clearFocusReturn = useUtilityStore(
    (state) => state.clearFocusReturn,
  );

  useEffect(() => {
    function dismissUtility(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      const dismissed = utilityStore.getState().dismissTop();
      if (dismissed === null) return;
      event.preventDefault();
      event.stopPropagation();
    }
    window.addEventListener("keydown", dismissUtility, true);
    return () => window.removeEventListener("keydown", dismissUtility, true);
  }, []);

  useEffect(() => {
    if (focusReturn === null) return;
    const timeout = window.setTimeout(() => {
      const target = focusTarget(focusReturn);
      target?.focus();
      clearFocusReturn();
    }, 0);
    return () => window.clearTimeout(timeout);
  }, [clearFocusReturn, focusReturn]);

  return (
    <>
      <InspectorHost />
      <CommandHost />
      <FloatingHost />
      <ModalHost />
      <FeedbackHost />
    </>
  );
}

function CommandHost() {
  useUtilityStore((state) => state.command);
  return null;
}

function focusTarget(origin: FocusOrigin): HTMLElement | null {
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
