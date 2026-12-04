import { commandErrorMessage } from "../../commandErrors";
// The invite dialog (test round 1, wave 3, T41; two tabs since T69): the Friends tab that sends
// each friend their own invite as a message, the view that follows each person's invite, the
// summary it returns with, "Invites you sent", and the Link or code tab with the Space's own code.
// The words for a delivery say only what the app can prove: a message is "queued" once this device
// holds it and "delivered" once a device of theirs confirmed it; anything else is unknown.

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type {
  SentInviteDelivery,
  SentInviteState,
} from "../../../features/scopedSpaces/sentInvites";



/** One friend the picker left out when Invite was pressed, and why. */
interface LeftOut {
  name: string;
  reason: "member" | "blocked" | "not_friend";
}

export const inviteFlowMessages = {
  title: "Invitar a personas",
  sendingTitle: "Enviando invitaciones",
  description: (spaceName: string) => `Invita a personas a ${spaceName}.`,
  sendingDescription: "Cada persona recibe su propia invitación, como mensaje.",

  // The two tabs.
  tabs: {
    label: "Formas de invitar",
    friends: "Amigos",
    link: "Enlace o código",
  },

  // The Friends tab: one Invite per friend, which turns into that friend's own outcome.
  picker: {
    label: "Amigos a los que invitar",
    search: "Buscar amigos",
    clearSearch: "Limpiar búsqueda",
    noMatch: (query: string) => `Ningún amigo coincide con “${query}”.`,
    optionCount: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 amigo" : `${count} amigos`;
    },
    hint: "Cada amigo recibe su propia invitación, como mensaje.",
    pickedCount: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "1 persona elegida" : `${count} personas elegidas`;
    },
    inviteSelected: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? "Invitar a la persona elegida" : `Invitar a ${count}`;
    },
    inviteOne: "Invitar",
    inviteOneLabel: (name: string) => `Invitar a ${name}`,
    sendingOne: (name: string) => `Enviando la invitación a ${name}…`,
    sentOne: "Enviada",
    sentOneLabel: (name: string) => `Invitación enviada a ${name}`,
    checking: "Comprobando quién ya está en este Space…",
    checkFailed: "No se pudo comprobar quién ya está en este Space.",
    checkRetry: "Reintentar",
    noFriends: "Aún no tienes amigos a los que invitar. Añade amigos en Personas.",
    everyoneIn: "Todos tus amigos ya están en este Space.",
    otherTab: "Compartir un enlace o código",
    leftOut: (people: readonly LeftOut[]): string => {
      if (people.length === 1) {
        const { name, reason } = people[0];
        switch (reason) {
          case "member":
            return `${name} ya está en este Space, así que no se envió ninguna invitación.`;
          case "blocked":
            return `Bloqueaste a ${name}, así que no se envió ninguna invitación.`;
          case "not_friend":
            return `${name} ya no está en tu lista de amigos, así que no se envió ninguna invitación.`;
        }
      }
      return `${people.length} personas quedaron fuera: se unieron a este Space o ya no están disponibles.`;
    },
  },

  // The morphed view: one row per person.
  sending: {
    listLabel: "Progreso de las invitaciones",
    statusLabel: (kind: "sending" | "queued" | "delivered" | "failed"): string => {
      switch (kind) {
        case "sending":
          return "Enviando";
        case "queued":
          return "En cola";
        case "delivered":
          return "Entregada";
        case "failed":
          return "No enviada";
      }
    },
    statusDetail: (kind: "sending" | "queued" | "delivered"): string => {
      switch (kind) {
        case "sending":
          return "Enviando la invitación…";
        case "queued":
          return "Llega cuando se conecten.";
        case "delivered":
          return "Ya tienen la invitación.";
      }
    },
    retry: "Reintentar",
    retryLabel: (name: string) => `Reintentar la invitación para ${name}`,
    retryAll: "Reintentar las fallidas",
    back: "Atrás",
    progress: (done: number, total: number) => `${done} de ${total} hechas`,
    failure: (code: string): string => commandErrorMessage("en", code, "inviteFlow.failure"),
  },

  // What the picker says when a run ends, and the toast when it ended with the dialog closed.
  summary: (summary: InviteSummary): string => {
    const rules = new Intl.PluralRules("es-ES");
    const sent = summary.delivered + summary.queued;
    if (summary.failed > 0) {
      return `Invitaciones enviadas: ${sent} de ${summary.total}; fallidas: ${summary.failed}. Pulsa Invitar para reintentar.`;
    }
    if (summary.queued === 0) {
      return rules.select(summary.total) === "one" ? "Invitación entregada." : `${summary.total} invitaciones entregadas.`;
    }
    if (summary.delivered === 0) {
      return rules.select(summary.total) === "one"
        ? "Invitación enviada. Llega cuando se conecten."
        : `${summary.total} invitaciones enviadas. Llegan cuando las personas se conecten.`;
    }
    return `${summary.total} invitaciones enviadas: ${summary.delivered} entregadas, ${summary.queued} en camino.`;
  },
  dismissSummary: "Descartar",
  toastTitle: (failed: number): string => (failed > 0 ? "Algunas invitaciones no salieron" : "Invitaciones enviadas"),

  // The Link or code tab: the Space's own code.
  share: {
    policyLoading: "Comprobando a quién deja entrar este Space…",
    preparing: "Creando un código de invitación…",
    retry: "Reintentar",
    works: (remaining: Remaining, until: string): string => {
      const rules = new Intl.PluralRules("es-ES");
      switch (remaining.unit) {
        case "expired":
          return "Este código ha caducado.";
        case "minutes":
          return rules.select(remaining.count) === "one"
            ? `Funciona durante 1 minuto más (hasta ${until}).`
            : `Funciona durante ${remaining.count} minutos más (hasta ${until}).`;
        case "hours":
          return rules.select(remaining.count) === "one"
            ? `Funciona durante 1 hora más (hasta ${until}).`
            : `Funciona durante ${remaining.count} horas más (hasta ${until}).`;
        case "days":
          return rules.select(remaining.count) === "one"
            ? `Funciona durante 1 día más (hasta ${until}).`
            : `Funciona durante ${remaining.count} días más (hasta ${until}).`;
      }
    },
    worksUntilRevoked: "Funciona hasta que lo revoques.",
    thisSpace: "este Space",
    uses: (policy: "open" | "approval"): string =>
      policy === "open"
        ? "Cualquiera con el código se une al instante."
        : "Cualquiera con el código puede pedir unirse.",
    copyText: "Copiar texto de invitación",
    copied: "Copiado",
    copyFailed: "No se pudo copiar al portapapeles.",
    copiedWithoutLink: "Copiado, pero sin el enlace completo.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `¡Únete a ${spaceName} en Yappers!`,
        `Abre Yappers, elige “${joinLabel}” y pega este código: ${code}`,
        ...(link === null ? [] : ["¿Prefieres un enlace? Pega esto en el mismo sitio:", link]),
      ].join("\n"),
    showLink: "Enlace completo",
    hideLink: "Ocultar enlace completo",
    linkLabel: "Enlace completo",
    linkPreparing: "Creando el enlace…",
    qr: (code: string) => `QR de ${code}`,
    revoke: "Revocar código",
    revokeTitle: "¿Revocar este código de invitación?",
    revokeDetail: "Ya no deja entrar a nadie. Puedes crear uno nuevo.",
    revokeConfirm: "Revocar código",
    revoked: "Código revocado.",
    newCode: "Código nuevo",
    expiredNotice: "Este código ha caducado.",
    shortCodeLabel: "Código corto",
    lookupCodeLabel: "Código YAPPERS",
    shareLinkLabel: "Enlace",
    lifetimeLabel: "El código corto funciona durante",
    lifetime: (lifetime: "day" | "week" | "month" | "never"): string => {
      switch (lifetime) {
        case "day":
          return "1 día";
        case "week":
          return "7 días";
        case "month":
          return "30 días";
        case "never":
          return "No caduca nunca";
      }
    },
    neverWarning: "Un código que nunca caduca puede adivinarse o difundirse con el tiempo.",
    neverTipLabel: "Por qué un código sin caducidad es más arriesgado",
    neverTip: "Un código que nunca caduca puede adivinarse o difundirse con el tiempo, lo que puede traer solicitudes de unión no deseadas. Puedes renovarlo cuando quieras, y activar la aprobación de entrada deja fuera a los desconocidos.",
    approvalHint: "Activa la aprobación de entrada en los ajustes del Space para dejar fuera a los desconocidos.",
    rotate: "Renovar código",
    rotateTitle: "¿Renovar el código corto?",
    rotateDetail: "Recibes un código corto nuevo y el anterior deja de funcionar para nuevas consultas. A quienes ya lo usaron solo se les corta el acceso revocando el código (Revocar código). El código YAPPERS y el enlace completo siguen funcionando.",
    rotateConfirm: "Renovar código",
    lifetimeTitle: "¿Cambiar cuánto dura el código corto?",
    lifetimeDetail: "Esto crea un código corto nuevo y el actual deja de funcionar. El código YAPPERS y el enlace completo siguen funcionando.",
    lifetimeConfirm: "Crear código nuevo",
    shortEnded: "El código corto ha caducado. El código YAPPERS y el enlace siguen funcionando.",
    newShortCode: "Nuevo código corto",
  },

  // Invites you sent, under the Friends tab.
  sent: {
    heading: "Invitaciones que enviaste",
    loading: "Leyendo las invitaciones que enviaste…",
    none: "Aún no se han enviado invitaciones para este Space.",
    unavailable: "Tus invitaciones no se pueden leer ahora mismo.",
    partial: "Algunas invitaciones no se pudieron leer y pueden faltar.",
    partialMore: "Se muestran las invitaciones leídas hasta ahora. Puede que lleguen más antiguas.",
    more: "Buscar más",
    someone: "Alguien",
    state: (state: SentInviteState): string => {
      switch (state) {
        case "available":
          return "Aún sin usar.";
        case "used":
          return "Usada para unirse.";
        case "revoked":
          return "Revocada.";
        case "expired":
          return "Caducada.";
        case "unusable":
          return "Ya no se puede usar.";
        case "held":
          return "No está en vigor aquí.";
        case "unknown":
          return "Aún sin comprobar.";
      }
    },
    delivery: (delivery: SentInviteDelivery): string => {
      switch (delivery) {
        case "sending":
          return "Enviando el mensaje…";
        case "queued":
          return "Mensaje en cola en este dispositivo.";
        case "delivered":
          return "Mensaje entregado.";
        case "failed":
          return "Mensaje no enviado.";
        case "unknown":
          return "Entrega desconocida.";
      }
    },
    copy: "Copiar código",
    copyLabel: (name: string) => `Copiar el código para ${name}`,
    copyLabelSomeone: "Copiar el código para una persona",
    codeInvitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `¡Únete a ${spaceName} en Yappers! Este código está hecho solo para ti.`,
        `Abre Yappers, elige “${joinLabel}” y escríbelo: ${code}`,
      ].join("\n"),
    revoke: "Revocar",
    revokeLabel: (name: string) => `Revocar la invitación para ${name}`,
    revokeLabelSomeone: "Revocar esta invitación",
    revokeTitle: (name: string) => `¿Revocar la invitación para ${name}?`,
    revokeTitleSomeone: "¿Revocar esta invitación?",
    revokeDetail:
      "La invitación y sus códigos dejan de funcionar.",
    revokeConfirm: "Revocar invitación",
  },
} as const;
