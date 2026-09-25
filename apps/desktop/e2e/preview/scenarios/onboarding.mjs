// P10's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's onboarding flow (`features/onboarding/*`) and the
// pairing script `pairing-backend.mjs` scripts for the joiner side; P10
// extends this to the full list (the experience step, the pre-product
// frame, the handoff, and so on) once it builds them.
//
// The `onboarding-pairing-*` ids drive `pairing-backend.mjs`'s named
// scripts (see its header) through `steps`: each opens onboarding, starts
// pairing, then steps `resume_device_pairing` forward to land on the named
// state. `onboarding-pairing-waiting` needs no steps beyond starting a
// pairing session, since that is a session's first state.

const startPairing = { kind: "click", role: "button", nameKey: "onboarding.pairThisDevice" };

export const ONBOARDING_SCENARIOS = [
  { id: "startup-loading", world: "startup" },
  { id: "onboarding-entry", world: "onboarding" },
  { id: "onboarding-import", world: "onboarding", steps: [{ kind: "click", role: "button", nameKey: "onboarding.importWithSeed" }] },
  { id: "onboarding-pairing-waiting", world: "onboarding", steps: [startPairing] },
];
