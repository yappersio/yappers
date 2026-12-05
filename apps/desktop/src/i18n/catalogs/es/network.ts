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
  title: "Retransmisión",
  description:
    "Las retransmisiones te conectan cuando no es posible un enlace directo.",
  choicesLabel: "Elige tus retransmisiones",
  defaultRelays: "Retransmisiones predeterminadas",
  defaultRelaysHint: "Retransmisiones de Yappers (Europa, EE. UU.) y las de Space en las que confías.",
  // R7-4: privacy mode uses a Space's relay only once the user trusts it.
  defaultRelaysHintPrivate: "Retransmisiones de Yappers (Europa, EE. UU.) y las de Space en las que confías.",
  ownRelays: "Tus propias retransmisiones",
  ownRelaysHint: "Hasta tres retransmisiones que gestionas tú.",
  statusOff: "Las retransmisiones están desactivadas mientras la red no está activa.",
  statusLocalOnly: "Las retransmisiones están desactivadas en la red local.",
  statusDefault: "Usando las retransmisiones predeterminadas.",
  statusConnecting: "Conectando con tu retransmisión…",
  statusFallbackConnecting: "Conectando con las retransmisiones predeterminadas…",
  statusCustom: (host: string) => `Usando tu retransmisión (${host}).`,
  statusSpace: (host: string) => `Usando una retransmisión de Space (${host}).`,
  statusSpaceConnecting: "Conectando con una retransmisión de Space…",
  statusFallenBack: "Tus retransmisiones preferidas no responden; se usan las de Yappers.",
  statusLastResort: "Nuestras retransmisiones no responden, así que Yappers usa retransmisiones públicas.",
  toastLastResort: "Nuestras retransmisiones no responden, así que Yappers usa retransmisiones públicas.",
  toastLastResortEnded: "Nuestras retransmisiones vuelven a responder. Yappers las está usando.",
  offlineNotice: "Sin conexión. Los mensajes se enviarán cuando vuelvas a estar en línea.",
  reconnectingNotice: "Reconectando…",
  backOnlineNotice: "Ya estás en línea otra vez.",
  toastReconnected: "Reconectado mediante una retransmisión de respaldo.",
  statusApplying: "Aplicando…",
  statusTesting: "Probando tus retransmisiones…",
  pkarrLabel: "Búsqueda de direcciones",
  relayUnreachable: (host: string) => `La retransmisión ${host} no respondió, así que no se guardó nada.`,
  urlLabel: (position: number) => `Retransmisión ${position}`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Añadir una retransmisión",
  removeRelay: (position: number) => `Quitar la retransmisión ${position}`,
  test: "Probar",
  testing: "Probando…",
  connected: (time: string) => `Conectado en ${time} ms`,
  testFailed: (error: RelayTestError, code?: string): string => commandErrorMessage("en", code ?? "relay_test_" + error, "network.testFailed"),
  urlError: (error: RelayUrlError): string => commandErrorMessage("en", "relay_url_" + error, "network.urlError"),
  listError: (error: RelayListError): string => commandErrorMessage("en", "relay_urls_" + error, "network.listError"),
  refusal: (code: string): string => commandErrorMessage("en", code, "network.refusal"),
  save: "Guardar",
  saved: "Ajustes de red guardados.",
  dropCustomTitle: "¿Usar las retransmisiones predeterminadas?",
  dropCustomDescription: "Tus propias retransmisiones se quitan de este dispositivo.",
  dropCustomConfirm: "Usar las predeterminadas",
  dropCustomMailboxDescription:
    "Tus retransmisiones se quitan de este dispositivo. El buzón de tu servidor sigue en uso.",
  dropCustomMailboxSwitch: "Usar también el buzón de Yappers",
  mailboxLabel: "Buzón",
  mailboxChecking: "Comprobando…",
  mailboxAnswering: "Responde",
  mailboxNotAnswering: "No responde",
  mailboxDownNote: "Los mensajes para ti esperan en tu servidor hasta que vuelva.",
  mailboxDefaultLabel: "Buzón de Yappers",
  mailboxUseDefault: "Cambiar a Yappers",
  toastMailboxDefault: "Usando el buzón de Yappers.",
  toastServerDefault: "Usando las retransmisiones predeterminadas y el buzón de Yappers.",
  loadError: "No se pudieron cargar los ajustes de red.",
  restartTitle: "¿Reiniciar la conexión?",
  restartDescription:
    "Las llamadas y transferencias de archivos en curso se cortarán.",
  restartInCallDescription:
    "Tu llamada y las transferencias de archivos en curso se cortarán.",
  restartConfirm: "Aplicar y reiniciar",
  restartStale:
    "Los ajustes cambiaron mientras tanto, así que no se aplicó nada. Compruébalos y vuelve a aplicar.",
  toastFellBack: (host: string | null): string =>
    host === null
      ? "Las retransmisiones preferidas no responden. Yappers usa otra retransmisión."
      : `${host} no responde. Yappers usa otra retransmisión.`,
  toastRecovered: (host: string) => `${host} vuelve a responder. Yappers la está usando.`,
  serverTitle: "Añade tu servidor",
  serverHint: "Configura tu retransmisión y tu buzón; yappers-relay te da el enlace.",
  serverGuide: "Guía de configuración",
  serverLinkLabel: "Enlace del servidor",
  serverLinkPlaceholder: "Pega el enlace de tu servidor",
  serverUse: "Usar este servidor",
  serverApplied: "Tu servidor está en uso.",
  serverConfirmTitle: "¿Usar este servidor?",
  serverConfirmDescription: "Tu cuenta usa su buzón y este dispositivo su retransmisión.",
  serverConfirmRelays: (hosts: string) => `Retransmisión: ${hosts}`,
  serverConfirmMailbox: (hosts: string) => `Buzón: ${hosts}`,
  serverRelayRefused: (host: string) => `La retransmisión ${host} no respondió, así que no se cambió nada.`,
  serverRelayConnected: (host: string, time: string) => `La retransmisión ${host} se conectó en ${time} ms.`,
  serverRelayFailed: (host: string, error: RelayTestError, code?: string): string => commandErrorMessage("en", code ?? "relay_test_" + error, "network.serverRelayFailed", host),
  serverLinkError: (error: ServerLinkError): string => commandErrorMessage("en", serverLinkErrorCode(error), "network.serverLinkError"),
} as const;
