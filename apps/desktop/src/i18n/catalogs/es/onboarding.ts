import { commandErrorMessage } from "../../commandErrors";
import type { PairingFailure } from "../../../bridge/backend";


export const onboardingMessages = {
  refreshPairing: "Actualizar",
  pairingRefreshed: "Se inició un código de emparejamiento nuevo.",
  pairingOldCodeEnded: "El anterior ya no funciona.",
  // The pre-product frame and the stepper (design-system 10.13).
  progressLabel: "Progreso de la configuración",
  stepChatMode: "Modo de chat",
  stepPermissions: "Permisos",
  stepConnectionPrivacy: "Conexión",
  stepExperience: "Experiencia",
  stepAccount: "Cuenta",
  stepPassword: "Contraseña",
  stepBackup: "Copia de seguridad",
  stepProfile: "Perfil",
  stepReady: "Listo",
  stepImport: "Importar",
  stepPair: "Emparejar",
  // Pick your experience (10.13.1).
  experienceTitle: "Elige tu experiencia",
  experienceSubtitle: "Puedes cambiar tu aspecto en Ajustes.",
  continue: "Continuar",
  // Permissions (phone only, decision 2026-10-25): asked once here, before the first call or message.
  permissionsTitle: "Permite el micrófono y las notificaciones",
  permissionsLead: "Las llamadas y las salas de voz necesitan el micrófono, y las notificaciones traen mensajes nuevos. Puedes cambiar ambos más tarde en Ajustes.",
  permissionMicrophone: "Micrófono",
  permissionMicrophoneHint: "Para llamadas y salas de voz",
  permissionNotifications: "Notificaciones",
  permissionNotificationsHint: "Para mensajes mientras Yappers está cerrado",
  permissionFullScreen: "Llamadas en la pantalla bloqueada",
  permissionFullScreenHint: "Permite mostrar llamadas en la pantalla bloqueada",
  permissionAllow: "Permitir",
  permissionAllowed: "Permitido",
  permissionOpenSettings: "Abrir Ajustes",
  // Entry (10.13.2).
  welcomeTitle: "Te damos la bienvenida a Yappers",
  welcomeLead: "Empieza de cero o trae tu cuenta a este dispositivo.",
  backToExperience: "Volver a las experiencias",
  createAccount: "Crear una cuenta",
  createTitle: "Es mi primera vez en Yappers",
  createDescription:
    "Crea una cuenta y guarda sus 12 palabras de recuperación.",
  existingTitle: "Ya tengo una cuenta",
  existingDescription: "Trae tu cuenta a este dispositivo.",
  importWithSeed: "Usar palabras de recuperación",
  pairThisDevice: "Emparejar con otro dispositivo",
  preparing: "Preparando",
  entryFailed: "No funcionó",
  // Create and backup (10.13.3).
  backupTitle: "Tus palabras de recuperación",
  backupWarningTitle: "Mantén estas palabras en secreto",
  backupWarningBody:
    "Son tu única copia de seguridad, y quien las tenga es dueño de tu cuenta.",
  seedWords: "Palabras de recuperación",
  hideWords: "Ocultar palabras",
  hideWordsShort: "Ocultar",
  showWordsShort: "Mostrar",
  backedUp: "Las he anotado",
  returnToWords: "Volver a las palabras",
  verifyTitle: "Comprueba tu copia de seguridad",
  verifyDetail: "Escribe las palabras de estas posiciones de tu lista.",
  wordPosition: (position: number) => `Palabra ${position}`,
  wordCheckPlaceholder: "Escribe la palabra",
  wordCheckHelp: "Escribe cada palabra exactamente como aparece en tu lista.",
  showWord: "Mostrar palabra",
  verifying: "Comprobando",
  backupOpening: "Abriendo tus palabras de recuperación\u2026",
  backupResumeFailed: "No se pudieron volver a abrir tus palabras",
  // Import (10.13.4).
  importTitle: "Importar con palabras de recuperación",
  importSecurityNote:
    "Restaura tu cuenta y el acceso de administrador. Los mensajes no están incluidos.",
  importSpacesNote:
    "Los Spaces vuelven a medida que se sincronizan tus otros dispositivos, o mediante el enlace de invitación de cualquier miembro.",
  importSourceTitle: "¿Dónde están tus datos?",
  importSourceLead:
    "Tus palabras recuperan la cuenta; elige de dónde vienen los mensajes, los Spaces y los ajustes.",
  importSourceDevice: "Otro dispositivo está en línea",
  importSourceDeviceHint: "Sincroniza desde un dispositivo que ya tenga la sesión iniciada en esta cuenta.",
  importSourceFriend: "Un amigo de confianza tiene una copia de seguridad",
  importSourceFriendHint: "Pregunta al amigo que guarda una copia cifrada de tu cuenta.",
  importSourceFile: "Tengo un archivo de copia de seguridad",
  importSourceFileHint: "Abre el archivo que exportaste de Yappers.",
  importSourceEmpty: "Empezar de cero",
  importSourceEmptyHint: "Entra en la cuenta ahora; tus dispositivos y la copia de un amigo se sincronizarán después.",
  seedWordLabel: (position: number) => `Palabra ${position}`,
  seedPasteHint: "Pega una frase completa o escribe cada palabra.",
  seedLengthLabel: "Número de palabras",
  seedLengthOption: (count: number) => `${count} palabras`,
  seedWordCount: (count: number) => `${count} de 12 o 24 palabras`,
  seedWordCountRequirement: "Introduce exactamente 12 o 24 palabras de recuperación.",
  seedWordStructureRequirement: "Usa palabras en inglés sin números ni puntuación.",
  showSeedWords: "Mostrar palabras",
  clearSeedWords: "Borrar",
  clearSeedConfirmTitle: "¿Borrar las palabras escritas?",
  clearSeedConfirmBody: "Se quita cada palabra que escribiste en esta pantalla.",
  clearSeedConfirmAction: "Borrar palabras",
  leaveImportConfirmTitle: "¿Volver y borrar las palabras?",
  leaveImportConfirmBody: "Se quita cada palabra que escribiste en esta pantalla al salir.",
  leaveImportConfirmAction: "Volver",
  importing: "Importando",
  import: "Importar",
  // Profile setup (10.13.6).
  profileSetupTitle: "Configura tu perfil",
  profileSetupLead: "Añade el nombre que ve la gente. La foto, Acerca de y Estado son opcionales.",
  profilePreviewName: "Tu nombre visible",
  displayName: "Nombre visible",
  displayNamePlaceholder: "Tu nombre o un apodo",
  displayNameHelp: "Quien te añade ve este nombre. Puedes cambiarlo más tarde.",
  displayNameRequired: "Añade un nombre para continuar.",
  displayNameCount: (count: number, limit: number) => `${count}/${limit}`,
  about: "Acerca de",
  aboutPlaceholder: "Una línea sobre ti",
  aboutHelp: "Opcional. Lo ven tus contactos aceptados.",
  profileStatus: "Estado del perfil",
  profileStatusPlaceholder: "Disponible, ocupado o el tuyo",
  profileStatusHelp: "Elige uno o escribe el tuyo, hasta 15 caracteres.",
  profileStatusOptions: "Abrir opciones de estado del perfil",
  profileStatusTemplates: ["Disponible", "Ocupado", "Concentrado", "Ausente"],
  profileStatusSuggested: "Sugerido",
  profileStatusCustom: "Personalizado",
  profileStatusClear: "Borrar estado",
  profileStatusUseCustom: (value: string) => `Usar \u201c${value}\u201d`,
  profileStatusOptionCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? "1 opción disponible"
      : `${count} opciones disponibles`;
  },
  profileStatusChooseCustom: "Elige el estado personalizado de la lista antes de guardar.",
  profileStatusCount: (count: number, limit: number) => `${count} / ${limit} caracteres`,
  profilePrivacy:
    "Tu nombre puede verlo cualquiera. Acerca de y el estado son solo para amigos.",
  saveProfile: "Guardar perfil",
  // Finalization and the handoff (10.13.7).
  finalizationTitle: "Tu Yappers está listo",
  finalizationDetail: "Comprobado en este dispositivo.",
  finalizationIdentity: "Identidad",
  finalizationIdentityReady: "La identidad de la cuenta está lista",
  finalizationDevice: "Este dispositivo",
  finalizationDeviceSecured: "Este dispositivo está listo",
  finalizationDeviceAttention: "Este dispositivo necesita atención",
  finalizationStorage: "Almacenamiento local",
  finalizationStorageReady: "El almacenamiento está listo",
  finalizationStorageDegraded: "El almacenamiento necesita atención",
  finalizationStorageUnavailable: "El almacenamiento no está disponible",
  finalizationNetwork: "Red",
  finalizationNetworkUnconfigured: "Red sin configurar",
  finalizationNetworkWaiting: "La red espera la cuenta",
  finalizationNetworkStarting: "La red está iniciándose",
  finalizationNetworkReady: "La red está lista",
  finalizationNetworkError: "La red informó de un error",
  finalizationNetworkStopped: "La red está detenida",
  finalizationNetworkNonBlocking: "Yappers funciona sin conexión, así que no hace falta esperar.",
  finalizationPreparing: "Abriendo tu cuenta\u2026",
  finalizationContinue: "Entrar en Yappers",
  handoffFrom: "Bienvenida",
  handoffTo: "Inicio",
  // Pairing, the joiner side (10.13.5).
  deviceNameLabel: "Ponle nombre a este dispositivo",
  pairDeviceHeading: "Empareja este dispositivo",
  pairDeviceDetail:
    "En tu otro dispositivo, abre Dispositivos y elige Emparejar dispositivo. Un teléfono escanea este QR; un ordenador escribe el código corto.",
  scanCodeStep: "Muestra un código en tu otro dispositivo (Dispositivos, Emparejar dispositivo, Mostrar un código) y luego escanéalo o escribe su código corto aquí.",
  codeConnectingStep: "Contactando con tu otro dispositivo con su código. Mantén el código abierto allí.",
  enterOtherCode: "Introduce un código de tu otro dispositivo",
  enterOtherCodeHint: "Su código corto (XXXXX-XXXXX) o su código largo.",
  showCodeInstead: "Mostrar un código",
  reachingOtherDevice: "Contactando con tu otro dispositivo…",
  pairingQrCode: "Código QR de emparejamiento",
  comparisonTitle: "Comprueba las palabras",
  comparisonJoinerStep: "Tu otro dispositivo muestra cuatro palabras. Continúa solo si son las mismas.",
  comparisonJoinerAccount: "Uniéndose",
  comparisonNoName: "Sin nombre",
  comparisonMatch: "Coinciden",
  comparisonMismatch: "No coinciden",
  comparisonJoinerConfirmed: "Ahora confirma en tu otro dispositivo.",
  comparisonWhy: "¿Por qué palabras?",
  comparisonWhyBody:
    "Que las palabras coincidan significa que tus dos dispositivos hablan entre sí, no con alguien que copió tu código. ¿No hay palabras en el otro dispositivo? Elige \"No coinciden\".",
  pairingCode: "Código de emparejamiento",
  copyPairingCode: "Copiar",
  pairingCodeCopied: "Copiado",
  pairingCodeCopyFailed: "No se pudo copiar el código de emparejamiento.",
  expiresIn: (countdown: string) => `Caduca en ${countdown}`,
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "El código de emparejamiento caduca en menos de un minuto.";
      case "thirty_seconds":
        return "El código de emparejamiento caduca en menos de 30 segundos.";
      case "ten_seconds":
        return "El código de emparejamiento caduca en menos de 10 segundos.";
      case "expired":
        return "El código de emparejamiento caducó.";
    }
  },
  codeExpired: "Este código caducó",
  accountSyncing: "Poniéndose al día con tu dispositivo",
  accountSyncingDetail:
    "Tu perfil y tus amigos vienen de tu otro dispositivo.",
  devicePreparing: "Instalando",
  devicePreparingDetail: "Configurando este dispositivo de forma segura.",
  pairingCancelling: "Cancelando el emparejamiento",
  pairingCancellingDetail: "Limpiando este emparejamiento.",
  pairingInterrupted: "El emparejamiento se interrumpió",
  pairingDiscardDetail: "Descarta este emparejamiento sin terminar antes de empezar de nuevo.",
  discardPairing: "Descartar emparejamiento",
  retryPairingDiscard: "Reintentar la limpieza",
  pauseSync: "Pausar sincronización",
  resumeSync: "Reanudar sincronización",
  historyUnavailable: "Conecta uno de tus otros dispositivos para recuperar el historial de la cuenta.",
  pairingApprovalReceived: "Aprobación recibida. Mantén abierto el otro dispositivo y reanuda la sincronización aquí.",
  pairingApprovalUnconfirmed: "Este dispositivo aún no ha recibido la aprobación. Reanuda si el otro dispositivo aprobó, o vuelve a la configuración y empareja de nuevo.",
  pairingReturnTitle: "¿Volver a la configuración?",
  pairingReturnDetail: "Se eliminarán el emparejamiento incompleto y sus claves de este dispositivo. Tus otros dispositivos conservarán sus datos. Si este dispositivo aún figura en la lista, elimínalo antes de volver a emparejarlo.",
  pairingReturnToSetup: "Volver a la configuración",
  syncCanResume: "La sincronización puede continuar donde se quedó.",
  resume: "Reanudar",
  retry: "Reintentar",
  diagnosticCode: (code: string) => `Código de diagnóstico: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "El emparejamiento agotó el tiempo";
      case "source_unavailable":
        return "No se encontró el otro dispositivo";
      case "device_limit":
        return "Se alcanzó el límite de dispositivos";
      case "words_mismatch":
      case "words_rejected":
      case "words_timed_out":
      case "invitation_ended":
      case "invitation_expired":
      case "invitation_unreachable":
        return "El emparejamiento se detuvo";
      case "keystore_unavailable":
        return "Este dispositivo no puede guardar sus claves";
      case "interrupted":
        return "El emparejamiento se interrumpió";
      case "withdrawn":
        return "Aprobación de emparejamiento retirada";
      case "sync_refused":
        return "La sincronización no terminó";
      case "failed":
        return "No se pudo completar el emparejamiento";
    }
  },
  failureDetail: (reason: PairingFailure): string =>
    reason === "withdrawn"
      ? "Tu otro dispositivo indica que se eliminó este dispositivo o se retiró la aprobación. Vuelve a la configuración para emparejarlo de nuevo."
      : reason === "sync_refused"
        ? "Parte de tu cuenta no se sincronizó. Mantén ambos dispositivos abiertos con la última versión de Yappers y luego reanuda."
        : commandErrorMessage("es", "pairing_" + reason, "onboarding.failureDetail"),
  error: (code: string): string => commandErrorMessage("es", code, "onboarding.error"),
} as const;
