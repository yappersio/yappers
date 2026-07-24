import { MotionConfig } from "motion/react";
import type { ReactNode } from "react";

import { hubMotionTransitions } from "./motionConfig";

export function HubMotionProvider({ children }: { children: ReactNode }) {
  return (
    <MotionConfig
      reducedMotion="user"
      transition={hubMotionTransitions.utility}
    >
      {children}
    </MotionConfig>
  );
}
