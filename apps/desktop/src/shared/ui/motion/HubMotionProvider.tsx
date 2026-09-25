// The appearance and motion provider mounted by `mountDesktopApp`: the
// appearance engine (`AppearanceProvider`) around `motion`'s configuration,
// whose reduced-motion switch follows the effective motion on <html>.

import { MotionConfig } from "motion/react";
import type { ReactNode } from "react";
import { useStore } from "zustand";

import { AppearanceProvider } from "../../theme/AppearanceProvider";
import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { hubMotionTransitions } from "./motionConfig";

export function HubMotionProvider({ children }: { children: ReactNode }) {
  const motion = useStore(appliedAppearanceStore, (state) => state.effective.motion);
  return (
    <AppearanceProvider>
      <MotionConfig
        reducedMotion={motion === "reduced" ? "always" : "never"}
        transition={hubMotionTransitions.utility}
      >
        {children}
      </MotionConfig>
    </AppearanceProvider>
  );
}
