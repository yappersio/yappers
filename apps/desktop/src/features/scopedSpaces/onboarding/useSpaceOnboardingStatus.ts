// The local account's onboarding status of one Space (docs/design/space-onboarding.md): read when
// the Space shows and again whenever the Space's own scope changes (a newer version, a turn-off,
// the member's own acceptance). A status that cannot be read never holds the Space back
// (never-brick): `failed` shows the channels as if nothing were pending, and a late answer still
// wins. Only the Space's own scope counts, so a busy channel never asks again.

import { useCallback, useEffect, useRef, useState } from "react";

import { scopedSpaceOnboarding, type ScopedOnboardingStatus } from "../../../bridge/scopedOnboardingBridge";
import { useSpaceInvalidation } from "../useSpaceInvalidation";

/** How long the stage waits for the first answer before it shows the channels anyway. */
export const ONBOARDING_STATUS_PATIENCE_MS = 4_000;

export type OnboardingStatusPhase = "loading" | "ready" | "failed";

export interface SpaceOnboardingStatusView {
  /** The last status read; `null` until one was, and after a failure with none before. */
  status: ScopedOnboardingStatus | null;
  phase: OnboardingStatusPhase;
  /** Reads the status again; answers it, or `null` when it could not be read. */
  refresh(): Promise<ScopedOnboardingStatus | null>;
}

interface Held {
  spaceId: string;
  status: ScopedOnboardingStatus | null;
  phase: OnboardingStatusPhase;
}

export function useSpaceOnboardingStatus(spaceId: string, enabled: boolean): SpaceOnboardingStatusView {
  const [held, setHeld] = useState<Held>({ spaceId, status: null, phase: "loading" });
  const generation = useRef(0);

  const read = useCallback((): Promise<ScopedOnboardingStatus | null> => {
    const current = generation.current + 1;
    generation.current = current;
    return scopedSpaceOnboarding(spaceId).then(
      (status) => {
        if (generation.current === current) setHeld({ spaceId, status, phase: "ready" });
        return status;
      },
      () => {
        if (generation.current === current) {
          setHeld((before) => ({ spaceId, status: before.spaceId === spaceId ? before.status : null, phase: "failed" }));
        }
        return null;
      },
    );
  }, [spaceId]);

  useEffect(() => {
    if (!enabled) return undefined;
    void read();
    return () => {
      generation.current += 1;
    };
  }, [enabled, read]);

  useSpaceInvalidation(
    spaceId,
    () => {
      if (enabled) void read();
    },
    undefined,
    { spaceOnly: true },
  );

  const sameSpace = held.spaceId === spaceId;
  const phase = sameSpace ? held.phase : "loading";
  useEffect(() => {
    if (!enabled || phase !== "loading") return undefined;
    const timer = window.setTimeout(() => {
      setHeld((before) =>
        before.phase === "loading" || before.spaceId !== spaceId
          ? { spaceId, status: null, phase: "failed" }
          : before,
      );
    }, ONBOARDING_STATUS_PATIENCE_MS);
    return () => window.clearTimeout(timer);
  }, [enabled, phase, spaceId]);

  return { status: sameSpace ? held.status : null, phase, refresh: read };
}
