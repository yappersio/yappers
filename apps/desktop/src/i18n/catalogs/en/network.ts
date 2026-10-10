// Catalog for the settings page's network section and the relay notices
// (plan slice N1): the default relays or your own, the relay tests, what the
// relays do now, and the notices when Hub falls back to the default relays
// and returns. The restart question is asked by the mailbox section too
// (test round 1, T39): both apply at a network start.

import type { RelayTestError } from "../../../bridge/relaySettingsBridge";
import type {
  RelayListError,
  RelayUrlError,
} from "../../../features/settings/relaySettingsModel";

export const networkMessages = {
  title: "Relays",
  description:
    "Relays carry your connections when your devices can't reach others directly.",
  explanation:
    "Others still reach you whichever relays they use. If your relay stops answering, Yappers switches to the default relays and back by itself.",
  choicesLabel: "Choose your relays",
  defaultRelays: "Default relays",
  defaultRelaysHint: (host: string) =>
    `Yappers's relay (${host}) first, then n0's public relays as a fallback. Nothing to set up.`,
  ownRelays: "Your own relays",
  ownRelaysHint: "Up to three relays you run yourself.",
  statusOff: "Relays are off while the network isn't running.",
  statusLocalOnly: "Relays are off on the local network.",
  statusDefault: "Using the default relays.",
  statusConnecting: "Connecting to your relay...",
  statusFallbackConnecting: "Connecting to the default relays...",
  statusCustom: (host: string) => `Using your relay (${host}).`,
  statusFallenBack: "Your relay isn't answering, so Yappers is using the default relays.",
  statusApplying: "Applying...",
  urlLabel: (position: number) => `Relay ${position}`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Add a relay",
  removeRelay: (position: number) => `Remove relay ${position}`,
  test: "Test",
  testing: "Testing...",
  connected: (time: string) => `Connected in ${time} ms`,
  testFailed: (error: RelayTestError): string => {
    switch (error) {
      case "invalid_url":
        return "This isn't a relay address Yappers can use.";
      case "unreachable":
        return "The relay didn't answer.";
      case "unavailable":
        return "The relay couldn't be tested right now. Try again.";
    }
  },
  urlError: (error: RelayUrlError): string => {
    switch (error) {
      case "invalid":
        return "Enter an address such as https://relay.example.org, with nothing after the host and port.";
      case "scheme":
        return "Use an https:// address. Only a relay on this computer may use http://.";
      case "too_long":
        return "This address is too long.";
      case "duplicate":
        return "This relay is already in the list.";
    }
  },
  listError: (error: RelayListError): string => {
    switch (error) {
      case "empty":
        return "Add at least one relay.";
      case "too_many":
        return "Yappers takes up to three relays.";
    }
  },
  refusal: (code: string): string => {
    switch (code) {
      case "relay_settings_unavailable":
        return "Network settings can't be changed right now. Try again.";
      default:
        return "Network settings couldn't be saved. Try again.";
    }
  },
  save: "Save",
  saved: "Network settings saved.",
  dropCustomTitle: "Use the default relays?",
  dropCustomDescription: "Your own relays are removed from this device.",
  dropCustomConfirm: "Use default relays",
  loadError: "Network settings couldn't be loaded.",
  restartTitle: "Restart the network connection?",
  restartDescription:
    "Applying this restarts Yappers's connection for a moment. Voice calls and file transfers in progress are interrupted.",
  restartInCallDescription:
    "You're in a call, and applying this disconnects it. File transfers in progress are interrupted too.",
  restartConfirm: "Apply and restart",
  restartStale:
    "The settings changed while you were deciding, so nothing was applied. Check them and apply again.",
  toastFellBack: (host: string | null): string =>
    host === null
      ? "Your relays aren't answering. Yappers switched to the default relays."
      : `Your relay ${host} isn't answering. Yappers switched to the default relays.`,
  toastRecovered: (host: string) => `Your relay ${host} is answering again. Yappers is using it.`,
  toastDismiss: "Dismiss",
} as const;
