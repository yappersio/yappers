/** Reenviar y los menús de archivo. */
export const forwardMessages = {
  forwarded: "Reenviado",

  forward: "Reenviar",
  forwardFile: "Reenviar archivo",
  copyImage: "Copiar imagen",
  imageCopied: "Imagen copiada",
  copyImageFailed: "No se pudo copiar la imagen.",
  saveAs: "Guardar como…",
  fileActions: "Archivo",

  title: "Reenviar a",
  search: "Buscar chats",
  clearSearch: "Borrar búsqueda",
  resultCount: (count: number): string => (count === 1 ? "1 chat" : `${count} chats`),
  noMatch: (query: string): string => (query === "" ? "Todavía no hay chats a los que reenviar." : `Ningún chat coincide con «${query}».`),
  loading: "Cargando chats…",
  listLabel: "Chats a los que reenviar",
  people: "Personas",
  groups: "Grupos",
  channel: (channel: string, space: string): string => `#${channel} · ${space}`,
  chosen: (count: number, limit: number): string => `${count} de ${limit} elegidos`,
  limitReached: (limit: number): string => `Puedes reenviar a ${limit} chats a la vez como máximo.`,
  send: "Reenviar",
  sendTo: (count: number): string => (count === 1 ? "Reenviar a 1 chat" : `Reenviar a ${count} chats`),
  cancel: "Cancelar",
  sending: "Reenviando…",

  sent: (count: number): string => (count === 1 ? "Reenviado a 1 chat" : `Reenviado a ${count} chats`),
  partlyFailed: (failed: number, total: number): string => `No se pudo reenviar a ${failed} de ${total} chats.`,
  failed: "No se pudo reenviar el mensaje.",

  downloadFirstTitle: "¿Descargar primero los archivos?",
  downloadFirstDetail: (count: number): string =>
    count === 1
      ? "Un archivo de este mensaje aún no está en este dispositivo. Al reenviar se envía tu propia copia, así que primero se descarga."
      : `${count} archivos de este mensaje aún no están en este dispositivo. Al reenviar se envían tus propias copias, así que primero se descargan.`,
  downloadFirstConfirm: "Descargar",
  downloadFailed: "Un archivo no se pudo descargar, así que no se reenvió nada.",
};
