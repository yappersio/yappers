// Catalog for the community relay and mailbox list (Settings > Relays and Settings > Mailbox):
// who runs each entry, what they can see, and why privacy mode never fetches the list.

import type { CommunityError } from "../../../bridge/communityCatalogBridge";

export const communityMessages = {
  relaysTitle: "Community relays",
  relaysDescription: "Relays other people run. They can never read your messages, but they can see your IP address, who you connect to and when, and can slow or drop your traffic. Our default relays stay your default.",
  mailboxesTitle: "Community mailboxes",
  mailboxesDescription: "Mailboxes other people run. They can never read your messages, but they hold your encrypted offline mail, see when your devices connect and how large messages are, and can fail to deliver.",
  useRelay: "Use this relay",
  useMailbox: "Use this mailbox",
  inUse: "In use",
  noLongerListed: "No longer listed",
  noLongerListedNote: "The community list dropped this one. It stays selected until you change it.",
  refresh: "Refresh list",
  refreshing: "Refreshing...",
  updated: (time: string) => `List from ${time}`,
  empty: "No community list yet.",
  loadFailed: "The community list couldn't be read.",
  privacyBlocked: "Not available in privacy mode: the list comes straight from GitHub, which would see your IP address, so privacy mode never fetches it. A saved list still shows; turn privacy mode off to refresh. Checks are off too.",
  latencyChecking: "Checking...",
  latency: (ms: string) => `${ms} ms`,
  latencyDown: "No answer",
  operator: (name: string) => `Run by ${name}`,
  contact: "Contact",
  access: { public: "Open sign-up", private: "Invite only" },
  relayLimit: "Up to three relays. Untick one first.",
  saveHint: "Ticked relays apply when you save. If they stop answering, the default relays take over.",
  check: "Check",
  checkAll: "Check all",
  checksOff: "Checks connect to the server directly, so they're off in privacy mode and on the local network.",
  error: (code: CommunityError): string => {
    switch (code) {
      case "offline":
        return "Couldn't refresh the list, so the saved one shows.";
      case "too_large":
        return "The new list was too large, so the saved one shows.";
      case "bad_signature":
        return "The new list wasn't signed by Yappers, so the saved one shows.";
      case "invalid":
        return "The new list was malformed, so the saved one shows.";
      case "needs_newer_app":
        return "The new list needs a newer Yappers. Update to see it.";
      case "expired":
        return "The new list has expired, so the saved one shows.";
      case "stale":
        return "The new list was older than the saved one, so the saved one shows.";
    }
  },
} as const;
