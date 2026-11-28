/**
 * A bot's slash commands (docs/design/bot-accounts.md): the composer's slash menu, the
 * command form, the commands and permissions on a bot's profile card, and the "used /name" line.
 */
export const botCommandsMessages = {
  listLabel: "Bot commands",
  optionLabel: (command: string, bot: string): string => `/${command}, ${bot}`,
  pick: "Choose",
  yes: "Yes",
  no: "No",
  optional: "Optional",
  run: "Run",
  forBot: (bot: string): string => `Answered by ${bot}`,
  problem: {
    required: "Fill this in",
    integer: "Enter a whole number",
    number: "Enter a number",
    choice: "Pick one of the choices",
    boolean: "Pick yes or no",
  },
  usedLine: (command: string): string => `used /${command}`,
  cardTitle: "Commands",
  cardEmpty: "This bot has no commands.",
  cardLoading: "Loading commands",
  cardUnavailable: "Its commands aren't available right now.",
  runCommand: (command: string): string => `Run /${command}`,
  cannotRun: "Needs a newer Yappers",
  permissionsTitle: "What it can do here",
  permissionsAll: "Everything: it's an admin here.",
  permissionsNone: "Only what every member can do.",
} as const;
