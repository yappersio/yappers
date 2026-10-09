// Catalog for the settings page's mailbox section (plan slice M07i, owner
// decision 58): which mailbox the account's HubCard names, what is in use
// now and why it differs from the choice, the refusals a change meets, and
// the test of a pasted route (test round 1, T39).

import type {
  MailboxEffectiveKind,
  MailboxFallbackReason,
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";

export const mailboxMessages = {
  section: "Mailbox",
  title: "Mailbox",
  description:
    "Where messages wait for you while this app is closed. Friends and Space members leave them there, and this device picks them up when it's back.",
  choicesLabel: "Choose your mailbox",
  operator: "The operator's mailbox",
  recommended: "Recommended",
  operatorHint:
    "The default, run by the people who publish this Yappers app. Friends and Space members reach you even while this app is closed.",
  operatorUnavailable: "This build of Yappers doesn't include an operator's mailbox.",
  thisDevice: "This device only",
  thisDeviceHint:
    "Friends and Space members reach you only while this app is running.",
  custom: "A custom mailbox",
  customHint:
    "A mailbox someone else runs. Paste the route its operator gives you.",
  routeLabel: "Mailbox route (JSON)",
  routeHint:
    "The route file the mailbox's operator shares: its endpoint_id, direct_addresses and relay_urls.",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Paste the mailbox route first.";
      case "too_large":
        return "This route is too large to be a mailbox route.";
      case "not_json":
        return "This isn't valid JSON. Paste the route exactly as you received it.";
      case "shape":
        return "This isn't a mailbox route. It needs a 64-character lowercase endpoint_id, and lists of direct_addresses and relay_urls.";
    }
  },
  test: "Test",
  testing: "Testing...",
  answered: (time: string) => `The mailbox answered in ${time} ms.`,
  testFailed: (error: MailboxTestError): string => {
    switch (error) {
      case "invalid_route":
        return "Yappers can't use this route on this network. Check it with the mailbox's operator.";
      case "unreachable":
        return "The mailbox didn't answer. Check the route, and that this computer is online.";
      case "not_a_mailbox":
        return "Something answered at this address, but it isn't a Yappers mailbox. Check the route with the mailbox's operator.";
      case "unavailable":
        return "The mailbox couldn't be tested right now. Try again.";
    }
  },
  checking: "Checking that the mailbox answers...",
  apply: "Apply",
  applied: "Mailbox settings applied.",
  inUse: "In use now",
  notSetUp: "Not set up yet",
  effective: (kind: MailboxEffectiveKind, endpoint: string): string => {
    switch (kind) {
      case "operator":
        return `The operator's mailbox (${endpoint})`;
      case "this_device":
        return `This device (${endpoint})`;
      case "custom":
        return `Your custom mailbox (${endpoint})`;
      case "other":
        return `Another mailbox (${endpoint})`;
    }
  },
  fallback: (reason: MailboxFallbackReason): string => {
    switch (reason) {
      case "operator_unavailable":
        return "This build has no operator's mailbox, so this device's own mailbox is used.";
      case "rotation_in_grace":
        return "Your mailbox changed recently, so your choice waits until the previous one is no longer checked. Apply it again after that.";
      case "mailbox_not_adopted":
        return "Your chosen mailbox couldn't be set up, so the previous one stays in use. Check its route and apply it again.";
      case "waits_for_network":
        return "Your choice is saved. It takes effect the next time this app's network starts.";
      case "changed_elsewhere":
        return "Another device of your account moved the account's mailbox after you chose yours, so that one stays in use. Apply your choice again to switch back.";
    }
  },
  graceEnds: (date: string) =>
    `Your previous mailbox is still checked until ${date}.`,
  loadError: "Mailbox settings couldn't be loaded.",
  refusal: (code: string, graceEnds: string | null): string => {
    switch (code) {
      case "mailbox_rotation_in_grace":
        return graceEnds === null
          ? "Your mailbox changed recently. You can switch to another one once the previous mailbox is no longer checked; switching back to it works now."
          : `Your mailbox changed recently. You can switch to another one after ${graceEnds}; switching back to the previous mailbox works now.`;
      case "mailbox_route_invalid":
        return "This route doesn't name a mailbox Yappers can reach. Check it with the mailbox's operator.";
      case "mailbox_unreachable":
        return "The mailbox didn't answer, so nothing changed. Check the route, and that this computer is online, then apply again.";
      case "mailbox_not_a_mailbox":
        return "Something answered at this address, but it isn't a Yappers mailbox, so nothing changed. Check the route with the mailbox's operator.";
      default:
        return "Mailbox settings couldn't be applied. Try again.";
    }
  },
} as const;
