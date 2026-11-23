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
  title: "Actividad de red",
  recentPackets: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? `Último ${count} elemento`
      : `Últimos ${count} elementos`;
  },
  showAll: "Mostrar toda la actividad",
  allActivity: "Toda la actividad de red",
  filters: "Filtros",
  directionFilter: "Dirección",
  kindFilter: "Tipo",
  stateFilter: "Estado",
  filterAll: "Todo",
  filterIncoming: "Entrante",
  filterOutgoing: "Saliente",
  filterDelivery: "Entrega",
  filterFriendControl: "Amistades",
  needsAttention: "Necesita atención",
  clearFilters: "Limpiar",
  noFilterMatches: "Nada coincide con estos filtros.",
  pageNumber: (page: number) => `Página ${page}`,
  closeActivity: "Cerrar actividad",
  help: "Acerca de la actividad de red",
  previous: "Anterior",
  next: "Siguiente",
  empty: "Aún no hay actividad.",
  detailsTitle: "Detalle del paquete",
  technicalDetails: "Detalles técnicos",
  openDetails: (peerName: string) => `Abrir detalles de ${peerName}`,
  retry: "Reintentar",
  waiting: "Esperando",
  waitingGroup: (count: number, peerName: string, morePages: boolean) => {
    const rules = new Intl.PluralRules("es-ES");
    const prefix = morePages ? "Al menos " : "";
    return rules.select(count) === "one"
      ? `${prefix}${count} mensaje para ${peerName} está esperando`
      : `${prefix}${count} mensajes para ${peerName} están esperando`;
  },
  waitingGroupScope: "Abre el grupo para ver cada entrega.",
  deliveryExplanation: "Estado de la entrega",
  deliveryReason: (reason: ActivityDeliveryReason): string => {
    switch (reason) {
      case "queued": return "En cola; aún no se ha intentado.";
      case "confirmation_pending": return "Esperando que su dispositivo lo confirme.";
      case "confirmation_unverified": return "La respuesta no confirmó la entrega.";
      case "peer_unreachable": return "No se pudo llegar a su dispositivo.";
      case "peer_needs_update": return "El contacto necesita actualizar Yappers para esto.";
      case "local_failure": return "Este intento no pudo completar la entrega.";
      case "delivery_stopped": return "Se detuvieron los reintentos automáticos. Abre el chat para reenviar.";
      case "local_receipt_missing": return "Entrega registrada, pero aquí no hay detalles del recibo.";
      case "local_delivery_missing": return "Este dispositivo no tiene detalles locales de esta entrega.";
      case "cancelled": return "Los reintentos se cancelaron en este dispositivo.";
      case "expired": return "Terminó el periodo de reintentos de la entrega.";
      case "none": return "No hay ningún motivo de entrega registrado para este elemento.";
    }
  },
  deliveryRecovery: (recovery: ActivityDeliveryIssue["recovery"]): string => {
    switch (recovery) {
      case "wait": return "Puedes esperar; sigue reintentando.";
      case "retry": return "Puedes intentarlo de nuevo desde este dispositivo.";
      case "open_conversation": return "Abre la conversación para revisar los mensajes disponibles aquí.";
      case "check_other_device": return "Revisa este chat en tu otro dispositivo.";
      case "none": return "No hay ninguna acción de entrega disponible aquí.";
    }
  },
  deliverySource: (source: ActivityDeliveryIssue["source"]): string => source === "local_state"
    ? "Basado en los registros locales de este dispositivo." : source === "current_attempt"
      ? "Indicado por este intento manual." : "Este dispositivo no tiene detalles verificados del motivo.",
  openConversation: "Abrir conversación",
  actionPending: "Ejecutando la acción de entrega…",
  lastManualAction: "Última acción manual",
  noManualAction: "No se registró ninguna acción de entrega manual en esta sesión.",
  targetChanged: "Esta entrega cambió. Abre sus detalles más recientes.",
  failureStage: "Etapa del fallo del intento",
  /** A retry's failure stage in words; a stage this build does not know is named as it came. */
  failureStageLabel: (stage: string): string => {
    switch (stage) {
      case "route_authority": return "Comprobando la ruta del dispositivo del contacto";
      case "connect": return "Conectando";
      case "stream": return "Abriendo el flujo";
      case "frame": return "Enviando los datos";
      case "resource": return "Recursos locales";
      case "timeout": return "Se agotó el tiempo";
      case "receipt_settlement": return "Confirmando el recibo";
      default: return `Etapa no reconocida (${stage})`;
    }
  },
  failureCode: "Código de diagnóstico del intento",
  retryOutcome: (outcome: DeliveryRetryOutcome["outcome"] | null): string => {
    switch (outcome) {
      case "delivered": return "Intentado: el dispositivo del contacto confirmó la entrega.";
      case "still_waiting": return "Intentado: aún esperando la confirmación de entrega.";
      case "mailbox_queued": return "Intentado: se puso en cola una copia en el buzón; la entrega aún no está confirmada.";
      case "not_attempted": return "No se ejecutó ningún intento de entrega para esta solicitud.";
      case "unavailable": return "El resultado exacto de esta solicitud no está disponible.";
      case null: return "No hay un resultado verificado de esta entrega.";
    }
  },
  cancelDelivery: "Cancelar entrega",
  confirmCancel: "¿Cancelar esta entrega?",
  confirmCancelDescription: (peerName: string) => `Detiene los reintentos hacia ${peerName}. Una copia ya recibida no se puede recuperar.`,
  keep: "Mantener",
  retryPending: "Solicitud de reintento pendiente.",
  cancelResult: (state: DeliveryActionResponse["state"]) =>
    state === "cancelled" ? "Envío cancelado." : "Cancelación no confirmada.",
  actionError: (code: string) => commandErrorMessage("en", code, "activity.actionError"),
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Red sin configurar";
      case "waiting_for_account":
        return "Esperando cuenta";
      case "starting":
        return "Iniciando la red";
      case "ready":
        return "La red está activa";
      case "error":
        return "La red necesita atención";
      case "stopped":
        return "Red detenida";
    }
  },
  packetId: "ID del paquete",
  deliveryId: "ID de entrega",
  contentType: "Tipo de contenido",
  size: "Tamaño",
  localRecordDevice: "Dispositivo del registro local",
  attempt: "Intento",
  lastAttempt: "Último intento",
  nextAttempt: "Próximo intento",
  terminalTime: "Hora de finalización",
  outgoingContent: "Contenido saliente",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Entrante" : "Saliente",
  /** In human words, never the raw packet kind (`contentType` sits in the details panel instead). */
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Mensaje directo";
      case "friend_decision":
        return "Decisión de amistad";
    }
  },
  state: (state: ActivityItemSnapshot["state"] | "waiting" | "cancelled"): string => {
    switch (state) {
      case "sent":
        return "Enviado";
      case "pending":
        return "Pendiente";
      case "waiting":
        return "Esperando";
      case "cancelled":
        return "Cancelado";
      case "retrying":
        return "Reintentando";
      case "received":
        return "Recibido";
      case "failed":
        return "Fallido";
      case "expired":
        return "Caducado";
      case "unavailable":
        return "No disponible";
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
        return "Rechazado";
      case "rate_limited":
        return "Límite de frecuencia";
      case "timed_out":
        return "Se agotó el tiempo";
      case "retry_scheduled":
        return "Reintento programado";
      case "transport_error":
        return "Error de conexión";
      case "malformed":
      case "invalid_signature":
        return "Solicitud no válida";
    }
  },
  error: (code: string): string => commandErrorMessage("en", code, "activity.error"),
} as const;
