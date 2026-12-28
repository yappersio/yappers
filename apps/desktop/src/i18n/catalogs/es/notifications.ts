// Catalog of the notifications (plan slice T5): the Settings section, the Space's notification
// level (its menu in the switcher, P-PRESENCE-SCALE section 4), the channel header's bell and the wording of the system
// notifications themselves. The sounds have no words.

import type { MuteDuration } from "../../../app/notifications/muteUntil";
import type { NotificationLevel } from "../../../app/notifications/notificationLevels";

export const notificationsMessages = {
  section: "Notificaciones",
  title: "Notificaciones",
  pushLabel: "Notificaciones push",
  pushHint: "Recibe mensajes nuevos mientras Yappers está cerrado. No se envía el contenido de los mensajes.",
  pushPrivacy: "Desactivadas por defecto en modo privado.",
  pushUnsupported: "Las notificaciones push no están disponibles.",
  pushEnabled: "Notificaciones push activadas.",
  pushDisabled: "Notificaciones push desactivadas.",
  pushFailed: "No se pudieron actualizar las notificaciones push. Inténtalo de nuevo.",
  pushPending: "Actualizando las notificaciones push…",

  mobileSystemTitle: "Notificaciones del sistema",
  mobileEnable: "Mostrar notificaciones del sistema",
  mobileChannelName: "Mensajes y solicitudes de amistad",
  mobileHiddenBody: "Tienes actividad nueva en Yappers.",
  mobileSilentChannelName: "Mensajes y solicitudes de amistad silenciosos",
  mobileCallChannelName: "Llamadas entrantes",
  mobileTransferChannel: "Transferencias de archivos",
  mobileTransferTitle: "Transfiriendo archivos",
  mobileTransferBody: (count: string): string => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(Number(count)) === "one"
      ? "1 transferencia en curso"
      : `${count} transferencias en curso`;
  },
  backgroundConnection: "Mantener la conexión en segundo plano",
  backgroundConnectionDescription: "Entrega más rápida mientras Yappers está en segundo plano. Mantiene una notificación visible y gasta más batería.",
  batteryOptimized: "Android puede detener Yappers en segundo plano para ahorrar batería.",
  batteryOptimizedAction: "Permitir",
  mobilePermissionLoading: "Comprobando el permiso de notificaciones del sistema…",
  mobilePermissionAllowed: "Las notificaciones del sistema están permitidas.",
  mobilePermissionBlocked: "Las notificaciones del sistema están bloqueadas. Permítelas aquí o en los ajustes de Android.",
  mobileChannelBlocked: "Uno o más canales de notificación están bloqueados en los ajustes de Android.",
  mobilePermissionFailed: "No se pudieron leer los ajustes de notificaciones del sistema. Prueba en los ajustes de Android.",
  mobilePermissionRequest: "Permitir notificaciones",
  mobileOpenSystemSettings: "Abrir ajustes de Android",
  mobileFullScreenCalls: "Permite mostrar llamadas en la pantalla bloqueada",
  mobileFullScreenAction: "Abrir ajustes",


  iosOpenSystemSettings: "Abrir ajustes de iOS",
  iosPermissionBlocked: "Las notificaciones del sistema están bloqueadas. Permítelas aquí o en los ajustes de iOS.",
  iosPermissionFailed: "No se pudieron leer los ajustes de notificaciones. Prueba en los ajustes de iOS.",
  iosSoundLimited: "Los sonidos de notificación están desactivados en los ajustes de iOS.",
  iosDeliveryScope: "Depende de iOS y de las notificaciones push.",
  iosSoundScope: "Los sonidos de notificación siguen los ajustes de iOS.",
  mobileSystemUnavailable: "Las notificaciones del sistema aún no están disponibles. Los sonidos de abajo suenan mientras Yappers está abierto.",
  mobileDoNotDisturbDescription: "Silencia las notificaciones aquí. Los sonidos de la interfaz y la respuesta táctil siguen activos.",
  haptics: "Respuesta táctil",

  description:
    "Notificaciones, sonidos y No molestar en este dispositivo.",
  desktop: "Mostrar notificaciones de escritorio",

  showContent: "Mostrar el contenido de los mensajes",
  showContentDescription:
    "Desactivado: las notificaciones solo dicen que hay un mensaje nuevo.",
  soundsGroup: "Sonidos",
  sounds: "Reproducir sonidos de notificación",

  volume: "Volumen",
  volumePercent: (percent: number): string => `${percent}%`,
  testSound: "Reproducir un sonido de prueba",
  uiSoundsGroup: "Sonidos de la interfaz",
  uiSounds: "Reproducir sonidos de la interfaz",

  uiVolume: "Volumen de la interfaz",
  clickSounds: "Reproducir sonidos al pulsar botones",

  doNotDisturb: "No molestar",
  doNotDisturbDescription:
    "Silencia todas las notificaciones aquí. Los sonidos de la interfaz y los contadores sin leer se mantienen.",

  spaceNotifications: "Notificaciones",
  notificationLevel: (level: NotificationLevel): string => {
    switch (level) {
      case "all":
        return "Todos los mensajes";
      case "mentions":
        return "Solo menciones";
      case "nothing":
        return "Nada";
    }
  },
  muteChannel: "Silenciar canal",
  mute: {
    mute: "Silenciar",
    unmute: "Reactivar",
    muteChannel: "Silenciar canal",
    unmuteChannel: "Reactivar canal",
    muteChat: "Silenciar chat",
    unmuteChat: "Reactivar chat",
    duration: (duration: MuteDuration): string => {
      switch (duration) {
        case "15m":
          return "15 minutos";
        case "1h":
          return "1 hora";
        case "8h":
          return "8 horas";
        case "24h":
          return "24 horas";
        case "forever":
          return "Hasta que lo reactive";
      }
    },
    /** `remaining` is null for a mute that lasts until it is turned back on. */
    status: (remaining: { unit: "minutes" | "hours"; amount: number } | null): string => {
      if (remaining === null) return "Silenciado \u{b7} hasta que lo reactives";
      const rules = new Intl.PluralRules("es-ES");
      const left = rules.select(remaining.amount) === "one"
        ? "queda 1"
        : `quedan ${remaining.amount}`;
      return `Silenciado \u{b7} ${left} ${remaining.unit === "minutes" ? "min" : "h"}`;
    },
  },
  conversationGone: "Esa conversación ya no está disponible.",
  muteLimitReached: "Hay demasiados Spaces o canales silenciados. Reactiva el sonido de uno para silenciar otro.",
  toast: {
    newMessage: "Mensaje nuevo",
    newMention: "Mención nueva",
    inviteLink: "Enlace de invitación",
    friendCode: "Código de amigo",
    code: "Código",
    newMessages: (count: string): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(count)) === "one"
        ? `${count} mensaje nuevo`
        : `${count} mensajes nuevos`;
    },
    summaryBody: (count: string, text: string): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(count)) === "one"
        ? `${count} mensaje nuevo \u{00b7} ${text}`
        : `${count} mensajes nuevos \u{00b7} ${text}`;
    },
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender}: ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} te mencionó: ${text}`,
    unknownActor: "Persona desconocida",
    friendRequestTitle: "Solicitud de amistad nueva",
    friendRequestBody: (name: string): string => `${name} quiere ser tu amigo.`,
    friendRequestsTitle: "Solicitudes de amistad nuevas",
    friendRequestsBody: (count: string): string => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(Number(count)) === "one"
        ? `${count} persona quiere ser tu amigo.`
        : `${count} personas quieren ser tus amigos.`;
    },
    friendAcceptedTitle: "Solicitud de amistad aceptada",
    friendAcceptedBody: (name: string): string => `${name} aceptó tu solicitud de amistad.`,
    lockedTitle: "Yappers",
    lockedBody: "Tienes actividad nueva. Desbloquea Yappers para verla.",
    untitledGroup: "Chat de grupo",
  },
};
