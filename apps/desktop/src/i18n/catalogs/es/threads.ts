/** Threads and forum channels (docs/design/threads.md). */
type AgoUnit = "m" | "h" | "d";

export const threadsMessages = {
  createThread: "Crear hilo",
  openThread: "Abrir hilo",
  threadReplies: (count: number): string => (count === 1 ? "1 respuesta" : `${count} respuestas`),
  threadNoReplies: "Aún no hay respuestas",
  threadLastReply: (count: number, ago: string): string =>
    `${count === 1 ? "1 respuesta" : `${count} respuestas`} · última respuesta ${ago}`,
  threadSummaryLabel: (title: string): string => `Abrir hilo: ${title}`,
  threadStarted: "inició un hilo",
  threadSeparator: " · ",
  threadSeeAll: "Ver todos los hilos",
  threadAgoNow: "ahora mismo",
  threadAgo: (count: number, unit: AgoUnit): string =>
    `${count} ${unit === "m" ? "min" : unit === "h" ? "h" : "d"}`,
  threadMediaPreview: "Envió un adjunto",

  threadsTitle: "Hilos",
  threadsOpen: "Hilos",
  threadsTabsLabel: "Estado del hilo",
  threadsTabActive: "Activos",
  threadsTabArchived: "Archivados",
  threadsEmptyActive: "No hay hilos activos. Empieza uno para hablar algo con calma.",
  threadsEmptyArchived: "Aún no hay nada archivado.",
  threadsLoading: "Cargando hilos…",
  threadsErrorTitle: "No se cargaron los hilos",
  threadsRetry: "Reintentar",
  threadsListLabel: (channelName: string): string => `Hilos en ${channelName}`,
  newThread: "Nuevo hilo",
  threadUnread: (count: number): string =>
    count === 1 ? "1 mensaje sin leer" : `${count} mensajes sin leer`,
  threadBadgeLocked: "Bloqueado",
  threadBadgeHidden: "Oculto",
  threadBadgeFollowing: "Siguiendo",
  threadUnhideAction: "Mostrar",

  sidebarThreadLabel: (title: string): string => `Hilo: ${title}`,
  sidebarMoreThreads: (count: number): string => (count === 1 ? "1 hilo más" : `${count} hilos más`),

  threadPanelTitle: "Hilo",
  threadClose: "Cerrar hilo",
  threadOpenFull: "Abrir a tamaño completo",
  threadBackToChannel: "Volver al canal",
  threadActions: "Acciones del hilo",
  threadJoin: "Unirse",
  threadLeave: "Salir",
  threadRename: "Renombrar hilo",
  threadArchive: "Archivar hilo",
  threadUnarchive: "Desarchivar",
  threadLock: "Bloquear hilo",
  threadUnlock: "Desbloquear hilo",
  threadHide: "Ocultar hilo",
  threadUnhide: "Mostrar hilo",
  threadHideForMe: "Ocultar para mí",
  threadAutoArchive: "Archivar automáticamente",
  threadAutoArchiveOption: (value: "1h" | "24h" | "3d" | "1w"): string => {
    switch (value) {
      case "1h":
        return "Tras 1 hora";
      case "24h":
        return "Tras 24 horas";
      case "3d":
        return "Tras 3 días";
      case "1w":
        return "Tras 1 semana";
    }
  },
  threadsHeaderUnread: "Mensajes sin leer en hilos que sigues",
  threadStartedFrom: "Empezó con este mensaje",
  threadPostLabel: "Publicación original",
  threadEmpty: "Aún no hay respuestas. Di algo.",
  threadLoading: "Cargando hilo…",
  threadErrorTitle: "No se cargó el hilo",
  threadGone: "Este hilo ya no está disponible.",
  threadArchivedNotice: "Este hilo está archivado.",
  threadLockedNotice: "Este hilo está bloqueado.",
  threadNoReplyAccess: "No puedes responder en este hilo.",
  threadComposerPlaceholder: (title: string): string => `Responder en ${title}`,
  threadTimelineLabel: (title: string): string => `Mensajes en ${title}`,

  threadCreateTitle: "Crear hilo",
  threadRenameTitle: "Renombrar hilo",
  threadNameLabel: "Nombre del hilo",
  threadCreateSubmit: "Crear",
  threadRenameSubmit: "Guardar",
  threadNameRequired: "Ponle un nombre al hilo.",
  threadFirstMessageLabel: "Primer mensaje",

  threadHideConfirmTitle: "¿Ocultar este hilo para todos?",
  threadHideConfirmDetail: "Los miembros dejan de verlo. Los moderadores pueden volver a mostrarlo.",
  threadHideConfirm: "Ocultar hilo",
  threadHiddenForMe: "Hilo oculto para ti",
  threadUndo: "Deshacer",
  threadActionFailed: "Eso no funcionó",

  forumPostsLabel: (channelName: string): string => `Publicaciones en ${channelName}`,
  forumNewPost: "Nueva publicación",
  forumSortLabel: "Ordenar publicaciones",
  forumSortActivity: "Actividad reciente",
  forumSortCreated: "Más nuevas primero",
  forumTagFilterLabel: "Filtrar por etiqueta",
  forumAllTags: "Todas",
  forumEmpty: "Aún no hay publicaciones. Crea la primera.",
  forumNoMatch: "No hay publicaciones con esta etiqueta.",
  forumLoading: "Cargando publicaciones…",
  forumErrorTitle: "No se cargaron las publicaciones",
  forumPostBy: (author: string): string => `de ${author}`,
  forumPostLabel: (title: string): string => `Abrir publicación: ${title}`,
  forumLastActivity: (ago: string): string => `actividad: ${ago}`,
  forumUnknownTag: "Etiqueta",

  forumPostDialogTitle: "Nueva publicación",
  forumPostTitleLabel: "Título",
  forumPostBodyLabel: "Publicación",
  forumPostTagsLabel: "Etiquetas",
  forumPostTagsHint: (max: number): string => `Elige hasta ${max}.`,
  forumPostTagRequired: "Elige al menos una etiqueta.",
  forumPostTitleRequired: "Ponle un título a la publicación.",
  forumPostBodyRequired: "Escribe algo primero.",
  forumPostSubmit: "Publicar",

  forumTagsTab: "Etiquetas",
  forumTagsHeading: "Etiquetas de publicación",
  forumTagsHint: "Las etiquetas ayudan a encontrar publicaciones. Hasta 20.",
  forumTagsLoading: "Cargando etiquetas…",
  forumTagsErrorTitle: "No se cargaron las etiquetas",
  forumTagNameLabel: "Nombre de la etiqueta",
  forumTagEmojiLabel: "Emoji",
  forumTagAdd: "Añadir etiqueta",
  forumTagRemove: (name: string): string => `Quitar etiqueta ${name}`,
  forumTagsRequire: "Cada publicación necesita una etiqueta",
  forumTagsSave: "Guardar etiquetas",
  forumTagsSaved: "Etiquetas guardadas",
  forumTagsEmpty: "Aún no hay etiquetas.",
} as const;
