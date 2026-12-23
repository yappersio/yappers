import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  exportLogs: "Exportar registros",
  exportLogsDescription: "Registros recientes de la app para solucionar problemas.",
  exportLogsAction: "Guardar ZIP",
  logsExported: "Registros exportados.",
  blockedPeople: "Personas bloqueadas",
  tabGeneral: "General",
  tabPreviews: "Vistas previas",
  tabLockBackup: "Bloqueo y copia",
  tabLooks: "Aspectos",
  tabSharing: "Compartir",
  tabData: "Datos",
  tabAlerts: "Avisos",
  tabSounds: "Sonidos",
  tabServer: "Tu servidor",
  tabLicences: "Licencias",
  tabLimits: "Límites",
  pokes: {
    title: "Toques",
    description: "Un pequeño toque entre amigos que están en línea a la vez.",
    toggle: "Recibir toques",
    toggleDescription:
      "Tus amigos podrán darte un toque mientras ambos estéis en línea. Desactivado por defecto.",
    selfOffHint: "Actívalo para dar toques a amigos que también lo tengan activado.",
    failedTitle: "No se pudo guardar.",
    failed: "La opción no cambió. Inténtalo de nuevo.",
  },
  downloadsTitle: "Descargas",
  downloadsDm: "Mensaje directo",
  downloadsRefresh: "Actualizar",
  downloadsEmpty: "Aún no hay archivos en este dispositivo.",
  downloadsPartial: "No se pudieron leer algunas conversaciones. Actualiza para reintentar.",
  downloadsSentByYou: "Enviado por ti",
  downloadsRemove: "Quitar",
  downloadsRemoveTitle: "¿Quitar de este dispositivo?",
  downloadsConfirm: "Los demás ya no podrán descargarlo de ti.",
  downloadsChanged: "Este archivo o tu sesión cambiaron. Actualiza y vuelve a intentarlo.",
  downloadsRemoved: "Archivo quitado de este dispositivo.",
  downloadsRemoveAll: "Quitar todos",
  downloadsRemoveAllTitle: "¿Quitar todos los archivos de este dispositivo?",
  downloadsRemoveAllConfirm: "Los archivos que enviaste se quedan. Los demás ya no podrán descargar el resto de ti.",
  downloadsRemovedAll: (removed: number, kept: number): string =>
    kept > 0 ? `Quitados: ${removed}; en uso se quedan: ${kept}.` : `Quitados: ${removed}.`,
  cacheTitle: "Caché",
  cacheEmpty: "No hay nada que borrar.",
  cacheClear: "Borrar caché",
  cacheConfirmTitle: "¿Borrar la caché?",
  cacheConfirm: (size: string): string =>
    `Se quitan ${size} de archivos de Space de otras personas de este dispositivo. Los archivos de mensajes directos y tus propias subidas se quedan.`,
  cacheCleared: (size: string, kept: number): string =>
    kept > 0 ? `Espacio liberado: ${size}; en uso se quedan: ${kept}.` : `Espacio liberado: ${size}.`,
  cacheKeptReasons: (reasons: { otherOwner: number; mirrored: number; failed: number }): string =>
    `Se conservan: ${[reasons.otherOwner > 0 ? `${reasons.otherOwner} retenidos por otro propietario` : "", reasons.mirrored > 0 ? `${reasons.mirrored} en un Space reflejado` : "", reasons.failed > 0 ? `${reasons.failed} no se pudieron quitar` : ""].filter((part) => part !== "").join(", ")}.`,
  downloadsError: (code: string) =>
    code === "download_held"
      ? "Este archivo está en uso ahora mismo. Inténtalo más tarde."
      : code === "download_sent_by_you"
        ? "Los archivos que enviaste se guardan en este dispositivo."
        : code === "download_changed"
          ? "Este archivo o tu sesión cambiaron. Actualiza y vuelve a intentarlo."
          : "La operación con el archivo no pudo terminar. Actualiza y vuelve a intentarlo.",
  accountBackupImport: "Importar copia de seguridad",
  accountBackupImporting: "Importando…",
  accountBackupImportConfirmTitle: "¿Importar un archivo de copia de seguridad?",
  accountBackupImportConfirm:
    "Combina amigos, Spaces, bloqueos y perfil. Los ajustes vienen de la copia de seguridad.",
  accountBackupImportConfirmLabel: "Elegir archivo",
  accountBackupImported: (contacts: number, spaces: number, blocks: number, waiting: number, failed: number) =>
    `Copia importada: amigos restaurados: ${contacts}; esperando amigos: ${waiting}; sin verificar: ${failed}; Spaces: ${spaces}; bloqueos: ${blocks}.`,
  accountBackupImportLeft: "Algunos elementos aparecen cuando tus amigos o dispositivos se sincronizan.",
  accountBackupImportOlder:
    "Esta copia es más antigua que tu copia más reciente, así que se conservaron tus ajustes.",
  accountBackupSettingsSkipped: "Algunos ajustes no se aplicaron. Configúralos de nuevo en Ajustes.",
  accountBackupImportRestart: "Reiniciar para aplicar",
  accountBackupImportFailed: (code: string) =>
    commandErrorMessage("en", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "Una importación de copia de seguridad está esperando a terminar.",
  accountBackupFinishImport: "Terminar importación",
  accountBackupDiscardSkipped: "Hay una copia de seguridad anterior con mensajes pendientes. Termina de importarla para conservarlos o descarta la copia guardada e importa el archivo nuevo.",
  accountBackupReplaceSkipped: "Descartar e importar el archivo nuevo",
  accountBackupPartialHistory: (entries: number, imported: number, refused: number) =>
    `El historial de mensajes está incompleto. Se revisaron ${entries} registros, se añadieron ${imported} y se omitieron ${refused}. Puedes volver a importarlo.`,
  accountBackupDiscardHistory: "Descartar la copia pendiente",
  accountBackupDiscardHistoryWarning: "Se eliminará la copia guardada con los mensajes que aún no se han importado. Los mensajes ya restaurados se conservarán.",
  accountBackupFriendsToggle: "Hacer copia de seguridad con amigos",
  accountBackupFriendsOffTitle: "¿Dejar de hacer copia de seguridad con amigos?",
  accountBackupFriendsOffDescription:
    "Al desactivar esta opción se dejan de compartir copias en este dispositivo. Al firmar una revocación se eliminan de este dispositivo la copia de ese amigo y los registros de verificación. No se puede confirmar la entrega ni el borrado de copias remotas.",
  accountBackupWarnings: {
    importUnavailable: "No se pudo leer la importación pendiente. Aún puedes cambiar los ajustes de las copias de seguridad.",
    more: "Mostrar más amigos",
    unsigned: "Algunas solicitudes de revocación aún necesitan tu firma.",
    unconfirmed: "Solicitudes firmadas. No se ha confirmado la entrega ni el borrado de las copias remotas.",
    partial: "Se guardó una copia parcial. Faltan algunos registros. Conserva tu copia anterior.",
    partialUnconfirmed: "Faltan algunos registros y no se pudo confirmar el guardado. Conserva tu copia anterior.",
  },
  accountBackupFriendsOffConfirm: "Desactivar",
  accountBackupBuddiesTitle: "Compañeros de copia de seguridad",
  accountBackupBuddiesDescription: "Los amigos de confianza guardan las copias cifradas de los demás.",
  accountBackupHeldTotal: (friends: number, size: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return `Guardas copias de seguridad de ${friends} ${rules.select(friends) === "one" ? "amigo" : "amigos"} (${size}).`;
  },
  accountBackupWaitingUnlock: "La clave de tu cuenta está bloqueada. Selecciona «Hacer copia ahora» e introduce la contraseña de la aplicación si se te pide.",
  accountBackupFinishPrompt: "Hay una copia de seguridad pendiente de terminar de importar.",
  accountBackupNoFriends: "Añade amigos para elegir amigos de confianza.",
  accountBackupBuddyVerified: (ago: string) => `Te protegen, verificado ${ago}`,
  accountBackupBuddyVerifiedNow: "Te protegen, verificado ahora mismo",
  accountBackupBuddyMutual: (name: string) => `${name} guardará tu copia de seguridad; aún sin comprobar`,
  accountBackupBuddyWaiting: (name: string) => `Esperando a que ${name} también confíe en ti`,
  accountBackupBuddyTrustsYou: (name: string) => `${name} te pidió ser amigos de confianza`,
  accountBackupBuddyHolding: (size: string) => `Guardas su copia de seguridad (${size})`,
  accountBackupBuddyFailed: (code: string) =>
    commandErrorMessage("en", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Hacer copia ahora",
  accountBackupBackingUp: "Haciendo copia…",
  accountBackupLast: (when: string) => `Última copia ${when}`,
  accountBackupNone: "Aún no hay copia de seguridad para tus amigos.",
  accountBackupJustNow: "ahora mismo",
  accountBackupUnverified: "Ningún amigo de confianza ha comprobado tu copia de seguridad en 14 días.",
  accountBackupTitle: "Copia de seguridad de la cuenta",
  accountBackupWarning: "No es una garantía. Para estar a salvo, exporta una copia o empareja otro dispositivo.",
  accountBackupPassword: "Contraseña de la app",
  accountBackupPasswordTitle: "Contraseña de la app",
  accountBackupPasswordReason: "Para proteger la copia de seguridad de tu cuenta.",
  accountBackupPasswordContinue: "Continuar",
  accountBackupRevealPassword: "Mostrar contraseña",
  accountBackupExport: "Exportar copia de seguridad",
  accountBackupSaving: "Exportando…",
  accountBackupSaved: (destination: string) => `Copia de seguridad de la cuenta guardada en ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) =>
    `Copia guardada en ${destination}, pero no se pudo confirmar el guardado.`,
  accountBackupFailed: (code: string) =>
    commandErrorMessage("en", code, "settings.accountBackupFailed"),

  routeTitle: "Ajustes",
  autoDownloadTitle: "Descargas automáticas",
  autoDownloadPhotos: "Fotos",
  autoDownloadEveryone: "De todos",
  autoDownloadTrusted: "Amigos y mis Spaces",
  autoDownloadWifi: "Solo con Wi-Fi",
  autoDownloadNever: "Nunca",
  autoDownloadOtherFiles: "Vídeos y archivos",
  autoDownloadOnTap: "Cuando toques",
  mobileDataStorage: "Datos y almacenamiento",
  changeSection: "Cambiar sección de ajustes",
  groupAccount: "Cuenta",
  groupExperience: "Experiencia",
  groupNetwork: "Red",
  groupSystem: "Sistema",
  sectionProfile: "Perfil",
  sectionAccounts: "Cuentas",
  sectionAppearance: "Apariencia",
  sectionLanguage: "Idioma",
  sectionChat: "Chat",
  sectionPrivacy: "Privacidad",
  sectionActivity: "Actividad",
  sectionContribution: "Compartir archivos",
  sectionStorage: "Almacenamiento",
  sectionNetwork: "Retransmisión",
  sectionDevices: "Dispositivos",
  sectionDiagnostics: "Diagnóstico",
  sectionAbout: "Acerca de",
  sectionHelp: "Ayuda",
  sectionWorkspaces: "Canvas",
  sectionVoice: "Voz y audio",
  sectionStickers: "Stickers",
  sectionBots: "Bots",
  chatTitle: "Chat",
  languageSectionTitle: "Idioma",
  languagePickerLabel: "Idioma de la app",
  languageSystem: (resolved: string): string => `Predeterminado del sistema (${resolved})`,
  languageNames: {
    en: "Inglés",
    tr: "Turco",
    de: "Alemán",
    es: "Español",
    fr: "Francés",
    "pt-BR": "Portugués (Brasil)",
  },
  languageNativeNames: {
    en: "English",
    tr: "Türkçe",
    de: "Deutsch",
    es: "Español",
    fr: "Français",
    "pt-BR": "Português (Brasil)",
  },
  profileTitle: "Perfil",

  profileAccountId: "El ID de tu cuenta",
  profileAccountIdCopy: "Copiar ID de cuenta",
  profileAccountIdCopied: "ID de cuenta copiado",
  profileAccountIdCopyFailed: "No se pudo copiar. Selecciona el ID y cópialo.",
  profileBanner: "Banner",
  profileSaved: "Perfil guardado en este dispositivo.",
  profileSavedOffline: "Se comparte cuando vuelvas a estar en línea.",
  profileRefreshPending: "Puede que tu perfil se haya guardado. Se muestra la última versión.",
  profileRefreshFailed: "Puede que tu perfil se haya guardado, pero no se pudo actualizar.",
  profileStale: "El perfil cambió mientras este borrador estaba abierto. Restablece el borrador antes de guardar.",
  resetDraft: "Restablecer borrador",
  /** The save bar of a section whose draft differs from what is saved. */
  unsavedChanges: "Cambios sin guardar",
  discardChanges: "Descartar",
  statusNotPresence: "Se muestra a tus amigos, no es tu estado en línea.",
  appearanceTitle: "Apariencia",
  renderingTitle: "Renderizado",
  material: "Material",
  materialGlass: "Cristal",
  materialTinted: "Tintado",
  materialSolid: "Sólido",

  motion: "Movimiento",
  motionSystem: "Sistema",
  motionFull: "Completo",
  motionReduced: "Reducido",
  portals: "Transiciones de portal",
  portalsFull: "Completas",
  portalsQuick: "Rápidas",
  portalsOff: "Desactivadas",
  playPreview: "Reproducir",
  portalPreviewLabel: "Vista previa del portal",
  ambientEffects: "Efectos ambientales",
  ambientOn: "Activados",
  ambientLow: "Bajos",
  ambientOff: "Desactivados",

  density: "Densidad",
  densityComfortable: "Cómoda",
  densityCompact: "Compacta",
  appIconMatch: "Igualar el icono de la app al aspecto",
  appIconMatchDescription: "El icono de la pantalla de inicio sigue el aspecto activo.",
  relayLabels: "Etiquetas de las pestañas",

  homePlace: "Lugar de inicio",

  keepChanges: "Mantener cambios",
  cancelPreview: "Cancelar vista previa",
  /** The bar that keeps a previewed look (THEME2). */
  previewBarLabel: "Vista previa",
  previewNote: "Estás previsualizando cambios. Mantenlos o se deshacen al salir.",
  resetAppearance: "Restablecer apariencia",
  resetAppearanceConfirmTitle: "¿Restablecer la apariencia?",
  resetAppearanceConfirmBody:
    "Esto devuelve todos los ajustes de apariencia de este dispositivo a sus valores predeterminados.",
  resetAppearanceConfirmAction: "Restablecer",
  appearanceSaveError: "No se pudo guardar la apariencia en este dispositivo.",
  privacyTitle: "Identidad y privacidad",
  receiptsTitle: "Confirmaciones",
  receiptsDescription: "Cómo saben tus contactos lo que has recibido y leído.",
  readReceipts: "Confirmaciones de lectura",
  readReceiptsDescription:
    "Muestra cuándo has leído mensajes. Si está desactivado, no envías ni ves confirmaciones de lectura.",
  receiptsLoadFailed: "No se pudo cargar este ajuste.",
  receiptsSaveFailed: "Ese cambio no se guardó. Inténtalo de nuevo.",

  contributionTitle: "Compartir archivos",
  contributionDescription: "Cuánto de los archivos de otras personas guarda y comparte este dispositivo.",
  contributionSaved: "Ajustes de uso compartido guardados.",
  contributionRefreshPending: "Puede que los ajustes se hayan guardado. Se muestran los últimos valores.",
  voiceTitle: "Voz y audio",

  voiceKeyboardTitle: "Teclado",
  aboutTitle: "Acerca de y diagnóstico",
  quitTitle: "Salir",
  quitHint: "Al cerrar la ventana, Yappers sigue abierto para recibir mensajes y llamadas.",
  quitAction: "Salir de Yappers",
  windowsStartupTitle: "Inicio",
  startWithWindows: "Iniciar con Windows",
  windowsStartupFailed: "No se pudo leer o cambiar el inicio con Windows. Inténtalo de nuevo.",
  schemaVersion: "Versión del formato de datos",
  supportedSchemaVersion: "Formato más reciente compatible",
  storeOpen: "Datos locales abiertos",
  contentDegraded: "El almacenamiento de archivos tiene problemas",
  coarseNetwork: "Red",
  fontsTitle: "Tipografías",
  fontLicensesTrigger: "Licencias de tipografías (OFL)",
  iconsTitle: "Iconos",
  /** `authors` is the artists' names joined into a list, `site` and `license` the library's. */
  iconsCredit: (authors: string, site: string, license: string) =>
    `Iconos de ${authors} de ${site} (${license})`,
  iconLicenseTrigger: "Licencia de iconos (CC BY 3.0)",
  emojiCreditTitle: "Emoji",
  emojiGraphicsCredit:
    "Ilustraciones Twemoji de Twitter y colaboradores, mantenidas por jdecked/twemoji, bajo Creative Commons Attribution 4.0 (CC BY 4.0). Fuente: github.com/jdecked/twemoji. Licencia: creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit:
    "Datos de emoji de Emojibase (MIT), con anotaciones Unicode CLDR bajo la licencia Unicode v3. Las ilustraciones y los datos se incluyen localmente.",
  emojiLicenseTrigger: "Fuentes y licencias de emoji",
  noiseCreditTitle: "Supresión de ruido",
  noiseCredit:
    "La supresión de ruido con IA usa RNNoise, de Jean-Marc Valin, Mozilla y la Xiph.Org Foundation, a través de la biblioteca nnnoiseless de Joe Neeman (BSD-3-Clause).",
  noiseLicenseTrigger: "Licencia de RNNoise",
  stickersCreditTitle: "Stickers",
  stickersCredit: (pack: string, author: string, license: string) => `${pack}: de ${author}, ${license}`,
  soundsCreditTitle: "Sonidos de la interfaz",
  soundsCredit:
    "Los sonidos de la interfaz se sintetizan con una copia adaptada de Cuelume, de Daniel Belyi, un conjunto seleccionado de sonidos de interacción de Web Audio (MIT).",
  soundsLicenseTrigger: "Licencia de sonidos (MIT)",
  yes: "Sí",
  no: "No",
  sharingTitle: "Uso compartido",
  usageTitle: "Uso",
  storageTitle: "Almacenamiento",
  storageFile: "Guardar archivo",
  storageLastCleanup: "Última limpieza",
  storageResultNever: "Aún sin ejecutar",
  storageResultStarted: "Interrumpida la última vez",
  storageResultCompacted: (when: string): string => `Compactado ${when}`,
  storageResultTooLarge: "Demasiado grande para la limpieza automática",
  storageResultNotWorth: "No hace falta limpiar",
  storageFreeUp: "Liberar espacio",
  storageFreeUpDetail: "Recupera espacio sin usar cuando Yappers arranca.",
  storageCompactionQueued: "La limpieza se ejecutará la próxima vez que arranque Yappers.",
  storageRequested: "Solicitado",
  storageRestartNow: "Reiniciar ahora",
  storageRestartFailed: "Yappers no pudo reiniciarse. Reinícialo tú.",
  oldDataTitle: "Datos antiguos",
  oldDataDescription:
    "Las carpetas que Yappers apartó se quedan hasta que las borres. Borrar una destruye sus claves primero.",
  oldDataKept: (date: string): string => `Guardada aparte ${date}`,
  oldDataDatabase: "base de datos",
  oldDataVault: "claves",
  oldDataContains: (parts: readonly string[]): string => `Contiene ${parts.join(" y ")}`,
  oldDataContainsNone: "No contiene base de datos ni claves",
  oldDataFound: "Datos antiguos encontrados",
  oldDataRecovered: "Recuperados",
  oldDataRecover: "Recuperar",
  oldDataDelete: "Borrar",
  oldDataDeleteTitle: (name: string): string => `¿Borrar ${name}?`,
  oldDataDeleteDescription:
    "Esto borra permanentemente la carpeta de datos antiguos. Sus claves se destruyen primero y no se puede deshacer.",
  oldDataDeletePrompt: (name: string): string => `Escribe ${name} para borrarla.`,
  oldDataDeleteConfirm: "Borrar datos antiguos",
  oldDataDeleteFailed: (code: string): string =>
    commandErrorMessage("en", code, "settings.oldDataDeleteFailed"),
  oldDataDeleted: "Datos antiguos borrados.",
  oldDataReminder:
    "Tus datos antiguos siguen guardados aparte. Bórralos cuando ya no los necesites.",
  oldDataLoadFailed: "No se pudieron leer las carpetas de datos antiguos.",
  reshare: "Volver a compartir",
  pause: "Pausar",
  pauseDetail: "Deja de servir copias hasta que reanudes, incluidas las transferencias en curso",
  resources: "Recursos",
  cacheCustom: "Tamaño personalizado",
  cacheUnit: "Unidad de tamaño",
  cacheSize: "Tamaño de la caché",
  /** `used` is the formatted size the copies take now. */
  cacheSizeDetail: (used: string): string =>
    `Archivos de Space de otras personas que abriste; se quitan primero los menos usados. Los archivos de chat se guardan aparte. ${used} usados.`,
  cacheSizeNone: "Ninguno",
  cacheSizeUnlimited: "Ilimitado",
  contentLimit: "Límite de contenido",
  contentLimitDetail: "Cuántas copias guardar. 0: no guardar ninguna.",
  concurrentTransfers: "Transferencias simultáneas",
  concurrentTransfersDetail: "Copias servidas a la vez. 0: no servir nunca copias.",
  uploadRate: "Velocidad de subida",
  uploadRateDetail: "Velocidad de subida para copias. 0: no subir nunca copias.",
  /** The native custody preview supplies the estimated release count and bytes. */
  releaseCopiesTitle: "¿Soltar algunas copias?",
  contributionStale: "Estos ajustes cambiaron. Revisa los valores actualizados y vuelve a guardar.",
  releaseCopiesEstimate: (count: number, bytes: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? `Se quitará una copia (${bytes}). Tus subidas y los archivos de chat recibidos se quedan; volver a descargarla requiere que alguien esté en línea.`
      : `Se quitarán unas ${count} copias (${bytes}). Tus subidas y los archivos de chat recibidos se quedan; volver a descargarlos requiere que alguien esté en línea.`;
  },
  releaseCopiesConfirm: "Guardar y soltar",
  releaseCopiesChanged: "Estos ajustes cambiaron mientras decidías.",
  conditions: "Condiciones",
  network: "Red",
  battery: "Batería",
  content: "Copias",
  /** `used` and `limit` are formatted amounts of one kind (bytes or a count). */
  usageOfLimit: (used: string, limit: string): string => `${used} de ${limit}`,
  ownUsage: "Tus archivos",
  /** `size` is a formatted byte size. */
  receivedUsage: "Recibidos en chats",
  ownUsageValue: (size: string, count: number): string => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? `${size} en 1 archivo` : `${size} en ${count} archivos`;
  },
  networkRequireAllowed: "Solo en una red sin límite de datos",
  networkAllowUnknown: "Pausar en una red con límite de datos",
  networkAllowConstrained: "También en una red con límite de datos",
  batteryRequireAllowed: "Solo con corriente",
  batteryAllowUnknown: "Pausar con batería",
  batteryAllowConstrained: "También con batería",
  networkSignal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Ahora: sin límite de datos";
      case "constrained":
        return "Ahora: con límite de datos";
      case "unknown":
        return "Ahora: desconocido en este dispositivo";
    }
  },
  batterySignal: (signal: ContentResourceSettings["batterySignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Ahora: con corriente";
      case "constrained":
        return "Ahora: con batería";
      case "unknown":
        return "Ahora: desconocido en este dispositivo";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "Activado: se sirven copias a los miembros que las pidan";
      case "disabled":
        return "Desactivado: solo se sirven tus propias subidas";
      case "paused":
        return "En pausa: solo se sirven tus propias subidas";
      case "bandwidth_limit":
        return "Detenido: la velocidad de subida es 0";
      case "network_constrained":
        return "Esperando: esta red tiene límite de datos";
      case "battery_constrained":
        return "Esperando: este dispositivo usa batería";
      case "serve_concurrency_limit":
        return "Detenido: las transferencias simultáneas son 0";
    }
  },
  storageScreenTitle: "Almacenamiento",
  storageScreenDescription: "Lo que guarda este dispositivo y lo que se puede volver a descargar.",
  storageUsageTitle: "Uso",
  storageUsageDescription: (total: string): string => `${total} en este dispositivo.`,
  storageCacheDisabled: "Caché automática desactivada",
  storageNoLimit: "Sin límite automático",
  storageOfLimit: (limit: string): string => `de ${limit} de límite automático`,
  storageByChat: "Uso por chat",
  storagePartial: "Algunos chats no se pudieron leer; estas cifras son un mínimo.",
  storageKinds: {
    attachments: "Archivos",
    stickers: "Pegatinas",
    avatars_covers: "Avatares y portadas",
    yapp_state: "Estado de Yapp",
    caches: "Cachés",
  },
  storageAllChats: "Todos los chats",
  storageAllKinds: "Todos los tipos",
  storageFilterKind: "Tipo de archivo",
  storageFilterChat: "Chat",
  storageSort: "Ordenar",
  storageSortDate: "Más recientes",
  storageSortSize: "Más grandes",
  storageSortName: "Nombre",
  storageSelectAll: "Seleccionar todos los archivos listados",
  storageSelectFile: (name: string): string => `Seleccionar ${name}`,
  storageDelete: "Eliminar copias locales",
  storageDeleteSelected: (count: number): string => `Eliminar ${count}`,
  storageDeleteTitle: "¿Eliminar las copias locales?",
  storageDeleteConfirm: (count: number, size: string): string =>
    `${count} archivos (${size}) salen de este dispositivo. Los chats conservan sus mensajes y los archivos se pueden volver a descargar.`,
  storageDeleteLastCopy: (count: number, size: string): string =>
    `${count} archivos (${size}) incluyen una subida tuya o un archivo de mensaje directo que la otra persona aún puede necesitar. Estas últimas copias no se pueden recuperar desde este dispositivo.`,
  storageDeleted: (count: number): string => `Se eliminaron ${count} archivos locales.`,
  storageDeleteResult: (removed: number, failed: number): string =>
    `${removed} eliminados; ${failed} se quedaron.`,
  storageChanged: "La lista de almacenamiento cambió. Revísala e inténtalo de nuevo.",
  storageEmpty: "Ningún archivo coincide con estos filtros.",
  storageOwnUpload: "Tu subida",
  storageLastCopy: "Última copia",
  storageUnshared: "No compartido",
  storageStopSharing: "Dejar de compartir",
  storageResumeSharing: "Compartir de nuevo",
  storageFilesTitle: "Archivos",
  storageFilesDescription: (count: number): string =>
    `${count} archivos descargados que este dispositivo puede eliminar o dejar de compartir.`,
  storageYappsTitle: "Yapps",
  storageYappsDescription:
    "Datos de Yapp que guarda este dispositivo. Borrarlos aquí nunca borra el mensaje, y los demás miembros conservan sus copias.",
  storageYappsEmpty: "Ningún Yapp guarda datos en este dispositivo.",
  storageYappWhere: {
    dm: (chat: string): string => `Mensaje directo con ${chat}`,
    channel: (chat: string): string => chat,
    room: (chat: string): string => `Sala de app ${chat}`,
  },
  storageYappOpened: (date: string): string => `Abierto por última vez el ${date}`,
  storageYappNeverOpened: "No abierto en este dispositivo",
  storageYappSize: (size: string): string => `Unos ${size}`,
  storageYappParts: (state: string, storage: string, app: string): string =>
    `estado compartido ${state}, almacenamiento local ${storage}, app ${app}`,
  storageYappHosted: "Lo alojas tú",
  storageYappKept: {
    dm: "El estado compartido forma parte de tu historial. Para quitar el Yapp y sus datos de este dispositivo, abre Información de la app y elige «Quitar de este chat».",
    channel: "Tú alojas este Yapp. Para dejar de alojarlo y eliminar su estado compartido, borra el mensaje del Yapp en el canal.",
    room: "La sala necesita este estado compartido. Para que todos empiecen de cero, pide a quien administra la sala que reemplace la aplicación.",
  },
  storageYappDelete: "Borrar datos",
  storageYappDeleteLabel: (name: string): string => `Borrar los datos de ${name}`,
  storageYappDeleteTitle: (name: string): string => `¿Borrar los datos de ${name}?`,
  storageYappDeleteConfirm: (size: string): string =>
    `Unos ${size} salen de este dispositivo: el almacenamiento local del Yapp y su copia del estado compartido. El mensaje se queda en el chat y los demás miembros conservan sus copias. Cuando vuelvas a abrir el Yapp, el estado compartido vuelve de ellos.`,
  storageYappDeleteKeptConfirm: (size: string, hosted: boolean): string =>
    `Unos ${size} del almacenamiento local de este Yapp salen de este dispositivo. ${hosted ? "Como alojas este Yapp," : "En este chat,"} su estado compartido se queda aquí. El mensaje se queda y los demás miembros conservan sus copias.`,
  storageYappDeleteAll: "Borrar todos los datos de Yapp",
  storageYappDeleteAllTitle: "¿Borrar todos los datos de Yapp de este dispositivo?",
  storageYappDeleteAllConfirm: (count: number, size: string): string =>
    `${count === 1 ? "1 Yapp" : `${count} Yapps`}, unos ${size}. Los mensajes y el estado compartido protegido se conservan. Los datos locales de este dispositivo se borran para siempre.`,
  storageYappDeleted: (size: string): string => `Datos de Yapp borrados, ${size} liberados.`,
  storageYappDeleteResult: (cleared: number, failed: number): string =>
    `Borrados ${cleared}; ${failed} se quedaron.`,
  storageYappAutoTitle: "Limpieza automática",
  storageYappAuto:
    "Los datos locales de un Yapp se borran cuando se borra su mensaje. Tras 30 días sin abrirlo aquí, solo se limpia el estado compartido que este dispositivo puede recuperar del chat; el almacenamiento propio del Yapp se queda hasta que lo borres. Los Yapps que alojas se conservan.",
  storageYappAutoPending: "La primera revisión se hace poco después de abrir la app.",
  storageYappAutoNone: (date: string): string => `Nada que limpiar. Última revisión: ${date}.`,
  storageYappAutoFreed: (size: string, count: number, date: string): string =>
    `${size} liberados de ${count} Yapps desde que se abrió la app. Última revisión: ${date}.`,
  storageLimitTitle: "Límite automático de caché",
  storageLimitDescription:
    "Al llegar al límite se eliminan primero los archivos más antiguos de otras personas. Tus subidas y archivos de MD se quedan, y un archivo que abras se descarga de nuevo.",
  storageLimit: "Límite de caché",
  storageLimitSaved: "Límite de almacenamiento guardado.",
  storagePruneTitle: "Liberar espacio",
  storagePruneDescription: "Elimina copias locales antiguas, las más antiguas primero. Las últimas copias se quedan.",
  storagePrune: "Eliminar copias antiguas",
  storagePruneAges: {
    2592000000: {
      label: "Más de 30 días",
      confirm: "¿Eliminar las copias locales de más de 30 días en el chat y tipo elegidos? Los mensajes y archivos de los chats se quedan.",
    },
    7776000000: {
      label: "Más de 90 días",
      confirm: "¿Eliminar las copias locales de más de 90 días en el chat y tipo elegidos? Los mensajes y archivos de los chats se quedan.",
    },
    31536000000: {
      label: "Más de un año",
      confirm: "¿Eliminar las copias locales de más de un año en el chat y tipo elegidos? Los mensajes y archivos de los chats se quedan.",
    },
  },
  storagePruned: (removed: number, size: string, failed: number): string =>
    `Se eliminaron ${removed} archivos (${size})${failed > 0 ? `; ${failed} se quedaron` : ""}.`,
  storagePruneTarget: "Reducir a",
  storagePruneToSize: "Reducir",
  storagePruneTargetDescription: (size: string): string =>
    `Copias que se pueden eliminar en el chat y tipo elegidos: ${size}. Al reducir se eliminan primero las más antiguas hasta que quepan.`,
  storagePruneTargetConfirm: (size: string): string =>
    `¿Eliminar las copias locales más antiguas en el chat y tipo elegidos hasta que queden como máximo ${size}? Las últimas copias y los mensajes y archivos de los chats se quedan.`,
  error: (code: string): string => commandErrorMessage("en", code, "settings.error"),
} as const;
