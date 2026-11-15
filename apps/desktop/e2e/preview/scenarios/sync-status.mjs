// The logo's sync status in each state, opened as a reader opens it: a hover
// previews it on desktop and a click pins it; on a phone the click opens its
// sheet. `syncState` is read by `sync-status-backend.mjs`.

const OPEN = [
  { kind: "click-target", selector: "[data-sync-logo-trigger]" },
  { kind: "wait", ms: 500 },
];

export const SYNC_STATUS_SCENARIOS = [
  { id: "sync-status-idle", world: "default", route: "/home", params: { syncState: "idle" }, steps: OPEN },
  { id: "sync-status-syncing", world: "default", route: "/home", params: { syncState: "syncing" }, steps: OPEN },
  { id: "sync-status-offline", world: "default", route: "/home", params: { syncState: "offline" }, steps: OPEN },
  { id: "sync-status-uploading", world: "default", route: "/home", params: { syncState: "uploading" }, steps: OPEN },
  { id: "sync-status-call", world: "default", route: "/home", params: { syncState: "call" }, steps: OPEN },
  {
    id: "sync-status-hover",
    world: "default",
    route: "/home",
    params: { syncState: "syncing" },
    steps: [
      { kind: "hover-target", selector: "[data-sync-logo-trigger]" },
      { kind: "wait", ms: 500 },
    ],
  },
  {
    id: "sync-status-open-downloads",
    world: "default",
    route: "/home",
    params: { syncState: "uploading" },
    steps: [
      { kind: "click-target", selector: "[data-sync-logo-trigger]" },
      { kind: "wait", ms: 300 },
      { kind: "click", role: "button", nameKey: "syncStatus.files.openDownloads" },
      { kind: "wait-for", selector: "[data-downloads-centre]" },
      { kind: "wait", ms: 300 },
    ],
  },
];
