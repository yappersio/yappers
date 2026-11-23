import { commandErrorMessage } from "../../commandErrors";
// The app password and the lock screen (test round 1, T30; Telegram Desktop's local passcode is the
// model): the lock screen and the startup prompt, the lock button, what a refused entry says, the
// call surfaces a locked app still shows, Settings > Privacy's app password group and onboarding's
// optional password step. A password protects this device only, which the words say wherever they
// could be read as the account's.

/** "1 second", "20 seconds"; a wait of a minute or more names both. */
function wait(minutes: number, seconds: number): string {
  const rules = new Intl.PluralRules("es-ES");
  const minutePart = rules.select(minutes) === "one" ? "1 minuto" : `${minutes} minutos`;
  const secondPart = rules.select(seconds) === "one" ? "1 segundo" : `${seconds} segundos`;
  if (minutes === 0) return secondPart;
  return seconds === 0 ? minutePart : `${minutePart} ${secondPart}`;
}

const STRENGTH = { weak: "Débil", fair: "Aceptable", good: "Buena", strong: "Fuerte" } as const;

/** The panic and deadhand triggers (test round 1, T44), as a sentence names them. */
const TRIGGER_NAMES = {
  panic: "el atajo de pánico",
  duress: "la contraseña de coacción",
  inactivity: "el borrado por inactividad",
} as const;

