// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Which holder a Spacecoin card has, from what the page can see:
// - the page's own address is the deployer's: a person deployed it, this is one of their devices;
// - the deployer published a card update (`info`): a bot holds the ledger;
// - nothing yet: ask the deployer with `webxdc.host.call("info")`. A bot that declared the
//   Spacecoin methods answers; anything else refuses `unknown_method` (a person's card), so the
//   card waits for its human host.

export const MODE = Object.freeze({
  HOST: "host", // a device of the person who posted it: it may hold the ledger
  BOT: "bot", // a bot holds the ledger; actions are host calls
  PAGE: "page", // a person holds it; actions are request updates
  UNKNOWN: "unknown", // not known yet: waiting for the host
});

/** The mode from the deployer, this page's address and whether a bot card update was seen. */
export function modeFrom({ deployer, selfAddr, botInfo }) {
  if (botInfo) return MODE.BOT;
  if (deployer && selfAddr && deployer === selfAddr) return MODE.HOST;
  return MODE.UNKNOWN;
}

/** The mode a probe of the deployer's `info` method tells (an answer or an error code). */
export function modeFromProbe(answer, errorCode) {
  if (answer && answer.spacecoin === 1) return MODE.BOT;
  if (errorCode === "unknown_method") return MODE.PAGE;
  return MODE.UNKNOWN;
}
