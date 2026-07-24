import { MotionConfig } from "motion/react";
import type { ReactNode } from "react";

import { hubMotionTransitions } from "./motionConfig";
import { usePreferencesStore } from "../../../state/preferences/preferencesStore";

export function HubMotionProvider({ children }: { children: ReactNode }) {
  const motion = usePreferencesStore(
    (state) => state.preview?.motion ?? state.committed?.motion ?? "system",
  );
  return (
    <MotionConfig
      reducedMotion={motion === "reduced" ? "always" : "user"}
      transition={hubMotionTransitions.utility}
    >
      {children}
    </MotionConfig>
  );
}
