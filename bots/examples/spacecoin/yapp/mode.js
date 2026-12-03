// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Which referee a Spacecoin card has, from what the page can see:
// - the page's own address is the deployer's: a person deployed it, this page is the host;
// - the deployer published a state: its `authority` says `bot` or `page`;
// - nothing yet: ask the deployer with `webxdc.host.call("info")`. A bot that declared the
//   Spacecoin methods answers; anything else refuses `unknown_method` (a person's card, or a bot
//   that is not Spacecoin's), so the card waits for its human host.

export const MODE = Object.freeze({
  HOST: "host", // this page is the human deployer's: it applies requests
  BOT: "bot", // a bot referees; actions are host calls
  PAGE: "page", // a person hosts; actions are request updates
  UNKNOWN: "unknown", // not known yet: waiting for the host
});

/** The mode from the deployer, this page's address and the deployer's latest state. */
export function modeFrom({ deployer, selfAddr, state }) {
  if (deployer && selfAddr && deployer === selfAddr) return MODE.HOST;
  if (state?.authority === "bot") return MODE.BOT;
  if (state?.authority === "page") return MODE.PAGE;
  return MODE.UNKNOWN;
}

/** The mode a probe of the deployer's `info` method tells (an answer or an error code). */
export function modeFromProbe(answer, errorCode) {
  if (answer && answer.spacecoin === 1) return MODE.BOT;
  if (errorCode === "unknown_method") return MODE.PAGE;
  return MODE.UNKNOWN;
}
