// The handoff slot (design-system 5.3.7): the end of onboarding into Home.
// `ShellGate` mounts the slot; P10 registers its `HandoffHost` here and
// never edits the gate. Until then the slot renders today's
// `OnboardingHandoff`. The test hooks stay: the skip switch and the
// `hub:onboarding-handoff` and `hub:visual-lifecycle` events belong to the
// handoff component.

import { useSyncExternalStore, type ComponentType } from "react";

import { OnboardingHandoff } from "../../features/onboarding/visual/OnboardingHandoff";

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
  const Component = Handoff ?? OnboardingHandoff;
  return <Component onComplete={onComplete} />;
}
