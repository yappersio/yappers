import { commandErrorMessage } from "../../commandErrors";
// Panic and deadhand (test round 1, T44; Briar's panic button, GrapheneOS's duress PIN and Telegram's
// "delete my account if away for" are the models): Settings > Privacy's group, the dialog that turns a
// trigger on, changes it or turns it off (with its recovery-words check), the confirmations, and the
// panic prompt. A wipe erases this device only, which the words say wherever they could be read as the
// account's; they never claim a guarantee the app cannot keep (other people's copies, a solid-state
// drive's leftovers, the account's other devices).

export type DeadhandTriggerName = "panic" | "duress" | "inactivity";
export type DeadhandModeName = "on" | "change" | "off";

const TRIGGER_NAMES = {
  panic: "el atajo de pánico",
  duress: "la contraseña de coacción",
  inactivity: "el borrado por inactividad",
} as const;

/** "3 days", "1 day". */
function days(count: number): string {
  const rules = new Intl.PluralRules("es-ES");
  switch (rules.select(count)) {
    case "one":
      return "1 día";
    case "many":
      return `${count} días`;
    default:
      return `${count} días`;
  }
}

export const deadhandMessages = {
  // Settings > Privacy > Panic and deadhand.
  settings: {
    groupTitle: "Pánico y borrado automático",
    groupDescription:
      "Borra rápidamente los datos de Yappers en este dispositivo: con un atajo, una segunda contraseña o tras un tiempo sin usarlo.",
    // Phones have no system-wide shortcut, so their description leaves the panic shortcut out (#30).
    mobileGroupDescription:
      "Borra los datos de Yappers en este dispositivo: con una segunda contraseña o tras un tiempo sin usarlo.",
    unreadableTitle: "No se pudieron leer estos ajustes",
    unreadable: "No se cambió nada. Inténtalo de nuevo en un momento.",
    needsPasswordTitle: "Configura primero una contraseña de la app",
    needsPassword:
      "Estas funciones necesitan una contraseña de la app. Si la quitas, se desactivan.",
    // A trigger switch tapped without an app password says why, as a toast titled with the
    // trigger's group title that offers Set app password.
    needsPasswordFor: {
      panic: "Configura primero una contraseña de la app. El atajo de pánico solo funciona con una.",
      duress: "Configura primero una contraseña de la app. La contraseña de coacción solo funciona con una.",
      inactivity: "Configura primero una contraseña de la app. El borrado por inactividad solo funciona con una.",
    },
    setPassword: "Configurar contraseña de la app",
    wipeTitle: "Un borrado no se puede deshacer",
    wipe: "Borra todos los datos de Yappers en este dispositivo. Los demás conservan sus copias y tus otros dispositivos no reciben aviso. Solo tus palabras de recuperación u otro dispositivo pueden restaurarlo.",
    diskNote:
      "No está cifrado en el disco, así que un SSD puede conservar rastros de los datos borrados.",

    panicTitle: "Atajo de pánico",
    panicDescription:
      "Pulsa un atajo en cualquier momento y luego tu contraseña de la app: se borran los datos de Yappers en este dispositivo.",
    shortcutLabel: "Atajo",
    shortcutChange: "Cambiar atajo",
    shortcutWorks: "Funciona en todas las apps.",
    shortcutUnavailable:
      "Este atajo no funciona; puede que otra app lo use. Elige otro.",
    shortcutStarting: "Preparando el atajo…",

    duressTitle: "Contraseña de coacción",
    duressDescription:
      "Una segunda contraseña. Si se introduce al desbloquear, borra en silencio los datos de Yappers en este dispositivo.",
    duressIsSet: "Configurada",
    duressHidden: "Yappers no la vuelve a mostrar.",
    duressChange: "Cambiar contraseña",

    inactivityTitle: "Borrar tras un tiempo sin usar",
    inactivityDescription:
      "Si no usas ninguna cuenta en este dispositivo durante ese tiempo, se borrarán los datos locales de esta cuenta.",
    inactivityLabel: "Borrar tras",
    inactivityChange: "Cambiar periodo",
    inactivityOption: (count: number): string => days(count),
    inactivityDue: (when: string): string =>
      `Usa cualquier cuenta aquí antes de ${when} para conservar los datos de esta cuenta en este dispositivo.`,
    inactivityClock:
      "Cuenta desde el último uso de cualquier cuenta aquí. Atrasar el reloj puede impedir el borrado.",

    done: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      switch (trigger) {
        case "panic":
          switch (mode) {
            case "on":
              return "El atajo de pánico está activado.";
            case "change":
              return "El atajo de pánico se cambió.";
            case "off":
              return "El atajo de pánico está desactivado.";
          }
        case "duress":
          switch (mode) {
            case "on":
              return "La contraseña de coacción está activada.";
            case "change":
              return "La contraseña de coacción se cambió.";
            case "off":
              return "La contraseña de coacción está desactivada.";
          }
        case "inactivity":
          switch (mode) {
            case "on":
              return "El borrado por inactividad está activado.";
            case "change":
              return "El borrado por inactividad se cambió.";
            case "off":
              return "El borrado por inactividad está desactivado.";
          }
      }
    },
  },

  // The dialog behind each switch and Change button.
  dialog: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return trigger === "panic"
            ? "Activar el atajo de pánico"
            : trigger === "duress"
              ? "Activar la contraseña de coacción"
              : "Activar el borrado por inactividad";
        case "change":
          return trigger === "panic"
            ? "Cambiar el atajo de pánico"
            : trigger === "duress"
              ? "Cambiar la contraseña de coacción"
              : "Cambiar el periodo de inactividad";
        case "off":
          return trigger === "panic"
            ? "Desactivar el atajo de pánico"
            : trigger === "duress"
              ? "Desactivar la contraseña de coacción"
              : "Desactivar el borrado por inactividad";
      }
    },
    lead: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Yappers olvida la contraseña de coacción. Escribirla contará como contraseña incorrecta."
          : `Yappers deja de usar ${TRIGGER_NAMES[trigger]}. No se borra nada en este dispositivo.`;
      }
      switch (trigger) {
        case "panic":
          return "Elige las teclas que abren el aviso de borrado.";
        case "duress":
          return "Elige una segunda contraseña que borre en silencio los datos de Yappers en este dispositivo.";
        case "inactivity":
          return "Elige cuánto tiempo puedes pasar sin usar ninguna cuenta aquí antes de borrar los datos locales de esta cuenta.";
      }
    },
    submit: (mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return "Activar";
        case "change":
          return "Guardar";
        case "off":
          return "Desactivar";
      }
    },
    appPasswordLabel: "Contraseña de la app",
    appPasswordHint: "Confirma este cambio.",
    duressLabel: "Contraseña de coacción",
    duressRepeatLabel: "Repite la contraseña de coacción",
    showPassword: "Mostrar contraseña",
    periodLabel: "Borrar tras",
    shortcutLabel: "Atajo",
    shortcutHint: "Incluye Ctrl, Alt o Win para que no se active al escribir.",
    shortcutNeedsModifier: "Añade Ctrl, Alt o Win a esa tecla.",
    shortcutRecord: "Elige un atajo",
    shortcutRecording: "Pulsa las teclas… (Esc cancela)",
    proofTitle: "Confirma tus palabras de recuperación",
    proofWordsLead:
      "Necesitarás estas palabras después de un borrado. Introduce las que se pidan.",
    proofWord: (position: number): string => `Palabra ${position}`,
    showWord: "Mostrar palabra",
    proofUseDevice: "Usar otro dispositivo",
    proofUseWords: "Usar palabras de recuperación",
    proofDeviceLead:
      "Necesitarás otro dispositivo para restaurar. Comprobaremos si hay uno.",
    proofNoWordsLead:
      "Tus palabras de recuperación no están en este dispositivo, así que necesitarás otro dispositivo para restaurar.",
  },

  // The shared confirmation before a trigger is armed or cleared.
  confirm: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      return mode === "on" ? `¿Activar ${name}?` : `¿Desactivar ${name}?`;
    },
    description: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Escribirla contará como contraseña incorrecta."
          : "No se borra nada en este dispositivo.";
      }
      switch (trigger) {
        case "panic":
          return "El atajo más tu contraseña de la app borran los datos de Yappers en este dispositivo. No se puede deshacer.";
        case "duress":
          return "Introducirla al desbloquear borra en silencio los datos de Yappers en este dispositivo. No se puede deshacer.";
        case "inactivity":
          return "Si no usas ninguna cuenta aquí a tiempo, se borrarán para siempre los datos locales de esta cuenta.";
      }
    },
    action: (mode: DeadhandModeName): string => (mode === "on" ? "Activar" : "Desactivar"),
    changed: "Estos ajustes cambiaron mientras decidías. No se cambió nada.",
  },

  // The panic prompt, in the look's own card.
  panic: {
    title: "¿Borrar los datos de Yappers en este dispositivo?",
    lead: "Se borra todo lo que Yappers guarda aquí. No se puede deshacer.",
    passwordLabel: "Contraseña de la app",
    wipe: "Borrar datos",
    cancel: "Cancelar",
    wiping: "Borrando los datos de Yappers en este dispositivo. Yappers se reiniciará en un momento.",
    turnedOff: "El atajo de pánico se desactivó. No se borró nada.",
    shortcutFailed: (keys: string): string =>
      `Yappers no pudo registrar el atajo de pánico ${keys}. Puede que otra app lo esté usando.`,
  },

  // What a form's own check says before anything is sent.
  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Introduce tu contraseña de la app.";
      case "password_too_long":
        return "Demasiado larga. Usa como máximo unos 1.000 caracteres.";
      case "duress_empty":
        return "Introduce la contraseña de coacción.";
      case "duress_too_long":
        return "Demasiado larga. Usa como máximo unos 1.000 caracteres.";
      case "duress_mismatch":
        return "Las dos contraseñas de coacción no coinciden.";
      case "shortcut_missing":
        return "Elige primero un atajo.";
      case "shortcut_unchanged":
        return "Ese ya es el atajo de pánico.";
      case "shortcut_voice":
        return "Pulsar para hablar ya usa esta combinación de teclas. Elige otra.";
      case "shortcut_unavailable":
        return "Ese atajo no está disponible. Elige otro.";
      case "period_unchanged":
        return "Ese ya es el periodo.";
      case "proof_incomplete":
        return "Introduce las tres palabras.";
      case "locked":
        return "Yappers está bloqueado. Desbloquéalo e inténtalo de nuevo.";
      case "stale":
        return "Estos ajustes cambiaron mientras tanto. No se cambió nada.";
      default:
        return "Yappers no pudo hacerlo. No se cambió nada.";
    }
  },

  // The refusals of the deadhand commands (the app password's own are in `lock.refusal`).
  refusal: (code: string): string => commandErrorMessage("en", code, "deadhand.refusal"),
} as const;
