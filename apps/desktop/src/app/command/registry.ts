import { activityProvider } from "./providers/activity";
import { devicesProvider } from "./providers/devices";
import { messagesProvider } from "./providers/messages";
import { peopleProvider } from "./providers/people";
import { placesProvider } from "./providers/places";
import { settingsProvider } from "./providers/settings";
import { textParts } from "./providers/shared";
import type {
  CommandCopy,
  CommandProvider,
  CommandProviderContext,
  CommandResult,
} from "./types";
import { isFriendInvite } from "../open-intents/parseOpenIntent";

export const commandProviders: readonly CommandProvider[] = [
  placesProvider,
  peopleProvider,
  messagesProvider,
  devicesProvider,
  activityProvider,
  settingsProvider,
];

const MAX_REGISTRY_RESULTS = 72;

export function buildCommandRegistry(
  context: CommandProviderContext,
  copy: CommandCopy,
): CommandResult[] {
  if (context.mode === "uninitialized") {
    return [recoveryResult(context, copy)];
  }
  if (context.mode === "recovery") {
    return [recoveryResult(context, copy)];
  }
  if (context.mode === "backup-pending") {
    return [
      {
        id: "action:resume-backup",
        group: "actions",
        ...textParts(copy.actions.resumeBackup),
        icon: "recovery",
        intent: { kind: "resume-backup" },
        sourceRevision: context.sourceRevision,
        safeRecentDestination: false,
      },
    ];
  }

  const addPerson: CommandResult = {
    id: "action:add-person",
    group: "actions",
    ...textParts(copy.actions.addPerson),
    icon: "add-person",
    intent: { kind: "add-person", code: null },
    sourceRevision: context.sourceRevision,
    safeRecentDestination: false,
  };
  return [
    addPerson,
    ...commandProviders.flatMap((provider) =>
      provider.collect(context, copy).slice(0, provider.maxResults),
    ),
  ].slice(0, MAX_REGISTRY_RESULTS);
}

export function buildCommandQueryProposals(
  context: CommandProviderContext,
  copy: CommandCopy,
  query: string,
): CommandResult[] {
  const code = query.trim();
  if (context.mode !== "ready" || !isFriendInvite(code)) return [];
  return [
    {
      id: "action:add-person-code",
      group: "actions",
      ...textParts(copy.actions.addPersonCode),
      icon: "add-person",
      intent: { kind: "add-person", code },
      sourceRevision: context.sourceRevision,
      safeRecentDestination: false,
    },
  ];
}

function recoveryResult(
  context: CommandProviderContext,
  copy: CommandCopy,
): CommandResult {
  return {
    id: "action:recovery",
    group: "actions",
    ...textParts(copy.actions.recovery),
    icon: "recovery",
    intent: { kind: "open-recovery" },
    sourceRevision: context.sourceRevision,
    safeRecentDestination: false,
  };
}
