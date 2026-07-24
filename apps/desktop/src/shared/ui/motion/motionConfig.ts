import type { MotionConfigProps } from "motion/react";

export const hubMotionTransitions = {
  control: {
    duration: 0.18,
    ease: [0.22, 1, 0.36, 1],
  },
  utility: {
    duration: 0.26,
    ease: [0.16, 1, 0.3, 1],
  },
} satisfies Record<string, NonNullable<MotionConfigProps["transition"]>>;

export function hubRevealAnimation(reducedMotion: boolean) {
  if (reducedMotion) {
    return {
      initial: { opacity: 0 },
      animate: { opacity: 1 },
      exit: { opacity: 0 },
    };
  }
  return {
    initial: { opacity: 0, y: 8 },
    animate: { opacity: 1, y: 0 },
    exit: { opacity: 0, y: -4 },
  };
}

export function hubShellHandoffAnimation(reducedMotion: boolean) {
  if (reducedMotion) {
    return {
      initial: { opacity: 1 },
      animate: { opacity: 1 },
    };
  }
  return {
    initial: { opacity: 0.96, y: 6 },
    animate: { opacity: 1, y: 0 },
  };
}
