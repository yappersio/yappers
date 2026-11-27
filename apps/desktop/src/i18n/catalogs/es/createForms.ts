// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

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
} as const;
