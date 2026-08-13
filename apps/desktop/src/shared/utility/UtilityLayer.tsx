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
  const focusReturnTarget = useUtilityStore(
    (state) => state.focusReturnTarget,
  );
  const modalOpen = useUtilityStore((state) => state.modal.status === "open");
  const clearFocusReturn = useUtilityStore(
    (state) => state.clearFocusReturn,
  );

  useEffect(() => {
    function dismissUtility(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      if (utilityStore.getState().command.status === "open") return;
      const outcome = utilityStore.getState().dismissTop();
      if (outcome.status === "none") return;
      event.preventDefault();
      event.stopPropagation();
    }
    window.addEventListener("keydown", dismissUtility, true);
    return () => window.removeEventListener("keydown", dismissUtility, true);
  }, []);

  useEffect(() => {
    if (focusReturn === null) return;
    const timeout = window.setTimeout(() => {
      const target = focusTarget(focusReturn, focusReturnTarget);
      target?.focus();
      clearFocusReturn();
    }, 0);
    return () => window.clearTimeout(timeout);
  }, [clearFocusReturn, focusReturn, focusReturnTarget]);

  useEffect(() => {
    if (!modalOpen) return;
    const targets = [
      ...document.querySelectorAll<HTMLElement>(
        ".product-topbar, .hub-dock, .product-view",
      ),
    ];
    const previous = targets.map((target) => target.inert);
    targets.forEach((target) => {
      target.inert = true;
    });
    return () => {
      targets.forEach((target, index) => {
        target.inert = previous[index] ?? false;
      });
    };
  }, [modalOpen]);

  return (
    <>
      <InspectorHost />
      <FloatingHost />
      <ModalHost />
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
  if (origin === "space-member-actions-trigger") {
    const memberRail = document.getElementById("space-member-rail");
    if (memberRail?.isConnected) return memberRail;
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
