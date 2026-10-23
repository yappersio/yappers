import { commandErrorMessage } from "../../commandErrors";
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
    "Holds your messages while Yappers is closed.",
  choicesLabel: "Choose your mailbox",
  operator: "Yappers mailbox",
  recommended: "Recommended",
  operatorHint:
    "Default. People reach you even while Yappers is closed.",
  operatorUnavailable: "This build has no Yappers mailbox.",
  thisDevice: "This device only",
  thisDeviceHint:
    "People reach you only while Yappers is running.",
  custom: "A custom mailbox",
  customHint:
    "Someone else's mailbox. Paste the route they give you.",
  routeLabel: "Mailbox route (JSON)",
  routeHint:
    "The route file the mailbox's owner shares.",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Paste the mailbox route first.";
      case "too_large":
        return "This route is too large to be a mailbox route.";
      case "not_json":
        return "This isn't valid JSON. Paste the route exactly as you received it.";
      case "shape":
        return "This isn't a mailbox route. Paste the file you were given as is.";
    }
  },
  test: "Test",
  testing: "Testing...",
  answered: (time: string) => `The mailbox answered in ${time} ms.`,
  testFailed: (error: MailboxTestError, code?: string): string => commandErrorMessage("en", code ?? "mailbox_test_" + error, "mailbox.testFailed"),
  checking: "Checking that the mailbox answers...",
  apply: "Apply",
  applied: "Mailbox settings applied.",
  inUse: "In use now",
  notSetUp: "Not set up yet",
  effective: (kind: MailboxEffectiveKind, endpoint: string): string => {
    switch (kind) {
      case "operator":
        return `Yappers mailbox (${endpoint})`;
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
        return "No Yappers mailbox in this build; using this device's own.";
      case "rotation_in_grace":
        return "Your mailbox just changed. Apply again after the old one stops.";
      case "mailbox_not_adopted":
        return "Couldn't set up that mailbox; the old one stays. Check its route and retry.";
      case "waits_for_network":
        return "Saved. It applies when the network next starts.";
      case "changed_elsewhere":
        return "Another of your devices changed the mailbox. Apply again to switch back.";
    }
  },
  graceEnds: (date: string) =>
    `Your previous mailbox is still checked until ${date}.`,
  loadError: "Mailbox settings couldn't be loaded.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("en", code, "mailbox.refusal", graceEnds),
} as const;
