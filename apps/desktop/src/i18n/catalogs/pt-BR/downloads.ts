/**
 * The Downloads menu in the title bar (test 0.0.1 #12) and the progress line a file's card shows
 * while it downloads (#10).
 */
export const downloadsMessages = {
  title: "Downloads",
  running: "Em andamento",
  ended: "Concluídos",
  empty: "Nenhum download ainda",
  clear: "Limpar concluídos",
  open: "Abrir",
  save: "Salvar",
  showInFolder: "Mostrar na pasta",
  cancel: "Cancelar download",
  failed: "Falhou",
  cancelled: "Cancelado",
  /** Where a file came from: a DM, or a Space's channel. */
  fromDm: (peer: string) => `Mensagem direta · ${peer}`,
  fromSpace: (space: string, channel: string) => `${space} · #${channel}`,
  /** "4.2 MB/s". */
  speed: (size: string) => `${size}/s`,
  percent: (value: string) => `${value}%`,
  /** A file that brings no bytes now: whose device it waits for. */
  waitingFor: (name: string) => `Esperando ${name}`,
  waitingForOwnDevice: "Esperando seu outro dispositivo",
} as const;
