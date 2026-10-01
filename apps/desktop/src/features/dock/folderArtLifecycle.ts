import type { StoreApi } from "zustand/vanilla";

import type { UiLayoutState } from "../../state/layout/uiLayoutStore";
import type { FolderArtState } from "./folderArtStore";

/** Only a committed current-account folder set can prune local images; unrelated layout writes do no work. */
export function createFolderArtLayoutSync(accountId: string, store: StoreApi<FolderArtState>) {
  let folders: NonNullable<UiLayoutState["document"]>["dock"]["folders"] | null = null;
  const deactivate = () => {
    folders = null;
    if (store.getState().accountId === accountId) store.getState().deactivate();
  };
  return {
    sync(state: Pick<UiLayoutState, "accountId" | "document" | "hydration">) {
      if (state.accountId !== accountId || state.hydration !== "ready" || state.document?.accountId !== accountId) {
        deactivate();
        return;
      }
      if (folders === state.document.dock.folders) return;
      folders = state.document.dock.folders;
      store.getState().hydrate(accountId, Object.keys(folders));
    },
    release: deactivate,
  };
}
