import { useStore } from "zustand";

import { useI18n } from "../../../i18n/I18nProvider";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { HubSwitch } from "../../ui/primitive/HubSwitch";
import { relayLabelsStore, previewRelayLabels } from "./labels";

/** Relay's header row: names while they fit, or icons at every width (desktop only). */
export function RelayAppearanceSettings() {
  const { messages } = useI18n();
  const value = useStore(relayLabelsStore, (state) => state.value);
  if (isMobileRuntime()) return null;
  return (
    <HubSwitch
      checked={value === "on"}
      label={messages.settings.relayLabels}
      onCheckedChange={(on) => previewRelayLabels(on ? "on" : "off")}
    />
  );
}
