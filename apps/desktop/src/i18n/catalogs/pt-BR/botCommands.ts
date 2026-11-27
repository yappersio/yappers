import type { MessageCatalog } from "../../types";

/**
 * Comandos de barra de um bot (docs/design/bot-accounts.md).
 */
export const botCommandsMessages: MessageCatalog["botCommands"] = {
  listLabel: "Comandos de bots",
  optionLabel: (command: string, bot: string): string => `/${command}, ${bot}`,
  pick: "Escolher",
  yes: "Sim",
  no: "Não",
  optional: "Opcional",
  run: "Executar",
  forBot: (bot: string): string => `Respondido por ${bot}`,
  problem: {
    required: "Preencha este campo",
    integer: "Digite um número inteiro",
    number: "Digite um número",
    choice: "Escolha uma das opções",
    boolean: "Escolha sim ou não",
  },
  usedLine: (command: string): string => `usou /${command}`,
  cardTitle: "Comandos",
  cardEmpty: "Este bot não tem comandos.",
  cardLoading: "Carregando comandos",
  cardUnavailable: "Os comandos dele não estão disponíveis agora.",
  runCommand: (command: string): string => `Executar /${command}`,
  cannotRun: "Precisa de um Yappers mais novo",
  permissionsTitle: "O que ele pode fazer aqui",
  permissionsAll: "Tudo: ele é admin aqui.",
  permissionsNone: "Só o que qualquer membro pode fazer.",
};
