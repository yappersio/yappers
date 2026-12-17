// P8's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Devices and Activity UI (`features/devices/*`,
// `features/activity/*`); P8 extends this to the full list (pairing, the
// admin flow, revoke, activity filters and details) once it rebuilds these
// screens.

const pairDevice = { kind: "click", role: "button", nameKey: "devices.pairDevice" };
const enterPairingCode = { kind: "click", role: "button", nameKey: "devices.pairingEnterCode" };
const fillPairingCode = { kind: "fill", selector: '[data-scope="dialog"] textarea', value: "hubpair:7f3k9qrtxmqp" };
// The dialog opens on "paste the new device's code" beside "Show a code instead" (UX LOW).
const showCode = { kind: "click", role: "button", nameKey: "devices.showCodeInstead" };
const restoreDeviceReviewToast = '[data-scope="toast"][data-part="action"]';

export const DEVICES_ACTIVITY_SCENARIOS = [
  // UX LOW: the approver's dialog opens on "paste the new device's code" (short or long)
  // beside "Show a code instead".
  { id: "devices-pairing-form", world: "default", route: "/devices", steps: [pairDevice,
    { kind: "wait-for", selector: '[data-scope="dialog"] textarea' }] },
  {
    id: "devices-pairing-code",
    world: "default",
    route: "/devices",
    pairingInvitation: "shown",
    steps: [pairDevice, showCode,
      { kind: "wait-for", selector: '[data-scope="pairing"][data-part="countdown"]' }],
  },
  {
    id: "devices-pairing-code-connecting",
    world: "default",
    route: "/devices",
    pairingInvitation: "connecting",
    steps: [pairDevice, showCode,
      { kind: "wait-for", selector: '[data-part="step"]' }],
  },
  {
    id: "devices-pairing-word-pick",
    world: "default",
    route: "/devices",
    pairingApproval: "waiting",
    pairingInvitation: "connecting",
    steps: [pairDevice, showCode,
      { kind: "wait-for", selector: '[data-part="word-pick"]' }],
  },
  {
    id: "devices-pairing-code-mobile",
    world: "default",
    route: "/devices",
    pairingInvitation: "shown",
    steps: [pairDevice, showCode,
      { kind: "wait-for", selector: '[data-scope="pairing"][data-part="countdown"]' }],
  },
  {
    id: "devices-pairing-code-connecting-mobile",
    world: "default",
    route: "/devices",
    pairingInvitation: "connecting",
    steps: [pairDevice, showCode,
      { kind: "wait-for", selector: '[data-part="step"]' }],
  },
  {
    id: "devices-pairing-word-pick-mobile",
    world: "default",
    route: "/devices",
    pairingApproval: "waiting",
    pairingInvitation: "connecting",
    steps: [pairDevice, showCode,
      { kind: "wait-for", selector: '[data-part="word-pick"]' }],
  },
  {
    id: "devices-pairing-approval",
    world: "default",
    route: "/devices",
    pairingApproval: "waiting",
    steps: [pairDevice, fillPairingCode,
      { kind: "wait-for", selector: '[data-part="comparison"][data-state="waiting"]' }],
  },
  {
    id: "devices-pairing-approval-confirmed",
    world: "default",
    route: "/devices",
    pairingApproval: "confirmed",
    steps: [pairDevice, fillPairingCode,
      { kind: "wait-for", selector: '[data-part="comparison"][data-state="confirmed"]' }],
  },
  {
    id: "devices-pairing-approval-mobile",
    world: "default",
    route: "/devices",
    pairingApproval: "waiting",
    steps: [pairDevice, enterPairingCode, fillPairingCode,
      { kind: "wait-for", selector: '[data-part="comparison"][data-state="waiting"]' }],
  },
  {
    id: "devices-pairing-approval-mobile-confirmed",
    world: "default",
    route: "/devices",
    pairingApproval: "confirmed",
    steps: [pairDevice, enterPairingCode, fillPairingCode,
      { kind: "wait-for", selector: '[data-part="comparison"][data-state="confirmed"]' }],
  },
  { id: "mobile-pair-device", world: "default", route: "/devices", steps: [
    { kind: "click", role: "button", nameKey: "devices.pairDevice" },
    { kind: "wait-for", selector: '[data-pairing-sheet]' },
  ] },
  { id: "devices", world: "default", route: "/devices" },
  { id: "devices-removal-removing", world: "default", route: "/devices", params: { deviceRemoval: "removing" } },
  { id: "devices-removal-publishing", world: "default", route: "/devices", params: { deviceRemoval: "publishing" } },
  { id: "devices-removal-failed", world: "default", route: "/devices", params: { deviceRemoval: "failed" } },
  {
    id: "devices-removal-failed-details",
    world: "default",
    route: "/devices",
    params: { deviceRemoval: "failed" },
    steps: [
      { kind: "click-target", selector: ".device-ledger-list > li:nth-child(2) .device-ledger-row" },
      { kind: "wait-for", selector: "[data-device-target]" },
    ],
  },
  {
    id: "restore-review-removal-failed",
    world: "default",
    route: "/devices",
    params: { restore: "installed", deviceRemoval: "failed", unusedDevices: "1" },
    steps: [
      { kind: "click", role: "button", nameKey: "settings.accountBackupFinishImport" },
      { kind: "wait-for", selector: restoreDeviceReviewToast },
      { kind: "click-target", selector: restoreDeviceReviewToast },
      { kind: "wait-for", selector: '[data-scope="restore-devices"][data-removal="failed"]' },
    ],
  },
  { id: "devices-only-this", world: "empty", route: "/devices" },
  { id: "activity", world: "default", route: "/activity" },
  { id: "activity-loading", world: "loading", route: "/activity" },
];
