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
    "Relays verbinden dich, wenn eine direkte Verbindung nicht möglich ist.",
  choicesLabel: "Wähle deine Relays",
  defaultRelays: "Standard-Relays",
  defaultRelaysHint: "Yappers-Relays (Europa, USA) und Space-Relays, denen du vertraust.",
  // R7-4: privacy mode uses a Space's relay only once the user trusts it.
  defaultRelaysHintPrivate: "Yappers-Relays (Europa, USA) und Space-Relays, denen du vertraust.",
  ownRelays: "Deine eigenen Relays",
  ownRelaysHint: "Bis zu drei Relays, die du selbst betreibst.",
  statusOff: "Relays sind aus, solange das Netzwerk nicht läuft.",
  statusLocalOnly: "Relays sind im lokalen Netzwerk aus.",
  statusDefault: "Die Standard-Relays werden verwendet.",
  statusConnecting: "Verbindung zu deinem Relay…",
  statusFallbackConnecting: "Verbindung zu den Standard-Relays…",
  statusCustom: (host: string) => `Dein Relay wird verwendet (${host}).`,
  statusSpace: (host: string) => `Ein Space-Relay wird verwendet (${host}).`,
  statusSpaceConnecting: "Verbindung zu einem Space-Relay…",
  statusFallenBack: "Deine bevorzugten Relays antworten nicht; Yappers-Relays werden verwendet.",
  statusLastResort: "Unsere Relays antworten nicht, daher verwendet Yappers öffentliche Relays.",
  toastLastResort: "Unsere Relays antworten nicht, daher verwendet Yappers öffentliche Relays.",
  toastLastResortEnded: "Unsere Relays antworten wieder. Yappers verwendet sie.",
  offlineNotice: "Du bist offline. Nachrichten werden gesendet, sobald du wieder online bist.",
  reconnectingNotice: "Verbindung wird wiederhergestellt…",
  backOnlineNotice: "Wieder online.",
  toastReconnected: "Über ein Backup-Relay wieder verbunden.",
  statusApplying: "Wird angewendet…",
  statusTesting: "Deine Relays werden getestet…",
  pkarrLabel: "Adresssuche",
  relayUnreachable: (host: string) => `Relay ${host} hat nicht geantwortet, daher wurde nichts gespeichert.`,
  urlLabel: (position: number) => `Relay ${position}`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Relay hinzufügen",
  removeRelay: (position: number) => `Relay ${position} entfernen`,
  test: "Testen",
  testing: "Wird getestet…",
  connected: (time: string) => `Verbunden in ${time} ms`,
  testFailed: (error: RelayTestError, code?: string): string => commandErrorMessage("de", code ?? "relay_test_" + error, "network.testFailed"),
  urlError: (error: RelayUrlError): string => commandErrorMessage("de", "relay_url_" + error, "network.urlError"),
  listError: (error: RelayListError): string => commandErrorMessage("de", "relay_urls_" + error, "network.listError"),
  refusal: (code: string): string => commandErrorMessage("de", code, "network.refusal"),
  save: "Speichern",
  saved: "Netzwerkeinstellungen gespeichert.",
  dropCustomTitle: "Standard-Relays verwenden?",
  dropCustomDescription: "Deine eigenen Relays werden von diesem Gerät entfernt.",
  dropCustomConfirm: "Standard-Relays verwenden",
  dropCustomMailboxDescription:
    "Deine Relays werden von diesem Gerät entfernt. Der Briefkasten deines Servers wird weiterhin verwendet.",
  dropCustomMailboxSwitch: "Auch den Yappers-Briefkasten verwenden",
  mailboxLabel: "Briefkasten",
  mailboxChecking: "Wird geprüft…",
  mailboxAnswering: "Antwortet",
  mailboxNotAnswering: "Antwortet nicht",
  mailboxDownNote: "Nachrichten für dich warten auf deinem Server, bis er wieder da ist.",
  mailboxDefaultLabel: "Yappers-Briefkasten",
  mailboxUseDefault: "Zu Yappers wechseln",
  toastMailboxDefault: "Der Yappers-Briefkasten wird verwendet.",
  toastServerDefault: "Die Standard-Relays und der Yappers-Briefkasten werden verwendet.",
  loadError: "Netzwerkeinstellungen konnten nicht geladen werden.",
  restartTitle: "Verbindung neu starten?",
  restartDescription:
    "Anrufe und Dateiübertragungen werden unterbrochen.",
  restartInCallDescription:
    "Dein Anruf und Dateiübertragungen werden unterbrochen.",
  restartConfirm: "Anwenden und neu starten",
  restartStale:
    "Die Einstellungen wurden inzwischen geändert, daher wurde nichts angewendet. Prüfe sie und wende sie erneut an.",
  toastFellBack: (host: string | null): string =>
    host === null
      ? "Bevorzugte Relays antworten nicht. Yappers verwendet ein anderes Relay."
      : `${host} antwortet nicht. Yappers verwendet ein anderes Relay.`,
  toastRecovered: (host: string) => `${host} antwortet wieder. Yappers verwendet es.`,
  serverTitle: "Server hinzufügen",
  serverHint: "Legt dein Relay und deinen Briefkasten fest; yappers-relay gibt dir den Link.",
  serverGuide: "Einrichtungsanleitung",
  serverLinkLabel: "Serverlink",
  serverLinkPlaceholder: "Füge deinen Serverlink ein",
  serverUse: "Diesen Server verwenden",
  serverApplied: "Dein Server wird verwendet.",
  serverConfirmTitle: "Diesen Server verwenden?",
  serverConfirmDescription: "Dein Konto nutzt seinen Briefkasten und dieses Gerät sein Relay.",
  serverConfirmRelays: (hosts: string) => `Relay: ${hosts}`,
  serverConfirmMailbox: (hosts: string) => `Briefkasten: ${hosts}`,
  serverRelayRefused: (host: string) => `Relay ${host} hat nicht geantwortet, daher wurde nichts geändert.`,
  serverRelayConnected: (host: string, time: string) => `Relay ${host} in ${time} ms verbunden.`,
  serverRelayFailed: (host: string, error: RelayTestError, code?: string): string => commandErrorMessage("de", code ?? "relay_test_" + error, "network.serverRelayFailed", host),
  serverLinkError: (error: ServerLinkError): string => commandErrorMessage("de", serverLinkErrorCode(error), "network.serverLinkError"),
} as const;
