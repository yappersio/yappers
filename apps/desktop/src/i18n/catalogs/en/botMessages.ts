/**
 * A bot's embeds and buttons in a message (docs/design/bot-accounts.md): the card, the actions, the waiting state and the bot's private answer.
 */
export const botMessagesMessages = {
  card: "Card",
  actions: (bot: string): string => `Actions from ${bot}`,
  waiting: "Waiting for the bot",
  noResponse: (bot: string): string => `${bot} didn't respond`,
  failed: {
    unknown_method: (_bot: string): string => "The bot doesn't handle this.",
    invalid_params: (_bot: string): string => "The bot couldn't read that.",
    forbidden: (_bot: string): string => "You can't use this here.",
    rate_limited: (_bot: string): string => "Slow down a little and try again.",
    host_unavailable: (bot: string): string => `${bot} isn't available right now.`,
    timeout: (bot: string): string => `${bot} didn't respond`,
    internal: (bot: string): string => `${bot} couldn't handle that.`,
  },
  onlyYou: "Only you can see this",
  dismiss: "Dismiss",
  choose: "Choose",
  send: "Send",
  pickRange: (min: number, max: number): string => `Pick ${min} to ${max}`,
  pickOne: "Pick one",
  openLink: (url: string): string => `Open link: ${url}`,
  fields: "Details",
  cardFailed: "Couldn't show this card.",
  thumbnail: "Picture",
} as const;
