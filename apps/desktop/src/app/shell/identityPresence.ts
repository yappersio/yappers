import type { PresenceSettings } from "../../bridge/scopedPresenceBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";

export type IdentityPresence = "online" | "invisible" | "offline" | "unknown";

/**
 * The dot's state. While the presence settings are still read (`loading`), it shows the network's
 * own state; settings that could not be read, or a save whose outcome is unknown, are unknown.
 */
export function identityPresence(
  online: boolean | null,
  settings: PresenceSettings | null,
  uncertain = false,
  loading = false,
): IdentityPresence {
  if (online === false) return "offline";
  if (online === null || uncertain) return "unknown";
  if (settings === null) return loading ? "online" : "unknown";
  return settings.shareStatus ? "online" : "invisible";
}

export function identityPresenceMenu(
  text: MessageCatalog["shell"]["identity"],
  settings: PresenceSettings | null,
  update: (patch: Partial<PresenceSettings>) => void,
  retry?: () => void,
): HubMenuEntry[] {
  const choices: HubMenuEntry = {
    // The visible parent group names this scope; avoid a duplicate nested announcement.
    kind: "radio-group", id: "device-presence-choices", label: "",
    value: settings === null ? "" : settings.shareStatus ? "online" : "invisible",
    items: [
      { value: "online", label: text.online, disabled: settings === null },
      { value: "invisible", label: text.appearOffline, disabled: settings === null },
    ],
    onValueChange(value) {
      if (settings !== null && (value === "online" || value === "invisible")) update({ shareStatus: value === "online" });
    },
  };
  return [{ kind: "group", id: "device-presence", label: text.deviceOnly, items: [choices] },
    ...(retry === undefined ? [] : [{ id: "retry-presence", label: text.retryStatus, onSelect: retry }])];
}
