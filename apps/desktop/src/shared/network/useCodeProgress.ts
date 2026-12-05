import { useEffect, useState } from "react";

import { codeStep, nextCodeStepAt, type CodeStep } from "./codeProgress";
import type { NetworkPhase } from "./networkPhase";

/** The step of a code that is being made (`active`), from the network and the time it has taken; a new `resetKey` starts the clock again. */
export function useCodeProgress(active: boolean, network: NetworkPhase, resetKey: unknown = null): CodeStep {
  const [elapsed, setElapsed] = useState(0);
  useEffect(() => {
    setElapsed(0);
    if (!active) return;
    const startedAt = Date.now();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const arm = (now: number) => {
      const next = nextCodeStepAt(now);
      if (next === null) return;
      timer = setTimeout(() => {
        const at = Math.max(next, Date.now() - startedAt);
        setElapsed(at);
        arm(at);
      }, Math.max(0, next - now));
    };
    arm(0);
    return () => { if (timer !== undefined) clearTimeout(timer); };
  }, [active, resetKey]);
  return codeStep(network, active ? elapsed : 0);
}
