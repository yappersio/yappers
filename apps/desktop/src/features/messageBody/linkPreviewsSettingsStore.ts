// The host's link preview setting (M10): `previews` is the reader's choice in effect (links they
// send get a preview, and the previews others embed show); `allowed` is whether this device may
// build or dial anything now, which Private mode refuses whatever the choice. A received preview
// fetches nothing, so Private mode still shows it. The host is the only owner: no preview choice
// is kept in this device's browser storage.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  linkPreviewsGet,
  linkPreviewsSet,
  type LinkPreviewsSetting,
} from "../../bridge/linkPreviewBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import type { ConnectionPrivacySettings } from "../../bridge/connectionPrivacyBridge";
import { connectionPrivacyStore } from "../connectionPrivacy/connectionPrivacyStore";

export interface LinkPreviewsState {
  setting: LinkPreviewsSetting | null;
  loading: boolean;
  error: string | null;
  load(): Promise<void>;
  setEnabled(enabled: boolean): Promise<void>;
}

export type LinkPreviewsStore = StoreApi<LinkPreviewsState>;

export function createLinkPreviewsStore(
  read: () => Promise<LinkPreviewsSetting> = linkPreviewsGet,
  write: (enabled: boolean) => Promise<LinkPreviewsSetting> = linkPreviewsSet,
): LinkPreviewsStore {
  let loading: Promise<void> | null = null;
  return createStore<LinkPreviewsState>()((set) => ({
    setting: null,
    loading: false,
    error: null,
    load() {
      if (loading !== null) return loading;
      set({ loading: true });
      loading = read().then(
        (setting) => set({ setting, loading: false, error: null }),
        (error: unknown) => set({ loading: false, error: commandErrorCode(error) }),
      ).finally(() => { loading = null; });
      return loading;
    },
    async setEnabled(enabled) {
      try {
        const setting = await write(enabled);
        set({ setting, error: null });
      } catch (error) {
        set({ error: commandErrorCode(error) });
        throw error;
      }
    },
  }));
}

export const linkPreviewsStore = createLinkPreviewsStore();

export function useLinkPreviewsSetting(): LinkPreviewsState {
  return useStore(linkPreviewsStore);
}

/** Whether the previews others embed in their messages show: the reader's choice in effect. */
export const previewsEnabled = (state: LinkPreviewsState): boolean =>
  state.setting?.previews ?? false;

/**
 * Whether this device may build or dial a preview now. `allowed`, not `previews`: Private mode
 * keeps the reader's explicit choice but builds and dials nothing, and the UI must not offer it.
 */
export const previewsAllowed = (state: LinkPreviewsState): boolean =>
  state.setting?.allowed ?? false;

export function usePreviewsEnabled(): boolean {
  return useStore(linkPreviewsStore, previewsEnabled);
}

export function usePreviewsAllowed(): boolean {
  return useStore(linkPreviewsStore, previewsAllowed);
}

/** Whether this device may load a preview now: the host's link preview setting and Private mode. */
export type JoinPreviewAccess = "allowed" | "off" | "private";

/**
 * The access the host's settings give (pure): Private mode refuses every preview, previews turned
 * off refuse them too. Unknown settings count as allowed; a refusal then still reads as previews
 * off (`link_previews_off`).
 */
export function previewAccessFor(
  setting: LinkPreviewsSetting | null,
  privacy: ConnectionPrivacySettings | null,
): JoinPreviewAccess {
  if (privacy?.connectionPrivacy === "private") return "private";
  if (setting === null || setting.allowed) return "allowed";
  // `previews` on but not allowed: only Private mode does that.
  return setting.previews ? "private" : "off";
}

/** The join screen's preview access, read from the host's link preview setting and Private mode. */
export function usePreviewAccess(): JoinPreviewAccess {
  const setting = useStore(linkPreviewsStore, (state) => state.setting);
  const privacy = useStore(connectionPrivacyStore, (state) => state.settings);
  useEffect(() => {
    if (linkPreviewsStore.getState().setting === null) void linkPreviewsStore.getState().load();
  }, []);
  return previewAccessFor(setting, privacy);
}