/** "a", "a and b", "a, b and c". */
function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} y ${names[names.length - 1]}`;
}

export const lockMessages = {
  // The lock screen and the startup prompt.
  lockedTitle: "Yappers está bloqueado",
  startupTitle: "Bienvenido de nuevo",
  backgroundChange: "Cambiar el fondo del bloqueo",
  unnamedAccount: "Tu cuenta",
  passwordLabel: "Contraseña",
  unlock: "Desbloquear",
  // Content-free facts under the identity while the app is locked (#171).
  ambient: {
    active: "Yappers está activo",
    mirroring: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one"
        ? "Haciendo de espejo de 1 Space"
        : `Haciendo de espejo de ${count} Spaces`;
    },
    holdingBackups: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one"
        ? "Guardando la copia de 1 amigo"
        : `Guardando las copias de ${count} amigos`;
    },
    standardMode: "Conexión estándar",
    privateMode: "Conexión privada",
  },
  capsLock: "Bloq Mayús está activado",
  waitOver: "Ya puedes intentarlo de nuevo.",
  unreadableTitle: "No se pudo comprobar el bloqueo de la app",
  unreadableLead: "No se muestra nada hasta que se pueda. Tus datos no han cambiado.",

  // What a refused entry or command says; a wrong or backed-off entry adds the wait.
  refusal: (code: string): string => commandErrorMessage("en", code, "lock.refusal"),
  retryIn: (minutes: number, seconds: number) => `Inténtalo de nuevo en ${wait(minutes, seconds)}.`,

  // The lock button and its key.
  lockNow: "Bloquear Yappers",
  lockFailed: "No se pudo bloquear Yappers. Inténtalo de nuevo.",
  // Locking by hand while this device streams (issue #133): the lock ends the stream; a call goes on.
  liveConfirm: {
    title: "¿Bloquear Yappers?",
    description: (stream: "screen" | "camera", inCall: boolean): string =>
      `${stream === "camera" ? "Bloquear apaga tu cámara." : "Bloquear termina tu transmisión."}${
        inCall ? " Tu llamada continúa detrás del bloqueo." : ""}`,
    action: "Bloquear",
  },

  // What a locked app still shows of a call: never who is calling, or where.
  incomingCall: "Llamada entrante",
  answerNeedsPassword: "Introduce tu contraseña para responder.",
  accept: "Aceptar",
  decline: "Rechazar",
  inCall: "En una llamada",
  mute: "Silenciar",
  unmute: "Activar micrófono",
  hangUp: "Colgar",
  callEnded: "Esa llamada terminó antes de que pudieras responder.",

  // The password fields shared by Settings and onboarding.
  fields: {
    currentLabel: "Contraseña actual",
    newLabel: "Contraseña nueva",
    repeatLabel: "Repite la contraseña",
    showPassword: "Mostrar contraseña",
    mismatch: "Las dos contraseñas no coinciden.",
    same: "Elige una contraseña distinta de la actual.",
    strengthTitle: "Seguridad de la contraseña",
    strengthLabel: (level: "weak" | "fair" | "good" | "strong") =>
      `Seguridad de la contraseña: ${STRENGTH[level]}`,
    strengthHint: (level: "weak" | "fair" | "good" | "strong") => {
      switch (level) {
        case "weak":
          return "Débil. Usa 12 caracteres o más; unas cuantas palabras sin relación funcionan bien.";
        case "fair":
          return "Aceptable. Añade otra palabra para hacerla más fuerte.";
        case "good":
          return "Buena.";
        case "strong":
          return "Fuerte.";
      }
    },
    forgotTitle: "No hay forma de restablecerla",
    forgot:
      "Si la olvidas, necesitarás tus palabras de recuperación. Yappers no puede restablecerla.",
    deviceOnly: "Protege solo este dispositivo.",
  },

  // Settings > Privacy > App password.
  settings: {
    groupTitle: "Contraseña de la app",
    groupDescriptionOffMobile: "Pide una contraseña cuando Yappers arranca.",
    groupDescriptionOnMobile: "Yappers pide la contraseña cuando arranca.",
    protectsMobile: "Mantiene fuera a otras personas de este dispositivo. No puede proteger un dispositivo comprometido.",
    removeDescriptionMobile: "Yappers deja de pedir una contraseña.",
    removeConfirmDescriptionMobile: "Cualquiera que use este dispositivo puede abrir Yappers.",
    idleDescriptionMobile: "Se bloquea tras este tiempo sin usarse, nunca durante una llamada o transmisión.",
    groupDescriptionOff:
      "Pide una contraseña al arrancar. Bloquea cuando quieras con Ctrl+L.",
    groupDescriptionOn:
      "Pide la contraseña al arrancar. Bloquea cuando quieras con Ctrl+L.",
    protects:
      "Mantiene fuera a quien esté en tu ordenador, pero no a quien toma el control de tu sesión.",
    setAction: "Configurar contraseña",
    setDone: "Contraseña configurada.",
    changeTitle: "Cambiar contraseña",
    changeAction: "Cambiar contraseña",
    changeDone: "Contraseña cambiada.",
    removeTitle: "Quitar contraseña",
    removeDescription:
      "Yappers deja de pedir una contraseña.",
    removeAction: "Quitar contraseña",
    removeDone: "Contraseña quitada.",
    removeConfirmTitle: "¿Quitar la contraseña de la app?",
    removeConfirmDescription:
      "Cualquiera que use este ordenador puede abrir Yappers.",
    removeConfirmAction: "Quitar contraseña",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `También desactiva estas funciones, que necesitan la contraseña: ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}.`,
    removeChanged: "La contraseña de la app cambió mientras decidías. No se quitó nada.",
    staleForm: "La contraseña de la app cambió mientras tanto. No se cambió nada.",
    lockNowAction: "Bloquear ahora",
    idleLabel: "Bloquear automáticamente",
    idleDescription:
      "Tras este tiempo sin usar el ratón o el teclado, nunca durante una llamada o transmisión.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Nunca";
      if (minutes === 60) return "Tras 1 hora";
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(minutes) === "one" ? "Tras 1 minuto" : `Tras ${minutes} minutos`;
    },
    idleSaveFailed: "Esa elección no se pudo guardar. Se aplica hasta que Yappers se reinicie.",
  },

  // Settings > Privacy > Lock: the three switches and their password check (phone; desktop shows
  // the first only).
  lockGroup: {
    title: "Bloqueo",
    askOnOpen: "Pedir contraseña al abrir",
    biometric: "Usar huella o rostro",
    callsRequireUnlock: "Desbloquear para responder llamadas",
    reauthTitle: "Introduce tu contraseña de la app",
    reauthAction: "Confirmar",
    passwordLabel: "Contraseña de la app",
    needPassword: "Activa primero «Pedir contraseña al abrir».",
    wrong: "Contraseña incorrecta. No se cambió nada.",
    throttled: "Demasiados intentos. Inténtalo más tarde.",
    failed: "No se pudo cambiar. Inténtalo de nuevo.",
    biometricOn: "El desbloqueo con huella está activado.",
    biometricOff: "El desbloqueo con huella está desactivado.",
    biometricCancelled: "No se cambió nada.",
    biometricChanged: "Las huellas cambiaron en este teléfono. Introduce tu contraseña de la app y actívalo de nuevo.",
    biometricLockout: "Demasiados intentos. Introduce tu contraseña de la app.",
    callsOn: "Las llamadas piden el desbloqueo del teléfono.",
    callsOff: "Las llamadas se pueden responder en la pantalla de bloqueo.",
    promptTitle: "Desbloquear Yappers",
    promptUsePassword: "Usar contraseña de la app",
    unlockWithBiometric: "Usar huella",
  },

  // Onboarding's optional password step (create and import).
  onboarding: {
    title: "Proteger con una contraseña",
    lead: "Opcional. Yappers la pide al arrancar y cuando lo bloqueas.",
    laterNote: "Puedes configurarla, cambiarla o quitarla más tarde en Ajustes > Privacidad.",
    skip: "Omitir por ahora",
    emptyHint: "Introduce una contraseña o elige Omitir por ahora.",
  },
} as const;
