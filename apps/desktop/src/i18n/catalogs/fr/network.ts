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
  title: "Relais",
  description:
    "Les relais te connectent quand un lien direct n'est pas possible.",
  choicesLabel: "Choisis tes relais",
  defaultRelays: "Relais par défaut",
  defaultRelaysHint: "Les relais Yappers (Europe, États-Unis), et les relais des Spaces auxquels tu fais confiance.",
  // R7-4: privacy mode uses a Space's relay only once the user trusts it.
  defaultRelaysHintPrivate: "Les relais Yappers (Europe, États-Unis), et les relais des Spaces auxquels tu fais confiance.",
  ownRelays: "Tes propres relais",
  ownRelaysHint: "Jusqu'à trois relais que tu fais tourner toi-même.",
  statusOff: "Les relais sont coupés tant que le réseau ne tourne pas.",
  statusLocalOnly: "Les relais sont coupés sur le réseau local.",
  statusDefault: "Utilisation des relais par défaut.",
  statusConnecting: "Connexion à ton relais…",
  statusFallbackConnecting: "Connexion aux relais par défaut…",
  statusCustom: (host: string) => `Utilisation de ton relais (${host}).`,
  statusSpace: (host: string) => `Utilisation d'un relais du Space (${host}).`,
  statusSpaceConnecting: "Connexion à un relais du Space…",
  statusFallenBack: "Tes relais préférés ne répondent pas ; utilisation des relais Yappers.",
  statusLastResort: "Nos relais ne répondent pas, Yappers utilise donc des relais publics.",
  toastLastResort: "Nos relais ne répondent pas, Yappers utilise donc des relais publics.",
  toastLastResortEnded: "Nos relais répondent à nouveau. Yappers les utilise.",
  offlineNotice: "Tu es hors ligne. Tes messages partiront dès que la connexion revient.",
  reconnectingNotice: "Reconnexion…",
  backOnlineNotice: "De nouveau en ligne.",
  toastReconnected: "Reconnecté via un relais de secours.",
  statusApplying: "Application…",
  statusTesting: "Test de tes relais…",
  pkarrLabel: "Recherche d'adresse",
  relayUnreachable: (host: string) => `Le relais ${host} n'a pas répondu, rien n'a été enregistré.`,
  urlLabel: (position: number) => `Relais ${position}`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Ajouter un relais",
  removeRelay: (position: number) => `Retirer le relais ${position}`,
  test: "Tester",
  testing: "Test en cours…",
  connected: (time: string) => `Connecté en ${time} ms`,
  testFailed: (error: RelayTestError, code?: string): string => commandErrorMessage("fr", code ?? "relay_test_" + error, "network.testFailed"),
  urlError: (error: RelayUrlError): string => commandErrorMessage("fr", "relay_url_" + error, "network.urlError"),
  listError: (error: RelayListError): string => commandErrorMessage("fr", "relay_urls_" + error, "network.listError"),
  refusal: (code: string): string => commandErrorMessage("fr", code, "network.refusal"),
  save: "Enregistrer",
  saved: "Réglages réseau enregistrés.",
  dropCustomTitle: "Utiliser les relais par défaut ?",
  dropCustomDescription: "Tes propres relais sont retirés de cet appareil.",
  dropCustomConfirm: "Utiliser les relais par défaut",
  dropCustomMailboxDescription:
    "Tes relais sont retirés de cet appareil. La boîte aux lettres de ton serveur reste utilisée.",
  dropCustomMailboxSwitch: "Utiliser aussi la boîte aux lettres Yappers",
  mailboxLabel: "Boîte aux lettres",
  mailboxChecking: "Vérification…",
  mailboxAnswering: "Répond",
  mailboxNotAnswering: "Ne répond pas",
  mailboxDownNote: "Les messages qui te sont destinés attendent sur ton serveur jusqu'à son retour.",
  mailboxDefaultLabel: "Boîte aux lettres Yappers",
  mailboxUseDefault: "Passer à Yappers",
  toastMailboxDefault: "Utilisation de la boîte aux lettres Yappers.",
  toastServerDefault: "Utilisation des relais par défaut et de la boîte aux lettres Yappers.",
  loadError: "Impossible de charger les réglages réseau.",
  restartTitle: "Redémarrer la connexion ?",
  restartDescription:
    "Les appels et transferts de fichiers en cours seront coupés.",
  restartInCallDescription:
    "Ton appel et les transferts de fichiers en cours seront coupés.",
  restartConfirm: "Appliquer et redémarrer",
  restartStale:
    "Les réglages ont changé entre-temps, rien n'a été appliqué. Vérifie et applique à nouveau.",
  toastFellBack: (host: string | null): string =>
    host === null
      ? "Tes relais préférés ne répondent pas. Yappers utilise un autre relais."
      : `${host} ne répond pas. Yappers utilise un autre relais.`,
  toastRecovered: (host: string) => `${host} répond à nouveau. Yappers l'utilise.`,
  serverTitle: "Ajouter ton serveur",
  serverHint: "Configure ton relais et ta boîte aux lettres ; yappers-relay te donne le lien.",
  serverGuide: "Guide d'installation",
  serverLinkLabel: "Lien du serveur",
  serverLinkPlaceholder: "Colle le lien de ton serveur",
  serverUse: "Utiliser ce serveur",
  serverApplied: "Ton serveur est utilisé.",
  serverConfirmTitle: "Utiliser ce serveur ?",
  serverConfirmDescription: "Ton compte utilisera sa boîte aux lettres, et cet appareil son relais.",
  serverConfirmRelays: (hosts: string) => `Relais : ${hosts}`,
  serverConfirmMailbox: (hosts: string) => `Boîte aux lettres : ${hosts}`,
  serverRelayRefused: (host: string) => `Le relais ${host} n'a pas répondu, rien n'a changé.`,
  serverRelayConnected: (host: string, time: string) => `Relais ${host} connecté en ${time} ms.`,
  serverRelayFailed: (host: string, error: RelayTestError, code?: string): string => commandErrorMessage("fr", code ?? "relay_test_" + error, "network.serverRelayFailed", host),
  serverLinkError: (error: ServerLinkError): string => commandErrorMessage("fr", serverLinkErrorCode(error), "network.serverLinkError"),
} as const;
