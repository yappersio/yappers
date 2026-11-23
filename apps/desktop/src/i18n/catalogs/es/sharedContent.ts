/**
 * The shared-content panel (test round 1, T23): the media, files and links of a direct
 * conversation or a Space channel, in a panel from the right of it. `scope` says which of the two
 * the panel sits in.
 */
type Kind = "media" | "files" | "links";
type Scope = "dm" | "channel" | "group";

export const sharedContentMessages = {
  // Opening and closing.
  open: "Medios, archivos y enlaces compartidos",
  title: "Contenido compartido",
  // Back leaves the panel for the column's own: a DM's profile, a channel's members.
  backToProfile: "Volver al perfil",
  backToChat: "Volver al chat",
  titleGroup: (name: string) => `Compartido en ${name}`,
  backToMembers: "Volver a los miembros",
  titleDm: (name: string) => `Compartido con ${name}`,
  titleChannel: (name: string) => `Compartido en #${name}`,

  // Tabs and search.
  tabsLabel: "Tipo de contenido compartido",
  media: "Medios",
  files: "Archivos",
  links: "Enlaces",
  searchLabel: (kind: Kind) => (kind === "links" ? "Buscar enlaces" : "Buscar nombres de archivo"),
  searchPlaceholder: (kind: Kind) => (kind === "links" ? "Buscar enlaces" : "Buscar nombres"),
  clearSearch: "Limpiar búsqueda",

  // The lists.
  listLabel: (kind: Kind) =>
    kind === "media" ? "Fotos y vídeos compartidos" : kind === "files" ? "Archivos compartidos" : "Enlaces compartidos",
  loading: "Cargando contenido compartido…",
  errorTitle: "El contenido compartido no se cargó",
  retry: "Reintentar",
  emptyTitle: (kind: Kind) =>
    kind === "media" ? "Aún no hay fotos ni vídeos" : kind === "files" ? "Aún no hay archivos" : "Aún no hay enlaces",
  emptyDetail: (kind: Kind, scope: Scope) => {
    const where = scope === "dm" ? "esta conversación" : scope === "group" ? "este grupo" : "este canal";
    return kind === "media"
      ? `Las fotos y los vídeos compartidos en ${where} aparecen aquí.`
      : kind === "files"
        ? `Los archivos compartidos en ${where} aparecen aquí.`
        : `Los enlaces compartidos en ${where} aparecen aquí.`;
  },
  noMatch: (query: string) => `Nada coincide con “${query}” en lo que se ha cargado.`,
  newerItems: "Elementos más recientes",
  keepLooking: "Seguir buscando",
  lookingOlder: "Buscando en mensajes más antiguos…",
  moreFailed: "La siguiente parte no se cargó.",
  end: (scope: Scope) =>
    scope === "dm" ? "Eso es todo en esta conversación." : scope === "group" ? "Eso es todo en este grupo." : "Eso es todo en este canal.",

  // A row.
  showInChatFor: (name: string) => `Mostrar ${name} en el chat`,
  openFile: (name: string) => `Abrir ${name}`,
  downloadFile: (name: string) => `Descargar ${name}`,
  saveFile: (name: string) => `Guardar ${name}`,
  openLink: (url: string) => `Abrir el enlace ${url}`,
  fromYou: "Tú",
  onDevice: "En este dispositivo",
  notOnDevice: "Sin descargar",
  waiting: "Esperando…",

  // Showing a message in the chat.
  jumpMissing: "Ese mensaje ya no está aquí.",
  jumpFailed: "No se pudo abrir ese mensaje. Inténtalo de nuevo.",
  jumpFurther: "Ese mensaje está más atrás.",
  keepLoading: "Seguir cargando",
  // The conversation, after "Show in chat" opened an older stretch of it.
  viewingOlder: "Estás viendo mensajes más antiguos.",
  backToNewest: "Volver a lo más reciente",
} as const;
