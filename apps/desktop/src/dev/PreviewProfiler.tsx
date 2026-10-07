// Explicit preview instrumentation: never schedules a render, timer, subscription or network call.
import { Profiler, type ProfilerOnRenderCallback, type ReactNode } from "react";
import { createProfileMetrics } from "./profileMetrics";

declare global {
  interface Window {
    __HUB_REACT_PROFILE__?: ReturnType<typeof createProfileMetrics>;
  }
}

const onRender: ProfilerOnRenderCallback = (
  id, phase, actualDuration, baseDuration, startTime, commitTime,
) => window.__HUB_REACT_PROFILE__?.record({
  id, phase, actualDuration, baseDuration, startTime, commitTime,
});

/** Production's constant branch returns the original element without a profiler wrapper. */
export function profilePreview(id: string, children: ReactNode): ReactNode {
  if (!import.meta.env.DEV || import.meta.env.VITE_HUB_PREVIEW !== "1") return children;
  window.__HUB_REACT_PROFILE__ ??= createProfileMetrics();
  return <Profiler id={id} onRender={onRender}>{children}</Profiler>;
}
