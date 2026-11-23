import { commandErrorMessage } from "../../commandErrors";
import type { ActivityItemSnapshot, AppSnapshot } from "../../../bridge/backend";

export const homeMessages = {
  title: "Início",
  contextTitle: "Rede",
  spacesSectionTitle: "Spaces",
  peopleSectionTitle: "Pessoas",
  showAllSpaces: "Mostrar todos os Spaces",
  showAllPeople: "Mostrar todas as pessoas",
  noSpacesYet: "Nenhum Space ainda.",
  noPeopleYet: "Nenhuma pessoa ainda.",
  spaceUnreadCount: (count: number) => `${count} não lidas`,
  setUpProfileTitle: "Configure seu perfil",
  /** The greeting before the display name ("Good evening, Deniz"); the name follows it. */
  greetingLead: (period: "morning" | "afternoon" | "evening" | "night"): string => {
    switch (period) {
      case "morning":
        return "Bom dia,";
      case "afternoon":
        return "Boa tarde,";
      case "evening":
        return "Boa noite,";
      case "night":
        return "Boa madrugada,";
    }
  },
  devicesTitle: "Seus dispositivos",
  allDevices: "Todos os dispositivos",
  voicePeople: "Na sala",
  voicePeopleMore: (count: number) => `+${count}`,
  voiceGoToRoom: "Ir para a sala",
  /** The unread Spaces under the attention items (owner 2026-09-29). */
  unreadSpacesTitle: "Não lidas nos Spaces",
  unreadSpacesAll: "Ver tudo",
  unreadSpacesMoreChannels: (count: number) => `+${count}`,
  unreadMentionsLabel: (count: string) => {
    const value = Number(count.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(value) === "one" ? "menção não lida" : "menções não lidas"}`;
  },
  unreadMentionsPartial: "Algumas menções podem estar faltando",
  unreadSpaceLabel: (space: string, count: string, channel: string) =>
    `${space}: ${count} não lidas. Abrir #${channel}`,
  moreDevices: (count: number) => `+${count} mais`,
  recentActivityTitle: "Atividade recente",
  recentActivityLoading: "Carregando atividade recente…",
  recentActivityEmpty: "Nenhuma atividade recente.",
  recentActivityFailed: (_code: string) => commandErrorMessage("pt-BR", _code, "home.recentActivityFailed"),
  activityState: (state: ActivityItemSnapshot["state"]): string => {
    switch (state) {
      case "sent":
        return "Enviado";
      case "pending":
        return "Pendente";
      case "retrying":
        return "Tentando de novo";
      case "received":
        return "Recebido";
      case "failed":
        return "Falhou";
      case "expired":
        return "Expirou";
      case "unavailable":
        return "Indisponível";
      case "ignored":
        return "Ignorado";
      case "blocked":
        return "Bloqueado";
    }
  },
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "ready":
        return "Rede em execução";
      case "starting":
        return "Rede iniciando";
      case "waiting_for_account":
        return "Aguardando uma conta";
      case "unconfigured":
        return "Rede não configurada";
      case "error":
        return "Erro de rede";
      case "stopped":
        return "Rede parada";
    }
  },
  attention: "Precisa de atenção",
  recentTitle: "Recentes",
  recentNew: "Nova",
  recentShowInChat: "Mostrar na conversa",
  requestsTitle: "Solicitações de amizade",
  requestsAll: (count: number) => `Todas (${count})`,
  settingsAction: "Configurações",
  viewActivityAction: "Ver atividade",
  retryAction: "Tentar de novo",
  contentStorageDegraded: "O armazenamento precisa de atenção.",
  contentStorageDegradedDetail: "Libere espaço ou mude os limites em Configurações.",
  refreshFailed: (_code: string) =>
    commandErrorMessage("pt-BR", _code, "home.refreshFailed"),
  refreshFailedDetail: "Algumas informações aqui podem estar desatualizadas até isso dar certo.",
} as const;
