/**
 * The Downloads menu in the title bar (test 0.0.1 #12) and the progress line a file's card shows
 * while it downloads (#10).
 */
export const downloadsMessages = {
  title: "Descargas",
  running: "En curso",
  ended: "Hecho",
  empty: "Aún no hay descargas",
  clear: "Borrar terminadas",
  open: "Abrir",
  save: "Guardar",
  showInFolder: "Mostrar en la carpeta",
  cancel: "Cancelar descarga",
  failed: "Fallida",
  cancelled: "Cancelada",
  /** Where a file came from: a DM, or a Space's channel. */
  fromDm: (peer: string) => `Mensaje directo · ${peer}`,
  fromSpace: (space: string, channel: string) => `${space} · #${channel}`,
  /** "4.2 MB/s". */
  speed: (size: string) => `${size}/s`,
  percent: (value: string) => `${value}%`,
  /** A file that brings no bytes now: whose device it waits for. */
  waitingFor: (name: string) => `Esperando a ${name}`,
  waitingForOwnDevice: "Esperando a tu otro dispositivo",
} as const;
