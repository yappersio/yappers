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
    "Os relays conectam você quando um link direto não é possível.",
  choicesLabel: "Escolha seus relays",
  defaultRelays: "Relays padrão",
  defaultRelaysHint: "Relays do Yappers (Europa, EUA) e relays de Spaces em que você confia.",
  // R7-4: privacy mode uses a Space's relay only once the user trusts it.
  defaultRelaysHintPrivate: "Relays do Yappers (Europa, EUA) e relays de Spaces em que você confia.",
  ownRelays: "Seus próprios relays",
  ownRelaysHint: "Até três relays que você mesmo opera.",
  statusOff: "Os relays ficam desativados enquanto a rede não está em execução.",
  statusLocalOnly: "Os relays ficam desativados na rede local.",
  statusDefault: "Usando os relays padrão.",
  statusConnecting: "Conectando ao seu relay...",
  statusFallbackConnecting: "Conectando aos relays padrão...",
  statusCustom: (host: string) => `Usando seu relay (${host}).`,
  statusSpace: (host: string) => `Usando um relay do Space (${host}).`,
  statusSpaceConnecting: "Conectando a um relay do Space…",
  statusFallenBack: "Seus relays preferidos não respondem; usando relays do Yappers.",
  statusLastResort: "Nossos relays não respondem, então o Yappers está usando relays públicos.",
  toastLastResort: "Nossos relays não respondem, então o Yappers está usando relays públicos.",
  toastLastResortEnded: "Nossos relays voltaram a responder. O Yappers está usando esses relays.",
  offlineNotice: "Você está offline. As mensagens serão enviadas quando a conexão voltar.",
  reconnectingNotice: "Reconectando…",
  backOnlineNotice: "De volta online.",
  toastReconnected: "Reconectado por um relay de backup.",
  statusApplying: "Aplicando...",
  statusTesting: "Testando seus relays...",
  pkarrLabel: "Consulta de endereço",
  relayUnreachable: (host: string) => `O relay ${host} não respondeu, então nada foi salvo.`,
  urlLabel: (position: number) => `Relay ${position}`,
  urlPlaceholder: "https://relay.example.org",
  addRelay: "Adicionar um relay",
  removeRelay: (position: number) => `Remover o relay ${position}`,
  test: "Testar",
  testing: "Testando...",
  connected: (time: string) => `Conectado em ${time} ms`,
  testFailed: (error: RelayTestError, code?: string): string => commandErrorMessage("pt-BR", code ?? "relay_test_" + error, "network.testFailed"),
  urlError: (error: RelayUrlError): string => commandErrorMessage("pt-BR", "relay_url_" + error, "network.urlError"),
  listError: (error: RelayListError): string => commandErrorMessage("pt-BR", "relay_urls_" + error, "network.listError"),
  refusal: (code: string): string => commandErrorMessage("pt-BR", code, "network.refusal"),
  save: "Salvar",
  saved: "Configurações de rede salvas.",
  dropCustomTitle: "Usar os relays padrão?",
  dropCustomDescription: "Seus próprios relays são removidos deste dispositivo.",
  dropCustomConfirm: "Usar relays padrão",
  dropCustomMailboxDescription:
    "Seus relays são removidos deste dispositivo. A caixa de correio do seu servidor continua em uso.",
  dropCustomMailboxSwitch: "Também usar a caixa de correio do Yappers",
  mailboxLabel: "Caixa de correio",
  mailboxChecking: "Verificando...",
  mailboxAnswering: "Respondendo",
  mailboxNotAnswering: "Não responde",
  mailboxDownNote: "As mensagens para você esperam no seu servidor até ele voltar.",
  mailboxDefaultLabel: "Caixa de correio do Yappers",
  mailboxUseDefault: "Mudar para o Yappers",
  toastMailboxDefault: "Usando a caixa de correio do Yappers.",
  toastServerDefault: "Usando os relays padrão e a caixa de correio do Yappers.",
  loadError: "Não foi possível carregar as configurações de rede.",
  restartTitle: "Reiniciar a conexão?",
  restartDescription:
    "Chamadas e transferências de arquivos em andamento serão interrompidas.",
  restartInCallDescription:
    "Sua chamada e as transferências em andamento serão interrompidas.",
  restartConfirm: "Aplicar e reiniciar",
  restartStale:
    "As configurações mudaram nesse meio-tempo, então nada foi aplicado. Verifique e aplique de novo.",
  toastFellBack: (host: string | null): string =>
    host === null
      ? "Os relays preferidos não respondem. O Yappers está usando outro relay."
      : `${host} não responde. O Yappers está usando outro relay.`,
  toastRecovered: (host: string) => `${host} voltou a responder. O Yappers está usando esse relay.`,
  serverTitle: "Adicionar seu servidor",
  serverHint: "Define seu relay e caixa de correio; o yappers-relay fornece o link.",
  serverGuide: "Guia de configuração",
  serverLinkLabel: "Link do servidor",
  serverLinkPlaceholder: "Cole o link do seu servidor",
  serverUse: "Usar este servidor",
  serverApplied: "Seu servidor está em uso.",
  serverConfirmTitle: "Usar este servidor?",
  serverConfirmDescription: "Sua conta usa a caixa de correio dele, e este dispositivo usa o relay dele.",
  serverConfirmRelays: (hosts: string) => `Relay: ${hosts}`,
  serverConfirmMailbox: (hosts: string) => `Caixa de correio: ${hosts}`,
  serverRelayRefused: (host: string) => `O relay ${host} não respondeu, então nada mudou.`,
  serverRelayConnected: (host: string, time: string) => `O relay ${host} conectou em ${time} ms.`,
  serverRelayFailed: (host: string, error: RelayTestError, code?: string): string => commandErrorMessage("pt-BR", code ?? "relay_test_" + error, "network.serverRelayFailed", host),
  serverLinkError: (error: ServerLinkError): string => commandErrorMessage("pt-BR", serverLinkErrorCode(error), "network.serverLinkError"),
} as const;
