import type { MessageCatalog } from "../../types";

/**
 * Comandos de barra de un bot (docs/design/bot-accounts.md).
 */
export const botCommandsMessages: MessageCatalog["botCommands"] = {
  listLabel: "Comandos de bots",
  optionLabel: (command: string, bot: string): string => `/${command}, ${bot}`,
  pick: "Elegir",
  yes: "Sí",
  no: "No",
  optional: "Opcional",
  run: "Ejecutar",
  forBot: (bot: string): string => `Responde ${bot}`,
  problem: {
    required: "Completa este campo",
    integer: "Escribe un número entero",
    number: "Escribe un número",
    choice: "Elige una de las opciones",
    boolean: "Elige sí o no",
  },
  usedLine: (command: string): string => `usó /${command}`,
  cardTitle: "Comandos",
  cardEmpty: "Este bot no tiene comandos.",
  cardLoading: "Cargando comandos",
  cardUnavailable: "Sus comandos no están disponibles ahora.",
  runCommand: (command: string): string => `Ejecutar /${command}`,
  cannotRun: "Necesita un Yappers más nuevo",
  permissionsTitle: "Lo que puede hacer aquí",
  permissionsAll: "Todo: aquí es administrador.",
  permissionsNone: "Solo lo que puede hacer cualquier miembro.",
};
