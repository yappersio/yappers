import { commandErrorMessage } from "../../commandErrors";
import type { ActivityItemSnapshot, AppSnapshot } from "../../../bridge/backend";

export const homeMessages = {
  title: "Inicio",
  contextTitle: "Red",
  spacesSectionTitle: "Spaces",
  peopleSectionTitle: "Personas",
  showAllSpaces: "Mostrar todos los Spaces",
  showAllPeople: "Mostrar todas las personas",
  noSpacesYet: "Aún no hay Spaces.",
  noPeopleYet: "Aún no hay personas.",
  spaceUnreadCount: (count: number) => `${count} sin leer`,
  setUpProfileTitle: "Configura tu perfil",
  /** The greeting before the display name ("Good evening, Deniz"); the name follows it. */
  greetingLead: (period: "morning" | "afternoon" | "evening" | "night"): string => {
    switch (period) {
      case "morning":
        return "Buenos días,";
      case "afternoon":
        return "Buenas tardes,";
      case "evening":
        return "Buenas noches,";
      case "night":
        return "Buenas noches,";
    }
  },
  devicesTitle: "Tus dispositivos",
  allDevices: "Todos los dispositivos",
  voicePeople: "En la sala",
  voicePeopleMore: (count: number) => `+${count}`,
  voiceGoToRoom: "Ir a la sala",
  /** The unread Spaces under the attention items (decision 2026-09-29). */
  unreadSpacesTitle: "Sin leer en Spaces",
  unreadSpacesAll: "Ver todo",
  unreadSpacesMoreChannels: (count: number) => `+${count}`,
  unreadMentionsLabel: (count: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(Number(count)) === "one"
      ? `${count} mención sin leer`
      : `${count} menciones sin leer`;
  },
  unreadMentionsPartial: "Puede que falten algunas menciones",
  unreadSpaceLabel: (space: string, count: string, channel: string) =>
    `${space}: ${count} sin leer. Abre #${channel}`,
  moreDevices: (count: number) => `+${count} más`,
  recentActivityTitle: "Actividad reciente",
  recentActivityLoading: "Cargando actividad reciente…",
  recentActivityEmpty: "No hay actividad reciente.",
  recentActivityFailed: (_code: string) => commandErrorMessage("en", _code, "home.recentActivityFailed"),
  activityState: (state: ActivityItemSnapshot["state"]): string => {
    switch (state) {
      case "sent":
        return "Enviado";
      case "pending":
        return "Pendiente";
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
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "ready":
        return "La red está activa";
      case "starting":
        return "La red está iniciándose";
      case "waiting_for_account":
        return "Esperando una cuenta";
      case "unconfigured":
        return "Red sin configurar";
      case "error":
        return "Error de red";
      case "stopped":
        return "Red detenida";
    }
  },
  attention: "Necesita atención",
  recentTitle: "Reciente",
  recentNew: "Nuevo",
  recentShowInChat: "Mostrar en el chat",
  requestsTitle: "Solicitudes de amistad",
  requestsAll: (count: number) => `Todas (${count})`,
  settingsAction: "Ajustes",
  viewActivityAction: "Ver actividad",
  retryAction: "Reintentar",
  contentStorageDegraded: "El almacenamiento necesita atención.",
  contentStorageDegradedDetail: "Libera espacio o cambia los límites en Ajustes.",
  refreshFailed: (_code: string) =>
    commandErrorMessage("en", _code, "home.refreshFailed"),
  refreshFailedDetail: "Puede que parte de la información esté desactualizada hasta que esto funcione.",
} as const;
