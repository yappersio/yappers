import { commandErrorMessage } from "../../commandErrors";
// Catalog for Settings > About's diagnostics (X1): the build, the network and the
// sync state as Hub can read them, and Copy diagnostics. The copied report
// itself is English in every interface language (features/settings/
// diagnosticsModel.ts): it is for whoever reads a bug report.

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";

export const diagnosticsMessages = {
  title: "Diagnósticos",
  description:
    "Para relatórios de bugs. Nenhuma chave ou texto de mensagem é incluído.",
  loading: "Lendo diagnósticos...",
  refresh: "Atualizar diagnósticos",
  reportLabel: "Relatório",
  reportHint: "Tudo abaixo como texto simples, para colar em um relatório de bug.",
  copy: "Copiar diagnósticos",
  copied: "Diagnósticos copiados",
  copyFailed: "Não foi possível copiar os diagnósticos.",
  logsLabel: "Logs",
  logsHint:
    "Logs recentes em um arquivo que você escolhe. Segredos e mensagens ficam de fora.",
  saveLogs: "Salvar logs",
  /** Phones: the same logs go out through the system share sheet (#58). */
  shareLogs: "Compartilhar logs",
  shareLogsHint:
    "Logs recentes pelo menu de compartilhamento. Segredos e mensagens ficam de fora.",
  logsSaved: (destination: string) => `Logs salvos em ${destination}`,
  saveLogsFailed: (code: string): string => commandErrorMessage("pt-BR", code, "diagnostics.saveLogsFailed"),
  unavailableLabel: "Não foi possível ler",
  buildTitle: "Esta versão",
  version: "Versão",
  build: "Build",
  buildValue: (commit: string, profile: string, dirty: boolean) =>
    `${commit} · ${profile}${dirty ? " · mudanças locais" : ""}`,
  frontend: "Frontend",
  networkTitle: "Rede",
  relays: "Relays",
  relaysDefault: "Relays padrão",
  relaysCustom: "Seus próprios relays",
  homeRelay: "Relay principal",
  homeRelayNone: "Não informado",
  relayConnection: "Conexão do relay",
  connection: (state: RelayConnection): string => {
    switch (state) {
      case "connected":
        return "Conectado";
      case "connecting":
        return "Conectando";
      case "fell_back":
        return "Seu relay não responde; usando os padrões";
      case "off":
        return "Desativado enquanto a rede não está em execução";
      case "not_reported":
        return "Não informado";
    }
  },
  livePaths: "Caminhos ativos",
  paths: (direct: number, relayed: number, unknown: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${direct} ${plural.select(direct) === "one" ? "direto" : "diretos"}, ${relayed} via relay${unknown > 0 ? `, ${unknown} desconhecidos` : ""}`;
  },
  pathsNote: (spaces: number, unread: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    const spacesText = plural.select(spaces) === "one" ? `${spaces} Space` : `${spaces} Spaces`;
    return `Contados por Space e pessoa, em ${spacesText}` +
      `${unread > 0 ? `; ${unread} não puderam ser lidos` : ""}.`;
  },
  unresolvedRoutes: "Rotas sem endereço",
  networkProblem: "Problema de rede",
  attachmentTransfersTitle: "Transferências de arquivos",
  attachmentTransferBytes: "Bytes",
  attachmentTransferTime: "Tempo",
  attachmentTransferRanges: "Faixas",
  attachmentTransferHolders: "Detentores",
  attachmentTransferTransport: "Transporte",
  attachmentTransferRetries: "Tentativas",
  attachmentTransferStalls: "Travamentos",
  attachmentTransferRtt: "RTT mín.",
  attachmentTransferMs: (value: string) => `${value} ms`,
  attachmentTransferNone: "–",
  attachmentTransport: {
    direct: "Direto",
    relay: "Relay",
    mixed: "Misto",
    unknown: "Desconhecido",
  },
  syncTitle: "Sincronização",
  syncNever: "Ainda não rodou",
  syncLast: "Última sincronização da conta",
  syncTrigger: (trigger: string): string => {
    switch (trigger) {
      case "startup":
        return "Na inicialização";
      case "account_mutation":
        return "Depois de uma mudança na conta";
      case "interval":
        return "No horário agendado";
      case "route_upsert":
        return "Depois de uma mudança de rota";
      case "recovery_coalesced":
        return "Depois da recuperação";
      case "sibling_ahead":
        return "Quando outro dispositivo tinha novidades";
      default:
        return "Outra mudança";
    }
  },
  syncRoutes: "Dispositivos alcançados",
  syncRoutesValue: (considered: number, succeeded: number, deferred: number, failed: number) =>
    `${succeeded} de ${considered} deram certo, ${deferred} adiados, ${failed} falharam`,
  syncDocuments: "Documentos processados",
  syncFailures: "Falhas",
  syncFailuresNone: "Nenhuma",
  syncLastFailure: "Última falha de sincronização do dispositivo",
  syncSkippedContacts: "Contatos não sincronizados",
  syncLastGovernanceFailure: "Última falha de sincronização das configurações do Space",
  // The app's health (R-STORE-8): the diagnostics group and the shell's notice.
  healthTitle: "Saúde",
  healthData: "Dados locais",
  healthDataValue: (damaged: number, repaired: number, checking: boolean): string => {
    const plural = new Intl.PluralRules("pt-BR");
    const running = checking ? "; verificações ainda em andamento" : "";
    if (damaged === 0 && repaired === 0) return `Nenhum problema encontrado${running}`;
    const damagedText = plural.select(damaged) === "one" ? `${damaged} danificado` : `${damaged} danificados`;
    const repairedText = plural.select(repaired) === "one" ? `${repaired} reparado` : `${repaired} reparados`;
    return `${damagedText}, ${repairedText}${running}`;
  },
  healthStorage: "Armazenamento",
  healthStorageFull: "Cheio",
  healthStorageOk: "Dentro do limite",
  healthStopped: "Serviços parados",
  healthStoppedNone: "Nenhum",
  unavailableValue: "Tente atualizar",
  networkFailed: "Falha na conexão",
  syncFailed: "Falha na sincronização",
  serviceUnknown: "Serviço em segundo plano",
  services: {
    content_provider_lifecycle: "Disponibilidade de arquivos",
    protocol_server: "Conexões",
    mailbox_poll: "Verificações de mensagens",
    account_restore_service: "Recuperação da conta",
    account_recovery_discovery: "Busca de recuperação",
    scoped_room_sessions: "Conexões dos Spaces",
    profile_publication: "Atualizações do perfil",
    profile_photos: "Fotos do perfil",
    backup_buddies: "Amigos de confiança",
    dm_history: "Histórico de mensagens",
    cached_mirrors: "Spaces salvos",
    attachment_retries: "Downloads de arquivos",
    account_sync: "Sincronização de dispositivos",
    route_publication: "Descoberta de dispositivos",
    manifest_refresh: "Atualizações da conta",
    delivery_retry: "Entrega de mensagens",
    relationship_publication: "Atualizações de amigos",
    friend_resync: "Sincronização de amigos",
    relay_fallback: "Recuperação de conexão",
  },
  healthNoticeDamagedTitle: "Alguns dados locais estão danificados",
  healthNoticeDamaged:
    "Partes do Yappers podem não funcionar. Restaurar com as palavras de recuperação corrige isso.",
  healthNoticeFullTitle: "O armazenamento está cheio",
  healthNoticeFull: "Libere espaço para que novos arquivos possam ser guardados.",
  healthNoticeStoppedTitle: "Um serviço em segundo plano parou",
  healthNoticeStopped: "As mensagens podem chegar atrasadas até o Yappers reiniciar.",
} as const;
