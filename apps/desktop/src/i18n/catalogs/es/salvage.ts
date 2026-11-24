// The recovery flow and Settings > Storage's old data (design: data-recovery-mode.md). The
// backend's category labels are English data, never shown; these keys word them. A category's
// note code picks its line here; no host text is shown.
export const salvageMessages = {
  offerTitle: "Recupera tus datos antiguos",
  offerStep: "Tus datos antiguos se guardan aparte. No se borró nada.",
  offerDetail:
    "La recuperación lee la carpeta antigua sin cambiarla. La carpeta se queda hasta que la borres en Ajustes > Almacenamiento.",
  recover: "Recuperar datos",
  notNow: "Ahora no",
  scanTitle: "Leyendo tus datos antiguos",
  scanning: "Leyendo tus datos antiguos…",
  scanningDetail: "La carpeta antigua solo se lee. Esto puede tardar un momento.",
  foundTitle: "Lo que encontramos",
  foundResult: "Elige qué recuperar.",
  importingTitle: "Recuperando tus datos",
  importingStep: (done: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(Number(done)) === "one" ? "1 categoría terminada." : `${done} categorías terminadas.`;
  },
  importingHint: "Puedes seguir usando Yappers mientras esto se ejecuta.",
  importSelected: "Recuperar lo seleccionado",
  requiredLabel: "Obligatorio",
  stateAvailable: "Disponible",
  stateRecovered: "Recuperado",
  stateNotImported: "Sin recuperar",
  stateFailed: "No se pudo recuperar",
  stateAnotherVersion: "Escrito por otra versión, no se puede leer",
  stateUnreadable: "No se pudo leer",
  stateNotFound: "No se encontró en los datos antiguos",
  noteAccountAlreadyRestored: "Ya está en este dispositivo",
  noteDatabaseUnreadable: "No se pudo leer la base de datos antigua",
  noteFileIndexUnreadable: "No se pudo leer la lista de archivos antigua",
  noteFileStoreMissing: "Faltan los archivos antiguos",
  noteReissuedAfterDeviceChange: "Reemitido automáticamente",
  stateNeedsAccountKey: "Necesita la clave de la cuenta",
  stateNeedsOldDeviceKey: "Necesita la clave del dispositivo antiguo",
  stateAfterAccountRestored: "Cuando se restaure la cuenta",
  stateRead: (count: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(Number(count)) === "one" ? "1 leído" : `${count} leídos`;
  },
  stateDamaged: (count: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(Number(count)) === "one"
      ? "1 fila dañada se omitirá"
      : `${count} filas dañadas se omitirán`;
  },
  stateSkipped: (count: string) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(Number(count)) === "one" ? "1 omitido" : `${count} omitidos`;
  },
  categoryKeys: "Claves de cuenta y dispositivo",
  categoryProfile: "Perfil",
  categoryFriends: "Amigos",
  categoryBlocks: "Personas bloqueadas e ignoradas",
  categorySpaces: "Spaces",
  categoryDmHistory: "Historial de mensajes directos",
  categoryBackupBuddies: "Compañeros de copia de seguridad",
  categoryHeldCopies: "Copias de seguridad que guardas para amigos",
  categorySettings: "Ajustes",
  categorySentFiles: "Archivos que enviaste",
  passwordLabel: "Contraseña antigua de la app",
  passwordDescription: "La contraseña que protegía los datos antiguos en este dispositivo.",
  rootMissingTitle: "La clave de la cuenta no está en este dispositivo",
  rootMissingDetail:
    "Este dispositivo tiene su propia clave, pero la clave de la cuenta nunca se guardó aquí. Restaura la cuenta con tus palabras de recuperación o empareja otro dispositivo.",
  rootMissingLocal: "Hasta entonces, solo se pueden recuperar los ajustes.",
  rootMissingAccount: "Aún se pueden recuperar mensajes, archivos y ajustes.",
  skip: "Omitir",
  skipTitle: "¿Dejar de recuperar?",
  skipDetail:
    "Tus datos antiguos se quedan en su carpeta. Puedes recuperarlos más tarde desde Ajustes > Almacenamiento.",
  skipConfirm: "Dejar de recuperar",
  keepRecovering: "Seguir recuperando",
  doneTitle: "Recuperación terminada",
  doneLead: "Tus datos antiguos se guardan en una carpeta aparte hasta que la borres.",
  openSettings: "Abrir Ajustes > Almacenamiento",
  summary: (read: string, damaged: string, skipped: string): string => {
    const rules = new Intl.PluralRules("es-ES");
    const parts = [rules.select(Number(read)) === "one" ? "1 elemento recuperado." : `${read} elementos recuperados.`];
    if (damaged !== "0") {
      parts.push(rules.select(Number(damaged)) === "one" ? "1 fila dañada omitida." : `${damaged} filas dañadas omitidas.`);
    }
    if (skipped !== "0") {
      parts.push(rules.select(Number(skipped)) === "one" ? "1 elemento omitido." : `${skipped} elementos omitidos.`);
    }
    return parts.join(" ");
  },
  failedTitle: "La recuperación se detuvo",
  retryRemaining: "Reintentar",
  stoppedTitle: "La recuperación se detuvo",
  stoppedLead:
    "Tus datos antiguos siguen guardados aparte. Puedes recuperarlos más tarde desde Ajustes > Almacenamiento.",
  unavailableTitle: "No se encontraron datos antiguos",
  unavailableLead: "No hay ninguna carpeta de datos antiguos que recuperar en este dispositivo.",
  failureGeneric: "La recuperación no pudo terminar. Inténtalo de nuevo.",
} as const;
