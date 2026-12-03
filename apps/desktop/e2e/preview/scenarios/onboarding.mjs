// P10's scenario catalogue (hub-rebuild-plan.md 6.3): the pre-product
// screens. Every onboarding start opens on "Pick your experience", so each
// later screen first presses Continue there. The create path runs on
// product-shell-mock.mjs's `create_account` (the backup reveal and check);
// the joiner side plays pairing-backend.mjs's default script, whose first
// state is waiting. A "pairing-script" step picks another script first; the
// states a script reaches only by resuming (catching up, installing,
// cancelling, recovery, discard) need a resume step the runner does not
// offer yet (reported to P0).

const pickExperience = { kind: "click", role: "button", nameKey: "onboarding.continue" };
const pickPrivacy = { kind: "click", role: "button", nameKey: "onboarding.continue" };
const startPairing = { kind: "click", role: "button", nameKey: "onboarding.pairThisDevice" };
const createAccount = { kind: "click", role: "button", nameKey: "onboarding.createAccount" };
const skipPassword = { kind: "click", role: "button", nameKey: "lock.onboarding.skip" };

export const ONBOARDING_SCENARIOS = [
  { id: "mobile-pairing-qr", world: "onboarding", steps: [pickExperience,
    { kind: "wait-for", selector: '[data-step="connection-privacy"]' }, pickPrivacy,
    { kind: "wait-for", selector: '[data-step="chat-mode"]' }, pickExperience,
    { kind: "wait-for", selector: '[data-step="account"]' }, startPairing,
    { kind: "wait-for", selector: '[data-scope="qr-frame"][data-part="root"]' },
  ] },
  { id: "startup-loading", world: "startup" },
  { id: "startup-storage-optimizing", world: "startup-optimizing" },
  { id: "onboarding-experience", world: "onboarding" },
  {
    id: "onboarding-ready-mailbox",
    world: "onboarding-ready",
    steps: [
      { kind: "wait-for", selector: 'input[autocomplete="name"]' },
      { kind: "fill", selector: 'input[autocomplete="name"]', value: "Deniz" },
      { kind: "click", role: "button", nameKey: "onboarding.saveProfile" },
      { kind: "wait-for", selector: '[data-scope="onboarding-card"][data-step="ready"]' },
    ],
  },
  { id: "onboarding-connection-privacy", world: "onboarding", steps: [pickExperience] },
  { id: "onboarding-entry", world: "onboarding", steps: [pickExperience, pickPrivacy] },
  {
    id: "onboarding-import",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, { kind: "click", role: "button", nameKey: "onboarding.importWithSeed" }],
  },
  {
    id: "onboarding-import-source",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy,
      { kind: "click", role: "button", nameKey: "onboarding.importWithSeed" },
      { kind: "fill", selector: '[data-scope="seed-composer"] input', value: "abandon ability able about above absent absorb abstract absurd abuse access accident" },
      { kind: "click", role: "button", nameKey: "onboarding.continue" },
      { kind: "wait-for", selector: '[data-part="source-choices"]' }],
  },
  {
    id: "onboarding-import-source-mobile",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy,
      { kind: "wait-for", selector: '[data-step="chat-mode"]' }, pickExperience,
      { kind: "click", role: "button", nameKey: "onboarding.importWithSeed" },
      { kind: "fill", selector: '[data-scope="seed-composer"] input', value: "abandon ability able about above absent absorb abstract absurd abuse access accident" },
      { kind: "click", role: "button", nameKey: "onboarding.continue" },
      { kind: "wait-for", selector: '[data-part="source-choices"]' }],
  },
  {
    id: "onboarding-recovery-start-empty",
    world: "default",
    params: { recovery: "pending", recoverySource: "empty" },
    steps: [{ kind: "wait", ms: 10 }],
  },
  { id: "onboarding-pairing-waiting", world: "onboarding", steps: [pickExperience, pickPrivacy, startPairing] },
  {
    id: "onboarding-pairing-connecting",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, startPairing,
      { kind: "click-target", selector: '[data-part="trigger"]' },
      { kind: "fill", selector: 'textarea', value: "hubjoin:ybndrfg8ejkmcpqxot1uwisza345h769ybndrfg8ejkmc" },
      { kind: "wait-for", selector: '[data-part="step"]' }],
  },
  {
    id: "onboarding-pairing-connecting-mobile",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, pickExperience, startPairing,
      { kind: "click-target", selector: '[data-part="trigger"]' },
      { kind: "fill", selector: 'textarea', value: "hubjoin:ybndrfg8ejkmcpqxot1uwisza345h769ybndrfg8ejkmc" }],
  },
  {
    id: "onboarding-pairing-words",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, { kind: "pairing-script", name: "words" }, startPairing],
  },
  {
    id: "onboarding-pairing-words-confirmed",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, { kind: "pairing-script", name: "words" }, startPairing,
      { kind: "wait-for", selector: '[data-part="comparison"]' },
      { kind: "click", role: "button", nameKey: "onboarding.comparisonMatch" },
      { kind: "wait-for", selector: '[data-part="comparison"][data-state="confirmed"]' }],
  },
  {
    id: "onboarding-pairing-words-mobile",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, pickExperience,
      { kind: "pairing-script", name: "words" }, startPairing],
  },
  {
    id: "onboarding-pairing-words-mobile-confirmed",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, pickExperience,
      { kind: "pairing-script", name: "words" }, startPairing,
      { kind: "wait-for", selector: '[data-part="comparison"]' },
      { kind: "click", role: "button", nameKey: "onboarding.comparisonMatch" },
      { kind: "wait-for", selector: '[data-part="comparison"][data-state="confirmed"]' }],
  },
  {
    id: "onboarding-pairing-device-limit",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, { kind: "pairing-script", name: "deviceLimit" }, startPairing],
  },
  { id: "onboarding-password", world: "onboarding", steps: [pickExperience, pickPrivacy, createAccount] },
  { id: "onboarding-backup-reveal", world: "onboarding", steps: [pickExperience, pickPrivacy, createAccount, skipPassword] },
  {
    id: "onboarding-backup-verify",
    world: "onboarding",
    steps: [pickExperience, pickPrivacy, createAccount, skipPassword, { kind: "click", role: "button", nameKey: "onboarding.backedUp" }],
  },
];
