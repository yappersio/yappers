// P10's scenario catalogue (hub-rebuild-plan.md 6.3): the pre-product
// screens. Every onboarding start opens on "Pick your experience", so each
// later screen first presses Continue there. The create path runs on
// product-shell-mock.mjs's `create_account` (the backup reveal and check);
// the joiner side plays pairing-backend.mjs's default script, whose first
// state is waiting. The later pairing states (catching up, installing,
// cancelling, expired, failed, recovery, discard) need a step that picks a
// pairing script and resumes it, which the preview's step runner does not
// offer yet (reported to P0).

const pickExperience = { kind: "click", role: "button", nameKey: "onboarding.continue" };
const startPairing = { kind: "click", role: "button", nameKey: "onboarding.pairThisDevice" };
const createAccount = { kind: "click", role: "button", nameKey: "onboarding.createAccount" };

export const ONBOARDING_SCENARIOS = [
  { id: "startup-loading", world: "startup" },
  { id: "onboarding-experience", world: "onboarding" },
  { id: "onboarding-entry", world: "onboarding", steps: [pickExperience] },
  {
    id: "onboarding-import",
    world: "onboarding",
    steps: [pickExperience, { kind: "click", role: "button", nameKey: "onboarding.importWithSeed" }],
  },
  { id: "onboarding-pairing-waiting", world: "onboarding", steps: [pickExperience, startPairing] },
  { id: "onboarding-backup-reveal", world: "onboarding", steps: [pickExperience, createAccount] },
  {
    id: "onboarding-backup-verify",
    world: "onboarding",
    steps: [pickExperience, createAccount, { kind: "click", role: "button", nameKey: "onboarding.backedUp" }],
  },
];
