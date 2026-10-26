// P8's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Devices and Activity UI (`features/devices/*`,
// `features/activity/*`); P8 extends this to the full list (pairing, the
// admin flow, revoke, activity filters and details) once it rebuilds these
// screens.

export const DEVICES_ACTIVITY_SCENARIOS = [
  { id: "mobile-pair-device", world: "default", route: "/devices", steps: [
    { kind: "click", role: "button", nameKey: "devices.pairDevice" },
    { kind: "wait-for", selector: '[role="dialog"] textarea' },
  ] },
  { id: "devices", world: "default", route: "/devices" },
  { id: "devices-only-this", world: "empty", route: "/devices" },
  { id: "activity", world: "default", route: "/activity" },
  { id: "activity-loading", world: "loading", route: "/activity" },
];
