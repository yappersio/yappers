// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { DiscordMissingPart, DiscordSkipKind } from "../../../bridge/discordTemplateBridge";
import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const createFormsMessages = {
  nameTooLong: "Ese nombre es demasiado largo.",
  tryAgain: "Reintentar",
  skip: "Omitir",

  // Create Space: who can join, chosen at creation.
  admissionLegend: "Quién puede unirse",
  admissionLabel: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Solo con invitación";
      case "approval":
        return "Aprobación";
      case "open":
        return "Abierto";
    }
  },
  admissionDescription: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Solo pueden unirse las personas con una invitación.";
      case "approval":
        return "Los miembros aprueban las solicitudes para unirse.";
      case "open":
        return "Cualquiera con el enlace puede unirse.";
    }
  },
  admissionSaveFailed: (reason: string) =>
    `Esta elección no se guardó. ${reason} Inténtalo de nuevo o cámbiala en los ajustes del Space.`,

  // Create Space: the optional icon.
  iconLabel: "Icono del Space",
  iconHint: "PNG o JPEG, hasta 512 KB. Todos en el Space lo ven.",
  iconChoose: "Elegir imagen",
  iconChange: "Cambiar imagen",
  iconRemove: "Quitar imagen",
  iconSaveFailed: (reason: string) =>
    `El icono no se guardó. ${reason} Inténtalo de nuevo o configúralo en los ajustes del Space.`,

  // A new Space's first channels, when they could not be made.
  defaultChannelsFailedTitle: "Faltan los primeros canales",
  defaultChannelsFailed: (reason: string) => `${reason} Añade canales desde la lista de canales.`,

  // Create channel: the category and the private switch.
  categoryLabel: "Categoría",
  categoryNone: "Sin categoría",
  categoryNotSyncedNote: "Este canal no tomará los permisos de la categoría hasta que un gestor los aplique.",
  channelNotSyncedToast: "El canal se creó, pero no tomó los permisos de la categoría; un gestor puede aplicarlos.",
  categorySaveFailed: (reason: string) =>
    `Creado, pero no se movió a esta categoría. ${reason} Muévelo desde la lista.`,
  privateDescription:
    "Solo los miembros y roles que elijas pueden leer y escribir. El propietario y los administradores siempre pueden.",

  // Create channel: the optional Channel settings section and the settings it saves after creation.
  channelSettingsTitle: "Ajustes del canal",
  channelSettingsHint: "Opcional. Puedes cambiarlos más tarde.",
  optional: "Opcional",
  topicSaveFailed: (reason: string) =>
    `El canal se creó, pero su tema no se guardó. ${reason} Configúralo en los ajustes del canal.`,
  slowModeSaveFailed: (reason: string) =>
    `El canal se creó, pero su modo lento no se guardó. ${reason} Configúralo en los ajustes del canal.`,
  roomAppSetFailedTitle: "La sala se creó, pero su Yapp no se configuró",
  roomAppSetFailedLine: "Abre la sala y pulsa Configurar app para reintentarlo.",
  roomAppInstallerOnly:
    "Solo quienes pueden instalar apps pueden elegir una Yapp aquí. Puedes crear la sala ahora y definir su Yapp más tarde.",
  roomAppPickFirst: "Elige una Yapp para crear esta sala.",

  // Create channel: the type cards, the announcement's writers and the channel icon.
  channelKindLabel: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Canal de texto";
      case "voice":
        return "Canal de voz";
      case "announcement":
        return "Canal de anuncios";
      case "app":
        return "Sala de apps";
      case "forum":
        return "Foro";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Mensajes y archivos";
      case "voice":
        return "Habla en directo";
      case "announcement":
        return "Todos leen, personas elegidas escriben";
      case "app":
        return "Una Yapp para todos aquí";
      case "forum":
        return "Publicaciones para debatir";
    }
  },
  writersLegend: "Quién puede escribir",
  writersDescription:
    "Todos leen. Siempre pueden escribir el propietario, los administradores y tú; añade más abajo.",
  channelIconLabel: "Icono",
  channelIconNone: "Sin icono",
  channelIconChoose: "Elegir icono",
  channelIconChange: "Cambiar icono",
  channelIconRemove: "Quitar icono",
  channelIconMissing: "Este icono ya no está. Elige otro o quítalo.",
  channelIconSaving: "Guardando el icono…",
  channelIconSaveFailed: (reason: string) => `El icono no se guardó. ${reason}`,

  // Import from a Discord template: its own dialog, opened from Create Space.
  discordImport: {
    entry: "Importar desde una plantilla de Discord",
    title: "Importar desde Discord",
    linkLabel: "Enlace de la plantilla",
    linkHint: "Pega un enlace de discord.new o discord.com/template. Solo se trae la estructura: canales, categorías y roles.",
    linkInvalid: "Eso no es un enlace de plantilla de Discord.",
    preview: "Vista previa",
    back: "Atrás",
    create: "Crear Space",
    fetching: "Obteniendo la plantilla de Discord…",
    building: "Creando tu Space…",
    nameLabel: "Nombre del Space",
    channelsHeading: "Canales",
    rolesHeading: "Roles",
    skippedHeading: "No se traerá",
    noRoles: "Sin roles aparte de Todos.",
    uncategorized: "Sin categoría",
    private: "Privado",
    readOnly: "Solo lectura",
    privacyTitle: "¿Contactar con Discord?",
    privacyBody: "Para leer la plantilla, este dispositivo se la pide a discord.com, así que Discord verá tu dirección IP. No se envía nada de tu cuenta.",
    privacyContinue: "Continuar",
    privacyCancel: "Cancelar",
    doneTitle: "Tu Space está listo",
    doneMissing: "Algunas partes no se pudieron crear. Puedes añadirlas en los ajustes del Space.",
    openSpace: "Abrir Space",
    skipReason: (kind: DiscordSkipKind): string => {
      switch (kind) {
        case "administrator_on_everyone":
          return "Administrador en @everyone no se traslada: daría todos los permisos a cada miembro.";
        case "unmapped_permissions":
          return "Yappers no tiene un permiso equivalente.";
        case "member_overwrites":
          return "Los ajustes para miembros concretos apuntan a personas del servidor de Discord.";
        case "channel_permissions":
          return "Los canales de Yappers no guardan estos ajustes de permisos.";
        case "role_restriction":
          return "Un rol no puede ocultarse ni quedar en solo lectura en un canal que usan todos los demás.";
        case "slowmode":
          return "El modo lento por canal no se traslada.";
        case "voice_user_limit":
          return "Aquí los canales de voz no tienen límite de personas.";
        case "age_restricted":
          return "La restricción de edad no se traslada.";
        case "stage_as_voice":
          return "Los canales de escenario llegan como canales de voz.";
        case "unsupported_channel":
          return "Yappers no tiene un canal de este tipo.";
        case "afk_channel":
          return "Yappers no tiene canal AFK.";
        case "verification_level":
          return "El nivel de verificación no se traslada. Elige quién puede unirse en los ajustes del Space.";
        case "explicit_content_filter":
          return "El filtro de contenido no se traslada. Los ajustes del Space tienen un filtro de palabras.";
        case "role_icon":
          return "Los iconos de rol no se trasladan.";
        case "server_language":
          return "El idioma del servidor no se traslada.";
      }
    },
    missingPart: (part: DiscordMissingPart): string => {
      switch (part) {
        case "everyone":
          return "Permisos de todos";
        case "role":
          return "Rol";
        case "category":
          return "Categoría";
        case "category_permissions":
          return "Permisos de la categoría";
        case "channel":
          return "Canal";
        case "channel_topic":
          return "Tema del canal";
        case "channel_placement":
          return "Categoría del canal";
        case "channel_permissions":
          return "Permisos del canal";
      }
    },
  },
} as const;
