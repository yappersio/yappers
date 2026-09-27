// The handoff slot (design-system 5.3.7): the end of onboarding into Home.
// `ShellGate` mounts the slot; P10's `OnboardingRoute` registers its
// `HandoffHost` here at module scope, and the gate imports that route, so
// the registration is always in place before the slot first renders. The
// test hooks (the skip switch, the `hub:onboarding-handoff` and
// `hub:visual-lifecycle` events) belong to the handoff component.

import { useSyncExternalStore, type ComponentType } from "react";

export interface HandoffProps {
  /** Called once the product shell is on screen and the handoff has let go. */
  onComplete(): void;
}

let registered: ComponentType<HandoffProps> | null = null;
const listeners = new Set<() => void>();

/** Registers the handoff component (P10's `HandoffHost`); returns the unregistration. */
export function registerHandoff(component: ComponentType<HandoffProps>): () => void {
  registered = component;
  for (const listener of listeners) listener();
  return () => {
    if (registered !== component) return;
    registered = null;
    for (const listener of listeners) listener();
  };
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function HandoffSlot({ onComplete }: HandoffProps) {
  const Handoff = useSyncExternalStore(
    subscribe,
    () => registered,
    () => registered,
  );
  return Handoff === null ? null : <Handoff onComplete={onComplete} />;
}
