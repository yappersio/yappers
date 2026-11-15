// The sync status preview world: five content-free states (`?syncState=idle`,
// `syncing`, `offline`, `uploading` or `call`), each a real `sync_status` DTO
// the status popover renders. `__HUB_PREVIEW__.syncStatus.set(name)` changes it
// live and sends `sync-status-changed`, as the host does.
import { LOCAL_ACCOUNT_ID } from "./fixtures/people.mjs";
import { minutesAgo } from "./ids.mjs";

export const SYNC_PREVIEW_STATES = ["idle", "syncing", "offline", "uploading", "call"];

const base = {
  accountId: LOCAL_ACCOUNT_ID,
  sessionId: 1,
  connection: "online_direct",
  devices: { total: 3, syncingWith: null },
  spaces: { total: 5, catchingUp: 0, recordsToFetch: null },
  messages: { waiting: 0, checkedAtMs: minutesAgo(2) },
  files: null,
  backup: { lastBackupAtMs: minutesAgo(65), holdingFor: 2 },
  call: null,
};

function stateDto(state) {
  switch (state) {
    case "syncing":
      return {
        ...base,
        devices: { total: 3, syncingWith: "Caner's laptop" },
        spaces: { total: 5, catchingUp: 2, recordsToFetch: 128 },
        messages: { waiting: 1, checkedAtMs: minutesAgo(0.5) },
      };
    case "offline":
      return {
        ...base,
        connection: "offline",
        spaces: { total: 3, catchingUp: 1, recordsToFetch: null },
        messages: { waiting: 2, checkedAtMs: minutesAgo(12) },
        backup: { lastBackupAtMs: minutesAgo(180), holdingFor: 1 },
      };
    case "uploading":
      return {
        ...base,
        connection: "online_servers",
        devices: { total: 2, syncingWith: null },
        spaces: { total: 4, catchingUp: 0, recordsToFetch: null },
        messages: { waiting: 1, checkedAtMs: minutesAgo(1) },
        files: { uploads: 2, downloads: 1, transferredBytes: 3_400_000, totalBytes: 8_200_000 },
      };
    case "call":
      return {
        ...base,
        messages: { waiting: 0, checkedAtMs: minutesAgo(1) },
        call: { people: 3 },
      };
    case "idle":
    default:
      return { ...base };
  }
}

export function createSyncStatusBackend({ emit, state = "idle" }) {
  let current = SYNC_PREVIEW_STATES.includes(state) ? state : "idle";
  return {
    status() {
      return stateDto(current);
    },
    set(next) {
      if (!SYNC_PREVIEW_STATES.includes(next)) throw new Error(`unknown sync state ${next}`);
      current = next;
      emit("sync-status-changed", this.status());
    },
    current() {
      return current;
    },
  };
}
