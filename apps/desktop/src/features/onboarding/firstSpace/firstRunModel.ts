// The first-run welcome's rules and starter templates (owner 2026-11-27), pure:
// when Home offers "Create your first Space", when the dock pulses, and which
// channels each client-side template makes. The names of a template are
// catalog keys; `firstSpaceChannels` resolves them for the active language.

import type { MessageCatalog } from "../../../i18n/types";

export type FirstSpaceTemplateId = "gaming" | "friends" | "study" | "community" | "creators";

/** The window's two panes: the list of choices, then the name and icon. */
export type FirstSpaceStep = "list" | "details";

/** What the person chose in the list. */
export type FirstSpaceChoice = FirstSpaceTemplateId | "own";

export type FirstSpaceChannelKind = "text" | "voice" | "announcement";

/** One channel a starter template makes; `announcement` is a text channel members read only. */
export interface FirstSpaceChannelSpec {
  /** The catalog key under `firstSpace.channels`. */
  readonly nameKey: keyof MessageCatalog["firstSpace"]["channels"];
  readonly kind: FirstSpaceChannelKind;
}

export interface FirstSpaceTemplate {
  readonly id: FirstSpaceTemplateId;
  readonly channels: readonly FirstSpaceChannelSpec[];
}

/** The starter templates, in the order the window offers them. */
export const FIRST_SPACE_TEMPLATES: readonly FirstSpaceTemplate[] = [
  {
    id: "gaming",
    channels: [
      { nameKey: "general", kind: "text" },
      { nameKey: "clips", kind: "text" },
      { nameKey: "lookingForGroup", kind: "text" },
      { nameKey: "lobby", kind: "voice" },
      { nameKey: "squad", kind: "voice" },
    ],
  },
  {
    id: "friends",
    channels: [
      { nameKey: "general", kind: "text" },
      { nameKey: "memes", kind: "text" },
      { nameKey: "plans", kind: "text" },
      { nameKey: "hangout", kind: "voice" },
    ],
  },
  {
    id: "study",
    channels: [
      { nameKey: "general", kind: "text" },
      { nameKey: "resources", kind: "text" },
      { nameKey: "homeworkHelp", kind: "text" },
      { nameKey: "studyRoom", kind: "voice" },
    ],
  },
  {
    id: "community",
    channels: [
      { nameKey: "welcome", kind: "announcement" },
      { nameKey: "general", kind: "text" },
      { nameKey: "announcements", kind: "text" },
      { nameKey: "offTopic", kind: "text" },
      { nameKey: "voice", kind: "voice" },
    ],
  },
  {
    id: "creators",
    channels: [
      { nameKey: "general", kind: "text" },
      { nameKey: "showcase", kind: "text" },
      { nameKey: "feedback", kind: "text" },
      { nameKey: "stage", kind: "voice" },
    ],
  },
];

/** The template `id` names, else `null` (an unknown or stale value). */
export function firstSpaceTemplateOf(id: string | null): FirstSpaceTemplate | null {
  return FIRST_SPACE_TEMPLATES.find((template) => template.id === id) ?? null;
}

/** A template's channels with their names in `messages`' language. */
export function firstSpaceChannels(
  template: FirstSpaceTemplate,
  messages: MessageCatalog,
): readonly { name: string; kind: FirstSpaceChannelKind }[] {
  return template.channels.map((channel) => ({
    name: messages.firstSpace.channels[channel.nameKey],
    kind: channel.kind,
  }));
}

/** The facts that decide the Home window. */
export interface FirstSpaceWelcomeFacts {
  onHome: boolean;
  /** The Space list has answered (a loading or failed list never opens the window). */
  listReady: boolean;
  /** Spaces plus Spaces still arriving; a syncing Space counts as one. */
  spaceCount: number;
  dismissed: boolean;
}

/** Whether Home offers the first-Space window now. */
export function shouldShowFirstSpaceWelcome(facts: FirstSpaceWelcomeFacts): boolean {
  return facts.onHome && facts.listReady && facts.spaceCount === 0 && !facts.dismissed;
}

/** The facts that decide the dock's two hints. */
export interface FirstSpacePulseFacts {
  stopped: boolean;
}

/** The create-Space tile pulses while the account has no Space and the list is settled. */
export function shouldPulseSpaces(
  facts: { listReady: boolean; spaceCount: number } & FirstSpacePulseFacts,
): boolean {
  return facts.listReady && facts.spaceCount === 0 && !facts.stopped;
}

/** The People entry pulses while the account has no accepted friend. */
export function shouldPulseFriends(
  facts: { friendCount: number } & FirstSpacePulseFacts,
): boolean {
  return facts.friendCount === 0 && !facts.stopped;
}

/** A settled list with a Space stops the create-Space pulse for good. */
export function shouldStopSpacesPulse(facts: { listReady: boolean; spaceCount: number }): boolean {
  return facts.listReady && facts.spaceCount > 0;
}

/** An accepted friend stops the People pulse for good. */
export function shouldStopFriendsPulse(facts: { friendCount: number }): boolean {
  return facts.friendCount > 0;
}
