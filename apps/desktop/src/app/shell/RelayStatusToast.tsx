import { useEffect } from "react";

import {
  getRelaySettings,
  listenForRelayStatus,
  type RelayNotice,
  type RelayStatusEvent,
} from "../../bridge/relaySettingsBridge";
import { relayHost } from "../../features/settings/relaySettingsModel";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";

/** The dedupe key every relay notice shares, so a newer one replaces an older still on screen (plan slice N1). */
export const RELAY_TOAST_DEDUPE_KEY = "relay-status";

/** One relay notice, resolved to its wording inputs. */
export interface RelayToast {
  notice: Exclude<RelayNotice, null>;
  /** The relay's host, or `null` for a fallback from more than one relay, or a recovery with none reported. */
  host: string | null;
}

/**
 * The toast `event` brings, or `null` for an event with no notice. A fallback
 * names the custom relay only when there is exactly one (`customUrls`, read
 * from the settings, since the event itself does not carry the list); a
 * recovery names the custom relay now back in use.
 */
export function relayToastFor(
  event: RelayStatusEvent,
  customUrls: readonly string[] | null,
): RelayToast | null {
  switch (event.notice) {
    case null:
      return null;
    case "fell_back": {
      const [only, ...others] = customUrls ?? [];
      return {
        notice: "fell_back",
        host: only !== undefined && others.length === 0 ? relayHost(only) : null,
      };
    }
    case "recovered":
      return {
        notice: "recovered",
        host: event.status.home === null ? null : relayHost(event.status.home),
      };
    case "last_resort":
    case "last_resort_ended":
    case "reconnected":
      return { notice: event.notice, host: null };
  }
}

/** A toast's words (design-system 7.6): the deck's own region announces it, so this is the title only. */
export function relayToastMessage(toast: RelayToast, text: MessageCatalog["network"]): string {
  switch (toast.notice) {
    case "fell_back":
      return text.toastFellBack(toast.host);
    case "recovered":
      return text.toastRecovered(toast.host ?? "");
    case "last_resort":
      return text.toastLastResort;
    case "last_resort_ended":
      return text.toastLastResortEnded;
    case "reconnected":
      return text.toastReconnected;
  }
}

/**
 * Bridges the backend's `relay-status-changed` event (plan slice N1) to
 * P1C's toast deck: a warning toast when Hub falls back to the default
 * relays, a positive one when the chosen relay answers again. Renders
 * nothing of its own; the deck is the one region, one live region
 * (design-system 7.6's `announceToast`) and one timer every other toast in
 * the app already shares, replacing this component's own former view,
 * timer and region (design-system 6.45).
 */
export function RelayStatusToast() {
  const { messages } = useI18n();

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    let latest = 0;
    listenForRelayStatus((event) => {
      if (event.notice === null) return;
      latest += 1;
      const generation = latest;
      // A notice a newer one overtook while the settings loaded is dropped.
      const settle = (customUrls: readonly string[] | null) => {
        if (disposed || generation !== latest) return;
        const next = relayToastFor(event, customUrls);
        if (next === null) return;
        toast.show({
          tone: next.notice === "fell_back" || next.notice === "last_resort" ? "warning" : "positive",
          title: relayToastMessage(next, messages.network),
          dedupeKey: RELAY_TOAST_DEDUPE_KEY,
        });
      };
      if (event.notice === "fell_back") {
        getRelaySettings().then(
          (settings) => settle(settings.urls),
          () => settle(null),
        );
      } else {
        settle(null);
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [messages.network]);

  return null;
}
