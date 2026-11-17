import { activityProvider } from "./providers/activity";
import { appearanceProvider } from "./providers/appearance";
import { devicesProvider } from "./providers/devices";
import { messagesProvider } from "./providers/messages";
import { peopleProvider } from "./providers/people";
import { placesProvider } from "./providers/places";
import { settingsProvider } from "./providers/settings";
import { channelsProvider, spacesProvider } from "./providers/spaces";
import { textParts } from "./providers/shared";
import { voiceProvider } from "./providers/voice";
import type {
  CommandCopy,
  CommandProvider,
  CommandProviderContext,
  CommandResult,
} from "./types";
import { addFriendInvite } from "../open-intents/parseOpenIntent";

export const commandProviders: readonly CommandProvider[] = [
  voiceProvider,
  spacesProvider,
  channelsProvider,
  placesProvider,
  peopleProvider,
  messagesProvider,
  appearanceProvider,
  devicesProvider,
  activityProvider,
  settingsProvider,
];


export function buildCommandRegistry(
  context: CommandProviderContext,
  copy: CommandCopy,
): CommandResult[] {
  const addPerson: CommandResult = {
    id: "action:add-person",
    group: "actions",
    ...textParts(copy.actions.addPerson),
    icon: "add-person",
    intent: { kind: "add-person", code: null },
    sourceRevision: context.sourceRevision,
    safeRecentDestination: false,
  };
  const shortcuts: CommandResult = {
    id: "action:shortcuts",
    group: "actions",
    ...textParts(copy.actions.shortcuts),
    icon: "keyboard",
    intent: { kind: "open-shortcuts" },
    sourceRevision: context.sourceRevision,
    safeRecentDestination: false,
  };
  return [
    addPerson,
    shortcuts,
    ...commandProviders.flatMap((provider) => provider.collect(context, copy)),
  ];
}

export function buildCommandQueryProposals(
  context: CommandProviderContext,
  copy: CommandCopy,
  query: string,
): CommandResult[] {
  const code = addFriendInvite(query.trim());
  if (code === null) return [];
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
