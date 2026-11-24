import { commandErrorMessage } from "../../commandErrors";
import type {
  ActivityItemSnapshot,
  ActivityDeliveryIssue,
  ActivityDeliveryReason,
  AppSnapshot,
  ContentProviderActivitySnapshot,
  DeliveryActionResponse,
  DeliveryRetryOutcome,
} from "../../../bridge/backend";

export const activityMessages = {
  title: "Atividade de rede",
  recentPackets: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `Últimos ${count} ${plural.select(count) === "one" ? "item" : "itens"}`;
  },
  showAll: "Mostrar toda a atividade",
  allActivity: "Toda a atividade de rede",
  filters: "Filtros",
  directionFilter: "Direção",
  kindFilter: "Tipo",
  stateFilter: "Estado",
  filterAll: "Tudo",
  filterIncoming: "Recebida",
  filterOutgoing: "Enviada",
  filterDelivery: "Entrega",
  filterFriendControl: "Controle de amigos",
  needsAttention: "Precisa de atenção",
  clearFilters: "Limpar",
  noFilterMatches: "Nada corresponde a estes filtros.",
  pageNumber: (page: number) => `Página ${page}`,
  closeActivity: "Fechar atividade",
  help: "Sobre a atividade de rede",
  previous: "Anterior",
  next: "Próxima",
  empty: "Nenhuma atividade ainda.",
  detailsTitle: "Detalhes do pacote",
  technicalDetails: "Detalhes técnicos",
  openDetails: (peerName: string) => `Abrir detalhes de ${peerName}`,
  retry: "Tentar de novo",
  waiting: "Aguardando",
  waitingGroup: (count: number, peerName: string, morePages: boolean) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${morePages ? "Pelo menos " : ""}${count} ${plural.select(count) === "one" ? "mensagem" : "mensagens"} para ${peerName} ${plural.select(count) === "one" ? "está aguardando" : "estão aguardando"}`;
  },
  waitingGroupScope: "Abra o grupo para ver cada entrega.",
  deliveryExplanation: "Status da entrega",
  deliveryReason: (reason: ActivityDeliveryReason): string => {
    switch (reason) {
      case "queued": return "Na fila; ainda não tentado.";
      case "confirmation_pending": return "Aguardando o dispositivo da pessoa confirmar.";
      case "confirmation_unverified": return "A resposta não confirmou a entrega.";
      case "peer_unreachable": return "Não foi possível alcançar o dispositivo da pessoa.";
      case "peer_needs_update": return "A pessoa precisa atualizar o Yappers para isso.";
      case "local_failure": return "Esta tentativa não conseguiu concluir a entrega.";
      case "delivery_stopped": return "As novas tentativas automáticas pararam. Abra a conversa para reenviar.";
      case "local_receipt_missing": return "Entrega registrada, mas sem detalhes de recibo aqui.";
      case "local_delivery_missing": return "Este dispositivo não tem detalhes locais de entrega para este registro.";
      case "cancelled": return "As novas tentativas foram canceladas neste dispositivo.";
      case "expired": return "O período de novas tentativas da entrega terminou.";
      case "none": return "Nenhum motivo de entrega registrado para este item.";
    }
  },
  deliveryRecovery: (recovery: ActivityDeliveryIssue["recovery"]): string => {
    switch (recovery) {
      case "wait": return "Você pode esperar; ele continua tentando.";
      case "retry": return "Você pode tentar de novo neste dispositivo.";
      case "open_conversation": return "Abra a conversa para revisar as mensagens disponíveis aqui.";
      case "check_other_device": return "Verifique esta conversa no seu outro dispositivo.";
      case "none": return "Não há ação de entrega disponível aqui.";
    }
  },
  deliverySource: (source: ActivityDeliveryIssue["source"]): string => source === "local_state"
    ? "Com base nos registros locais deste dispositivo." : source === "current_attempt"
      ? "Informado por esta tentativa manual." : "Este dispositivo não tem detalhes verificados do motivo.",
  openConversation: "Abrir conversa",
  actionPending: "Executando ação de entrega…",
  lastManualAction: "Última ação manual",
  noManualAction: "Nenhuma ação manual de entrega registrada nesta sessão.",
  targetChanged: "Esta entrega mudou. Abra os detalhes mais recentes.",
  failureStage: "Etapa da falha da tentativa",
  /** A retry's failure stage in words; a stage this build does not know is named as it came. */
  failureStageLabel: (stage: string): string => {
    switch (stage) {
      case "route_authority": return "Verificando a rota do dispositivo da pessoa";
      case "connect": return "Conectando";
      case "stream": return "Abrindo o fluxo";
      case "frame": return "Enviando os dados";
      case "resource": return "Recursos locais";
      case "timeout": return "Tempo esgotado";
      case "receipt_settlement": return "Confirmando o recibo";
      default: return `Etapa não reconhecida (${stage})`;
    }
  },
  failureCode: "Código de diagnóstico da tentativa",
  retryOutcome: (outcome: DeliveryRetryOutcome["outcome"] | null): string => {
    switch (outcome) {
      case "delivered": return "Tentado: o dispositivo da pessoa confirmou a entrega.";
      case "still_waiting": return "Tentado: ainda aguardando confirmação de entrega.";
      case "mailbox_queued": return "Tentado: uma cópia foi colocada na caixa de correio; a entrega ainda não foi confirmada.";
      case "not_attempted": return "Nenhuma tentativa de entrega foi executada para esta solicitação.";
      case "unavailable": return "O resultado exato desta solicitação não está disponível.";
      case null: return "Nenhum resultado verificado para esta entrega.";
    }
  },
  cancelDelivery: "Cancelar entrega",
  confirmCancel: "Cancelar esta entrega?",
  confirmCancelDescription: (peerName: string) => `Interrompe as novas tentativas para ${peerName}. Uma cópia já recebida não pode ser recolhida.`,
  keep: "Manter",
  retryPending: "Solicitação de nova tentativa pendente.",
  cancelResult: (state: DeliveryActionResponse["state"]) =>
    state === "cancelled" ? "Envio cancelado." : "Cancelamento não confirmado.",
  actionError: (code: string) => commandErrorMessage("pt-BR", code, "activity.actionError"),
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Rede não configurada";
      case "waiting_for_account":
        return "Aguardando conta";
      case "starting":
        return "Iniciando rede";
      case "ready":
        return "Rede em execução";
      case "error":
        return "A rede precisa de atenção";
      case "stopped":
        return "Rede parada";
    }
  },
  packetId: "ID do pacote",
  deliveryId: "ID da entrega",
  contentType: "Tipo de conteúdo",
  size: "Tamanho",
  localRecordDevice: "Dispositivo do registro local",
  attempt: "Tentativa",
  lastAttempt: "Última tentativa",
  nextAttempt: "Próxima tentativa",
  terminalTime: "Horário final",
  outgoingContent: "Conteúdo enviado",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Recebida" : "Enviada",
  /** In human words, never the raw packet kind (`contentType` sits in the details panel instead). */
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Mensagem direta";
      case "friend_decision":
        return "Decisão de amizade";
    }
  },
  state: (state: ActivityItemSnapshot["state"] | "waiting" | "cancelled"): string => {
    switch (state) {
      case "sent":
        return "Enviado";
      case "pending":
        return "Pendente";
      case "waiting":
        return "Aguardando";
      case "cancelled":
        return "Cancelado";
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
  providerOutcome: (outcome: ContentProviderActivitySnapshot["outcome"]): string => {
    switch (outcome) {
      case "accepted":
        return "Enviado";
      case "connected":
        return "Conectado";
      case "rejected":
        return "Rejeitado";
      case "rate_limited":
        return "Limite de requisições";
      case "timed_out":
        return "Tempo esgotado";
      case "retry_scheduled":
        return "Nova tentativa agendada";
      case "transport_error":
        return "Erro de conexão";
      case "malformed":
      case "invalid_signature":
        return "Solicitação inválida";
    }
  },
  error: (code: string): string => commandErrorMessage("pt-BR", code, "activity.error"),
} as const;
