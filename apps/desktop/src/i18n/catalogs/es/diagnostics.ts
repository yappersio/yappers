import { commandErrorMessage } from "../../commandErrors";
// Catalog for Settings > About's diagnostics (X1): the build, the network and the
// sync state as Hub can read them, and Copy diagnostics. The copied report
// itself is English in every interface language (features/settings/
// diagnosticsModel.ts): it is for whoever reads a bug report.

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";

export const diagnosticsMessages = {
  title: "Diagnóstico",
  description:
    "Para informes de errores. No incluye claves ni texto de mensajes.",
  loading: "Leyendo el diagnóstico…",
  refresh: "Actualizar diagnóstico",
  reportLabel: "Informe",
  reportHint: "Todo lo de abajo como texto plano, para pegarlo en un informe de errores.",
  copy: "Copiar diagnóstico",
  copied: "Diagnóstico copiado",
  copyFailed: "No se pudo copiar el diagnóstico.",
  logsLabel: "Registros",
  logsHint:
    "Registros recientes en un archivo que elijas. Se omiten secretos y mensajes.",
  saveLogs: "Guardar registros",
  /** Phones: the same logs go out through the system share sheet (#58). */
  shareLogs: "Compartir registros",
  shareLogsHint:
    "Registros recientes mediante el menú de compartir. Se omiten secretos y mensajes.",
  logsSaved: (destination: string) => `Registros guardados en ${destination}`,
  saveLogsFailed: (code: string): string => commandErrorMessage("en", code, "diagnostics.saveLogsFailed"),
  unavailableLabel: "No se pudo leer",
  buildTitle: "Esta compilación",
  version: "Versión",
  build: "Compilación",
  buildValue: (commit: string, profile: string, dirty: boolean) =>
    `${commit} · ${profile}${dirty ? " · cambios locales" : ""}`,
  frontend: "Interfaz",
  networkTitle: "Red",
  relays: "Retransmisión",
  relaysDefault: "Retransmisión predeterminada",
  relaysCustom: "Tu propia retransmisión",
  homeRelay: "Retransmisión principal",
  homeRelayNone: "No indicada",
  relayConnection: "Conexión de retransmisión",
  connection: (state: RelayConnection): string => {
    switch (state) {
      case "connected":
        return "Conectado";
      case "connecting":
        return "Conectando";
      case "fell_back":
        return "Tu retransmisión no responde; se usan las predeterminadas";
      case "off":
        return "Desactivada mientras la red no está activa";
      case "not_reported":
        return "No indicada";
    }
  },
  livePaths: "Rutas activas",
  paths: (direct: number, relayed: number, unknown: number) =>
    `Directas: ${direct} · por retransmisión: ${relayed}${unknown > 0 ? ` · desconocidas: ${unknown}` : ""}`,
  pathsNote: (spaces: number, unread: number) => {
    const rules = new Intl.PluralRules("es-ES");
    const spaceCount = rules.select(spaces) === "one" ? "1 Space" : `${spaces} Spaces`;
    return `Contado por Space y persona, en ${spaceCount}` +
      `${unread > 0 ? `; no se pudieron leer ${unread}` : ""}.`;
  },
  unresolvedRoutes: "Rutas sin dirección",
  networkProblem: "Problema de red",
  attachmentTransfersTitle: "Transferencias de archivos",
  attachmentTransferBytes: "Bytes",
  attachmentTransferTime: "Tiempo",
  attachmentTransferRanges: "Rangos",
  attachmentTransferHolders: "Fuentes",
  attachmentTransferTransport: "Transporte",
  attachmentTransferRetries: "Reintentos",
  attachmentTransferStalls: "Pausas",
  attachmentTransferRtt: "RTT mín.",
  attachmentTransferMs: (value: string) => `${value} ms`,
  attachmentTransferNone: "–",
  attachmentTransport: {
    direct: "Directa",
    relay: "Retransmisión",
    mixed: "Mixta",
    unknown: "Desconocido",
  },
  syncTitle: "Sincronización",
  syncNever: "Aún no se ha ejecutado",
  syncLast: "Última sincronización de la cuenta",
  syncTrigger: (trigger: string): string => {
    switch (trigger) {
      case "startup":
        return "Al arrancar";
      case "account_mutation":
        return "Tras un cambio de cuenta";
      case "interval":
        return "Según lo programado";
      case "route_upsert":
        return "Tras un cambio de ruta";
      case "recovery_coalesced":
        return "Tras recuperar";
      case "sibling_ahead":
        return "Cuando otro dispositivo tenía novedades";
      default:
        return "Otro cambio";
    }
  },
  syncRoutes: "Dispositivos alcanzados",
  syncRoutesValue: (considered: number, succeeded: number, deferred: number, failed: number) =>
    `${succeeded} de ${considered} correctos, ${deferred} aplazados, ${failed} fallidos`,
  syncDocuments: "Documentos procesados",
  syncFailures: "Fallos",
  syncFailuresNone: "Ninguno",
  syncLastFailure: "Último fallo de sincronización de dispositivo",
  syncSkippedContacts: "Contactos omitidos",
  syncLastGovernanceFailure: "Último fallo de sincronización de ajustes del Space",
  // The app's health (R-STORE-8): the diagnostics group and the shell's notice.
  healthTitle: "Estado",
  healthData: "Datos locales",
  healthDataValue: (damaged: number, repaired: number, checking: boolean): string => {
    const running = checking ? "; comprobaciones en curso" : "";
    if (damaged === 0 && repaired === 0) return `No se encontraron problemas${running}`;
    return `Dañados: ${damaged}; reparados: ${repaired}${running}`;
  },
  healthStorage: "Almacenamiento",
  healthStorageFull: "Lleno",
  healthStorageOk: "Dentro de su límite",
  healthStopped: "Servicios detenidos",
  healthStoppedNone: "Ninguno",
  unavailableValue: "Prueba a actualizar",
  networkFailed: "Conexión fallida",
  syncFailed: "Sincronización fallida",
  serviceUnknown: "Servicio en segundo plano",
  services: {
    content_provider_lifecycle: "Disponibilidad de archivos",
    protocol_server: "Conexiones",
    mailbox_poll: "Comprobación de mensajes",
    account_restore_service: "Recuperación de cuenta",
    account_recovery_discovery: "Búsqueda de recuperación",
    scoped_room_sessions: "Conexiones de Space",
    profile_publication: "Actualizaciones de perfil",
    profile_photos: "Fotos de perfil",
    backup_buddies: "Compañeros de copia de seguridad",
    dm_history: "Historial de mensajes",
    cached_mirrors: "Spaces guardados",
    attachment_retries: "Descargas de archivos",
    account_sync: "Sincronización de dispositivos",
    route_publication: "Descubrimiento de dispositivos",
    manifest_refresh: "Actualizaciones de cuenta",
    delivery_retry: "Entrega de mensajes",
    relationship_publication: "Actualizaciones de amistades",
    friend_resync: "Sincronización de amigos",
    relay_fallback: "Recuperación de conexión",
  },
  healthNoticeDamagedTitle: "Algunos datos locales están dañados",
  healthNoticeDamaged:
    "Puede que partes de Yappers no funcionen. Restaurar con las palabras de recuperación lo soluciona.",
  healthNoticeFullTitle: "El almacenamiento está lleno",
  healthNoticeFull: "Libera espacio para poder guardar archivos nuevos.",
  healthNoticeStoppedTitle: "Un servicio en segundo plano se detuvo",
  healthNoticeStopped: "Los mensajes pueden llegar tarde hasta que Yappers se reinicie.",
} as const;
