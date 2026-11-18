// The preview harness's public surface (typed in index.d.mts): what the
// dev-only preview entry (`src/dev/previewBackend.ts`), its tests and the
// capture script import.

import { LOCAL_ACCOUNT_ID, LOCAL_DEVICE_ID } from "./fixtures/people.mjs";
import { accountId, categoryId, channelId, roleId, spaceId } from "./ids.mjs";

export { createDirectMessageBackend } from "./dm-backend.mjs";
export { MOCKUP_EXPERIENCES, MOCKUP_EXPERIENCE_KEYS } from "./fixtures/mockups.mjs";
export { BASE_TIME_MS, PREVIEW_SLOT, previewAccountKey } from "./ids.mjs";
export { WORK_ACCOUNT_SLOT } from "./fixtures/accounts.mjs";
export { installPreviewBackend } from "./install-preview.mjs";
export { createPairingBackend, PAIRING_SCRIPT_NAMES } from "./pairing-backend.mjs";
export {
  buildPreviewWorld,
  catalogueIdsForPackage,
  PREVIEW_SCENARIO_NAMES,
  PREVIEW_SCENARIOS,
  resolveCatalogueScenario,
  resolvePreviewScenario,
  SCENARIO_CATALOGUE,
  SCENARIO_MODULE_OWNERS,
} from "./scenarios.mjs";
export { createScopedBackend } from "./scoped-backend.mjs";
export { createSalvageBackend } from "./salvage-backend.mjs";
export { createSyncStatusBackend, SYNC_PREVIEW_STATES } from "./sync-status-backend.mjs";

/** The fixtures' ids by readable key, e.g. `previewIds.channel("tokyo", "general")`. */
export const previewIds = {
  localAccountId: LOCAL_ACCOUNT_ID,
  localDeviceId: LOCAL_DEVICE_ID,
  account: accountId,
  space: spaceId,
  channel: channelId,
  category: categoryId,
  role: roleId,
};
