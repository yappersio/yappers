import { commandErrorMessage } from "../../commandErrors";
/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  return code.startsWith("code_") || ["own_friend_code", "space_codes_full", "member_friend_code_unavailable",
    "member_unreachable", "member_invite_timeout", "member_friend_requests_refused", "member_invite_busy",
    "short_code_failed"].includes(code)
    ? commandErrorMessage("en", code, "shortCodes.shortCodeErrorMessage") : null;
}

export const shortCodesMessages = {
  scanQr: "Escanear código QR",
  scanFriendTitle: "Escanear el QR de un amigo",
  scanSpaceTitle: "Escanear el QR de un Space",
  scanPairTitle: "Escanear el código del dispositivo nuevo",
  scanJoinTitle: "Escanear el código de tu otro dispositivo",
  scanHint: "Apunta la cámara al código. Comprueba el campo antes de confirmar.",
  scanPermissionDenied: "Hace falta acceso a la cámara para escanear. Permítelo en los ajustes de Android o pega el código.",
  iosScanPermissionDenied: "Hace falta acceso a la cámara para escanear. Permítelo en los ajustes de iOS o pega el código.",
  scanTimeout: "El escáner se cerró tras cinco minutos. Puedes volver a abrirlo.",
  scanUnavailable: "La cámara no pudo escanear. Inténtalo de nuevo o pega el código.",
  scanUnsupported: "Este código QR no va aquí. Escanea el tipo de código correcto.",
  friendCodeTitle: "Tu código de amigo",
  friendCodeDetail: "Cualquiera con este código puede enviarte una solicitud de amistad. Cambia cada día.",
  friendCodePreparing: "Preparando tu código de amigo…",
  friendCodeRetry: "Reintentar",
  codeStepPreparing: "Preparando tu código…",
  codeStepPublishing: "Publicando tu código…",
  codeSlow: "Está tardando más de lo normal. Revisa tu conexión.",
  connecting: "Conectando a la red…",
  friendCodeQrTitle: "QR del código de amigo",
  friendCodeQrDetail: "Este QR no caduca. Compártelo solo con quienes quieras que te escriban.",
  friendLinkLabel: "Enlace de amigo",
  fullInviteShow: "Enlace completo",
  fullInviteHide: "Ocultar enlace completo",
  fullInviteDetail: "Funciona incluso cuando no se puede buscar el código.",
  changeLink: "Cambiar enlace",
  changeLinkTitle: "¿Cambiar tu enlace de amigo?",
  changeLinkDetail:
    "El enlace y el QR antiguos dejan de funcionar pronto. Tus amigos se quedan.",
  copyCode: "Copiar código",
  copyLink: "Copiar enlace",
  copied: "Copiado",
  copyFailed: "No se pudo copiar al portapapeles.",
  showQr: "Mostrar QR",
  codeQr: (code: string) => `QR de ${code}`,
  changeCode: "Cambiar código",
  changeCodeTitle: "¿Cambiar tu código de amigo?",
  changeCodeDetail:
    "El código antiguo deja de funcionar pronto. Tus amigos se quedan.",
  changeCodeConfirm: "Cambiar código",
  friendFieldLabel: "Código de amigo o invitación",
  friendFieldHint: "Un código de amigo se parece a 4XH2K-9MQ7R o empieza por YAPPERS:. Una invitación larga también sirve.",
  findPerson: "Buscar",
  previewQuestion: "¿Es quien esperas?",
  messageFriend: "Enviar mensaje",
  previewUnnamed: "Sin nombre compartido",
  friendFieldRequired: "Introduce un código de amigo o pega una invitación.",
  wrongKindInFriendField: "Ese es un código de Space. Úsalo en Unirse con un código o enlace.",
  spaceFieldLabel: "Código de invitación o enlace",
  spaceFieldHint: "Pega un código corto como 4XH2K-9MQ7R, un código que empiece por YAPPERS: o un enlace para unirte.",
  wrongKindInSpaceField: "Ese es un código de amigo. Úsalo en Añadir persona.",
  memberRequestSent: (name: string) => `Solicitud de amistad enviada a ${name}.`,
  memberRequestFailed: (name: string) => `No se pudo enviar una solicitud de amistad a ${name}`,
  dismiss: "Descartar",
} as const;
