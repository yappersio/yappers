import { commandErrorMessage, serverLinkErrorCode } from "../../commandErrors";
// Catalog for the settings page's network section and the relay notices
// (plan slice N1): the default relays or your own, the relay tests, what the
// relays do now, and the notices when Hub falls back to the default relays
// and returns. The restart question is asked by the mailbox section too
// (test round 1, T39): both apply at a network start. "Add your server" takes
// the server link a self-hosting operator's install script prints (2026-10-14).

import type { RelayTestError } from "../../../bridge/relaySettingsBridge";
import type {
  RelayListError,
  RelayUrlError,
} from "../../../features/settings/relaySettingsModel";
import type { ServerLinkError } from "../../../features/settings/serverLinkModel";

export const networkMessages = {
  title: "Relays",
  description:
    "Relays carry your connections when your devices can't reach others directly.",
  explanation:
    "Your own relays take priority, followed by Space relays and Yappers relays. Others still reach you whichever relays they use.",
  choicesLabel: "Choose your relays",
  defaultRelays: "Default relays",
  defaultRelaysHint: "Space relays first, then Yappers relays (Europe, US).",
  ownRelays: "Your own relays",
  ownRelaysHint: "Up to three relays you run yourself.",
  statusOff: "Relays are off while the network isn't running.",
  statusLocalOnly: "Relays are off on the local network.",
  statusDefault: "Using the default relays.",
  statusConnecting: "Connecting to your relay...",
  statusFallbackConnecting: "Connecting to the default relays...",
  statusCustom: (host: string) => `Using your relay (${host}).`,
  statusSpace: (host: string) => `Using a Space relay (${host}).`,
  statusSpaceConnecting: "Connecting to a Space relay…",
  statusFallenBack: "Preferred relays aren't answering, so Yappers is using the app's relays.",
  statusLastResort: "Our relays aren't answering, so Yappers is using public relays.",
  toastLastResort: "Our relays aren't answering, so Yappers is using public relays.",
  toastLastResortEnded: "Our relays are answering again. Yappers is using them.",
  toastReconnected: "Reconnected through a backup relay.",
  statusApplying: "Applying...",
  statusTesting: "Testing your relays...",
  pkarrLabel: "Address lookup",
  relayUnreachable: (host: string) => `Relay ${host} didn't answer, so nothing was saved.`,
  urlLabel: (position: number) => `Relay ${position}`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Add a relay",
  removeRelay: (position: number) => `Remove relay ${position}`,
  test: "Test",
  testing: "Testing...",
  connected: (time: string) => `Connected in ${time} ms`,
  testFailed: (error: RelayTestError, code?: string): string => commandErrorMessage("en", code ?? "relay_test_" + error, "network.testFailed"),
  urlError: (error: RelayUrlError): string => commandErrorMessage("en", "relay_url_" + error, "network.urlError"),
  listError: (error: RelayListError): string => commandErrorMessage("en", "relay_urls_" + error, "network.listError"),
  refusal: (code: string): string => commandErrorMessage("en", code, "network.refusal"),
  save: "Save",
  saved: "Network settings saved.",
  dropCustomTitle: "Use the default relays?",
  dropCustomDescription: "Your own relays are removed from this device.",
  dropCustomConfirm: "Use default relays",
  dropCustomMailboxDescription:
    "Your relays are removed from this device. Your server's mailbox is still in use.",
  dropCustomMailboxSwitch: "Also use the Yappers mailbox",
  mailboxLabel: "Mailbox",
  mailboxChecking: "Checking...",
  mailboxAnswering: "Answering",
  mailboxNotAnswering: "Not answering",
  mailboxDownNote: "Messages for you wait on your server until it's back.",
  mailboxUseDefault: "Use the Yappers mailbox",
  toastMailboxDefault: "Using the Yappers mailbox.",
  toastServerDefault: "Using the default relays and the Yappers mailbox.",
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
      ? "Preferred relays aren't answering. Yappers is using another relay."
      : `${host} isn't answering. Yappers is using another relay.`,
  toastRecovered: (host: string) => `${host} is answering again. Yappers is using it.`,
  serverTitle: "Add your server",
  serverHint: "It sets your relay and mailbox together. Lost it? Run yappers-server link on the server.",
  serverLinkLabel: "Server link",
  serverLinkPlaceholder: "Paste the link your server printed",
  serverUse: "Use this server",
  serverApplied: "Your server is in use.",
  serverConfirmTitle: "Use this server?",
  serverConfirmDescription: "Your account uses its mailbox, and this device its relay.",
  serverConfirmRelays: (hosts: string) => `Relay: ${hosts}`,
  serverConfirmMailbox: (hosts: string) => `Mailbox: ${hosts}`,
  serverRelayRefused: (host: string) => `Relay ${host} didn't answer, so nothing changed.`,
  serverRelayConnected: (host: string, time: string) => `Relay ${host} connected in ${time} ms.`,
  serverRelayFailed: (host: string, error: RelayTestError, code?: string): string => commandErrorMessage("en", code ?? "relay_test_" + error, "network.serverRelayFailed", host),
  serverLinkError: (error: ServerLinkError): string => commandErrorMessage("en", serverLinkErrorCode(error), "network.serverLinkError"),
} as const;
