import { commandErrorMessage } from "../../commandErrors";
// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  showWords: "Mostrar palabras de recuperación",
  showWordsWarning: "Cualquiera que vea estas palabras puede quedarse con tu cuenta. Asegúrate de que nadie esté mirando y no hagas una captura de pantalla.",
  showWordsDone: "Listo",
  showWordsWrongPassword: "Contraseña incorrecta. Inténtalo de nuevo.",
  showWordsWait: "Espera un momento antes de volver a probar tu contraseña.",
  showWordsUnavailable: "Las palabras de recuperación están en tus dispositivos de administración.",
  showWordsFailed: "No se pudieron mostrar las palabras de recuperación. Inténtalo de nuevo.",
  startupSchemaTitle: "Versión de datos no compatible",
  startupStoreTitle: "No se pudieron leer los datos locales",
  startupBackendTitle: "Yappers no responde",
  // A start whose local data did not open (R-DESK-3): a title and a line per failure code.
  startupIoTitle: "No se puede acceder a la carpeta de datos",
  startupIoDetail:
    "Comprueba que ningún programa, como un antivirus, bloquee la carpeta.",
  startupBusyTitle: "Otro programa está usando tus datos",
  startupBusyDetail:
    "Cierra el programa que tiene abierta la carpeta de datos de Yappers y vuelve a intentarlo. No se cambió nada.",
  startupDiskFullTitle: "El disco está lleno",
  startupDiskFullDetail: "Libera espacio y vuelve a intentarlo. No se cambió nada.",
  startupCorruptTitle: "Tus datos locales están dañados",
  startupCorruptDetail: "Inténtalo de nuevo. Si sigue fallando, recupera tus datos.",
  startupPairingTitle: "No se pudo reanudar el emparejamiento",
  startupPairingDetail:
    "No se pudo leer un emparejamiento de dispositivo sin terminar. Inténtalo de nuevo o guarda los registros.",
  startupOpenTitle: "No se pudieron abrir tus datos",
  startupOpenDetail: "Inténtalo de nuevo. Si sigue fallando, recupera tus datos.",
  startupKeystoreTitle: "Desbloquea tu llavero",
  startupKeystoreDetail:
    "Yappers no puede leer la clave de tu dispositivo porque el llavero del sistema lo rechazó o no está disponible. Desbloquéalo (o termina la configuración del almacén de claves de Android) y vuelve a intentarlo.",
  startupKeystorePersistentTitle: "Tu llavero sigue rechazándolo",
  startupKeystorePersistentDetail:
    "El llavero lo rechazó varias veces, así que Yappers no puede leer la clave de tu dispositivo. Desbloquéalo y vuelve a intentarlo. Empezar de cero conserva tus datos antiguos aparte.",
  startupNewerAppTitle: "Actualiza Yappers primero",
  startupNewerAppDetail: "Una versión más nueva de Yappers escribió estos datos. Actualiza la app para abrirlos.",
  startupWipeTitle: "Termina primero la limpieza",
  startupWipeDetail: "No se abre nada hasta que termine el borrado pendiente. Reintenta para continuar.",
  startupFreshUnavailableTitle: "Empezar de cero no está disponible",
  startupFreshUnavailableDetail:
    "Este fallo no se puede apartar desde esta pantalla. Reintenta o actualiza Yappers.",
  startupFreshFailedTitle: "Tus datos no se movieron",
  startupFreshFailedDetail:
    "No se pudo apartar la carpeta de datos, así que no cambió nada. Cierra otras apps que la usen y reintenta.",
  recoverData: "Recuperar datos",
  recoverDataDetail:
    "Apartaremos los datos dañados, empezaremos limpio y recuperaremos lo que se pueda leer. No se borra nada.",
  recoverNewerConfirmTitle: "¿Recuperar datos de una versión más nueva?",
  recoverNewerConfirmDetail:
    "Una versión más nueva de Yappers escribió estos datos. Recuperar los aparta; no se borra nada. Esta versión solo recupera lo que puede leer. Actualizar la app es la mejor opción.",
  recoverNewerConfirm: "Apartar y recuperar",
  recoverDataFailed: (code: string): string =>
    commandErrorMessage("en", code, "recovery.recoverDataFailed"),
  exportData: "Exportar mis datos",
  exportDataHint: "Tu disco puede estar fallando. Copia primero tus datos a otra unidad o a una memoria USB y vuelve a intentarlo.",
  exportDataDone: (destination: string) => `Copiado en ${destination}.`,
  exportDataPartial: (destination: string, failed: number) => `Copiado en ${destination}. ${failed} archivos no se pudieron leer y se omitieron.`,
  exportDataFailed: (code: string): string =>
    commandErrorMessage("es", code, "recovery.exportDataFailed"),
  freshStart: "Empezar de cero",
  freshStartTitle: "¿Apartar tus datos?",
  freshStartDetail:
    "Tus datos antiguos se guardan aparte y Yappers se reinicia vacío.",
  freshStartConfirm: "Mover y reiniciar",
  freshStartWarningContinue: "Continuar",
  freshStartNewerWarningTitle: "¿Empezar de cero igualmente?",
  freshStartNewerWarningDetail:
    "Actualiza Yappers primero si puedes. Empezar de cero aparta estos datos; no se borra nada.",
  freshStartKeystoreWarningTitle: "¿Empezar de cero sin tu llavero?",
  freshStartKeystoreWarningDetail:
    "El llavero lo rechazó varias veces. Empezar de cero conserva tus datos antiguos aparte.",
  freshStartWord: "empezar de cero",
  freshStartTypePrompt: (word: string) => `Escribe ${word} para continuar.`,
  freshStartFailed: (code: string): string => commandErrorMessage("en", code, "recovery.freshStartFailed"),
  accountRequired: "Este dispositivo necesita recuperación",
  accountDetail: "Tu cuenta no se puede usar en este dispositivo ahora mismo.",
  normalActionsBlocked:
    "Los mensajes, Spaces y dispositivos no están disponibles hasta entonces.",
  refresh: "Actualizar",
  refreshFailed: "No se pudo actualizar el estado de la cuenta.",
  restoreAddBackup: "Añadir archivo de copia de seguridad",
  restoreBackupAdded: "Copia añadida. Vuelve con tu cuenta; no tienes que hacer nada más.",
  restoreBackupFailed: (code: string) => commandErrorMessage("en", code, "recovery.restoreBackupFailed"),
  restoreBackupNewestDefault: "Se usa la copia más reciente. Los archivos más antiguos necesitan tu permiso.",
  restoreBackupNewestKept: "Se conservó la copia verificada más reciente para esta restauración.",
  restoreBackupOlderTitle: "¿Usar este archivo de copia de seguridad más antiguo?",
  restoreBackupOlderDetail: "Existe una copia más reciente. Puede que a esta le falten cambios recientes.",
  restoreBackupUseOlder: "Usar el archivo antiguo",
  restoreBackupKeepNewest: "Mantener la copia más reciente",
  restoreBackupDateUnknown: "fecha no disponible",
  restoreBackupFileDetail: (name: string, date: string) => `${name} (archivo modificado el ${date})`,
  restoreBackupWarning: "No es una garantía. Para estar a salvo, exporta una copia o empareja otro dispositivo.",
  restoreTitle: "Recuperando tu cuenta",
  restorePhasePending: "Buscando tus dispositivos",
  restorePhaseFetching: "Recuperando tus mensajes y Spaces",
  restorePhaseAuthorizing: "Autorizando este dispositivo",
  restorePhaseActivating: "Terminando tu cuenta",
  restoreStartingEmpty: "Iniciando tu cuenta vacía",
  restoreWaitingForFriend: "Esperando tu cuenta y luego preguntando a tu amigo",
  restoreIncomplete: "Restauración incompleta",
  restoreRetrying: "Reintentando automáticamente.",
  restorePaused: "La restauración está en pausa.",
  // Dropping a restore that installed nothing: wrong words, or history nobody answered.
  startOver: "Empezar de nuevo",
  startOverHint: "Si crees que las palabras de recuperación pueden ser incorrectas, empieza de nuevo e introdúcelas otra vez.",
  startOverTitle: "¿Empezar la restauración de nuevo?",
  startOverDetail:
    "Este dispositivo olvida las palabras de recuperación que introdujiste. Nada cambia en tu cuenta.",
  startOverFailed: (code: string): string => commandErrorMessage("en", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Algunos datos aún están en camino. Reintentando.",
  mailboxRecoveryIncomplete: "Algunos datos aún están en camino",
  restoreReason: (reason: string | null): string => commandErrorMessage("en", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
  // The recovery words' Copy and Save (test round 1, J).
  wordsCopy: "Copiar",
  wordsCopyLabel: "Copiar las palabras de recuperación",
  wordsCopied: "Copiado",
  wordsSave: "Guardar",
  wordsSaveLabel: "Guardar las palabras de recuperación en un archivo",
  wordsCopiedNote:
    "Copiado. Se borrará del portapapeles en 60 segundos; el historial del portapapeles puede conservarlo.",
  wordsCopyFailed: "No se pudieron copiar las palabras. Selecciónalas y cópialas tú.",
  wordsSaved: (destination: string) => `Guardado en ${destination}. Mantén el archivo sin conexión.`,
  wordsSaveFailed: (code: string): string => commandErrorMessage("en", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Palabras de recuperación de Yappers. Mantén este archivo a salvo y nunca lo compartas: cualquiera que tenga estas palabras puede quedarse con tu cuenta.",
} as const;
