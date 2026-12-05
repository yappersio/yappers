import { useEffect } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { clearOutage, connectivityNotice, connectivityStore } from "./connectivityModel";

const CONNECTIVITY_TOAST_KEY = "connectivity";
/** How long "Back online" stays before it goes. */
export const BACK_ONLINE_SHOWN_MS = 3_000;

/**
 * The app-wide connection notice: a lasting warning toast while the device is offline
 * ("You're offline..."), "Reconnecting..." once the system is back but the network service is
 * not ready yet, and a short "Back online". Renders nothing of its own; the toast deck is the one
 * notice region in every look and on the phone. Messages still queue as pending meanwhile.
 */
export function ConnectivityNotice() {
  const { messages } = useI18n();
  const text = messages.network;
  const online = useStore(connectivityStore, (state) => state.online);
  const hadOffline = useStore(connectivityStore, (state) => state.hadOffline);
  const network = useCanonicalStore((state) =>
    state.loadState.kind === "ready" ? state.loadState.snapshot.backend.network.state : null,
  );
  const kind = connectivityNotice({ online, hadOffline, network });

  useEffect(() => {
    if (kind === null) return;
    const id = toast.show({
      tone: kind === "back" ? "positive" : "warning",
      title: kind === "offline" ? text.offlineNotice : kind === "reconnecting" ? text.reconnectingNotice : text.backOnlineNotice,
      dedupeKey: CONNECTIVITY_TOAST_KEY,
      owner: "connectivity",
      duration: kind === "back" ? BACK_ONLINE_SHOWN_MS : "persistent",
      onDismiss: kind === "back" ? clearOutage : undefined,
    });
    return () => toast.dismiss(id);
  }, [kind, text.offlineNotice, text.reconnectingNotice, text.backOnlineNotice]);

  return null;
}
