// P8's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Devices and Activity UI (`features/devices/*`,
// `features/activity/*`); P8 extends this to the full list (pairing, the
// admin flow, revoke, activity filters and details) once it rebuilds these
// screens.

export const DEVICES_ACTIVITY_SCENARIOS = [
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
      { kind: "click", role: "button", nameKey: "devices.restore.continue" },
      { kind: "wait-for", selector: '[data-scope="restore-devices"]' },
    ],
  },
  { id: "devices-only-this", world: "empty", route: "/devices" },
  { id: "activity", world: "default", route: "/activity" },
  { id: "activity-loading", world: "loading", route: "/activity" },
];
