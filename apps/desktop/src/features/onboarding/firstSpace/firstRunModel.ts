// The first-run welcome's rules (decision 2026-11-27), pure: when Home offers
// "Create your first Space" and when the dock pulses. The starter templates
// themselves are the bundled v1 JSON files under `features/spaceTemplates`.

export const FIRST_SPACE_TEMPLATE_IDS = [
  "gaming",
  "friends",
  "study",
  "community",
  "creators",
  "school",
  "local",
  "fantasy-rpg",
] as const;
export type FirstSpaceTemplateId = (typeof FIRST_SPACE_TEMPLATE_IDS)[number];

/** The window's two panes: the list of choices, then the name and icon. */
export type FirstSpaceStep = "list" | "details";

/** What the person chose in the list. */
export type FirstSpaceChoice = FirstSpaceTemplateId | "own";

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
