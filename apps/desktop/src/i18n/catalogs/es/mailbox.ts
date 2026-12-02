import { commandErrorMessage } from "../../commandErrors";
// Catalog for the settings page's mailbox section (plan slice M07i, owner
// decision 58): which mailbox the account's HubCard names, what is in use
// now and why it differs from the choice, the refusals a change meets, and
// the test of a pasted route (test round 1, T39).

import type {
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";

export const mailboxMessages = {
  setupStatus: "Configuración",
  setUp: "Configurar",
  deliveryHealth: "Entrega sin conexión",
  health: {
    unknown: "Aún sin comprobar",
    healthy: "Disponible",
    degraded: "La entrega puede tardar más",
    unavailable: "No disponible ahora mismo",
  },
  signup: {
    label: "Configurando tu buzón",
    progress: "Configurando tu buzón… La primera conexión puede tardar un poco más mientras tu dispositivo hace una pequeña comprobación de seguridad.",
    busy: "El buzón está ocupado; esto puede tardar un minuto.",
  },
  section: "Buzón",
  title: "Buzón",
  description:
    "Guarda los mensajes mientras Yappers está cerrado.",
  choicesLabel: "Elige tu buzón",
  operator: "Buzón de Yappers",
  recommended: "Recomendado",
  custom: "Un buzón personalizado",
  routeLabel: "Configuración del buzón (JSON)",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Pega primero la ruta del buzón.";
      case "too_large":
        return "Esta ruta es demasiado grande para ser una ruta de buzón.";
      case "not_json":
        return "Esto no es JSON válido. Pega la ruta exactamente como la recibiste.";
      case "shape":
        return "Esto no es una ruta de buzón. Pega el archivo que te dieron tal cual.";
    }
  },
  test: "Probar",
  testing: "Probando…",
  answered: (time: string) => `El buzón respondió en ${time} ms.`,
  testFailed: (error: MailboxTestError, code?: string): string => commandErrorMessage("en", code ?? "mailbox_test_" + error, "mailbox.testFailed"),
  checking: "Aplicando la configuración del buzón…",
  apply: "Aplicar",
  applied: "Ajustes del buzón aplicados.",
  notSetUp: "Aún sin configurar",
  setupPending: "La configuración del buzón no ha terminado. Mantén la app en línea para reintentar.",
  loadError: "No se pudieron cargar los ajustes del buzón.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("en", code, "mailbox.refusal", graceEnds),
  switch: {
    advanced: "Avanzado",
    change: "Cambiar de buzón",
    account: "El ID de tu cuenta",
    copy: "Copiar ID de cuenta",
    copied: "ID de cuenta copiado",
    choices: "Usar",
    operator: "Buzones de Yappers",
    custom: "Mi servidor",
    mixed: "Mi servidor + un buzón de Yappers",
    recommend: "Recomendado para un servidor en casa. Tú eliges.",
    main: "Abre esto en tu dispositivo principal para cambiar tu buzón.",
    route: "Pega el enlace del servidor o la configuración del buzón",
    check: "Comprobar buzón",
    checking: "Comprobando…",
    review: "Revisar cambio",
    probe: "La comprobación puede crear una asignación y una prueba cifrada temporal. No avisa a tus amigos.",
    labels: ["Identidad del servidor", "Respuesta del servidor", "Cuenta permitida", "Cuenta aceptada", "Prueba guardada", "Prueba releída"],
    passed: "Superado",
    failed: "Fallido",
    pending: "Sin comprobar",
    checked: "Comprobado",
    invalid: "Pega el enlace o la configuración de un solo servidor.",
    summary: "Se avisará a tus amigos de que dejen los mensajes nuevos en tu buzón nuevo. Tus notificaciones del teléfono pasarán por él. Un buzón equivocado o poco fiable puede impedir que te lleguen mensajes. Si tu único buzón está caído, los mensajes de tus amigos esperan hasta que vuelva o hasta que ambos estén en línea.",
    phrase: "Sé lo que estoy haciendo",
    prompt: "Escribe la frase para confirmar este cambio.",
    confirm: "Confirmar cambio de buzón",
    requested: "Cambio solicitado. Los dispositivos sin conexión quedan pendientes.",
    error: "El cambio no pudo continuar. Comprueba el buzón de nuevo.",
    devicesPending: "dispositivos pendientes. Abre Yappers en ellos para continuar.",
    reasons: {
      account_not_allowed: "Este buzón no permite tu cuenta. Añade el ID de tu cuenta a su lista de permitidos y vuelve a comprobar.",
      full: "El buzón está lleno.",
      identity: "La clave del servidor no coincide con esta configuración.",
      check_failed: "Falló la comprobación del buzón.",
      check_too_soon: "Espera un minuto antes de volver a comprobar este buzón.",
    },
    failures: ["La clave del servidor no coincide con esta configuración.", "El buzón no respondió.", "Este buzón no permite tu cuenta.", "El servidor rechazó una asignación para tu cuenta.", "El buzón no guardó la prueba.", "No se pudo releer la prueba guardada."],
  },
} as const;
