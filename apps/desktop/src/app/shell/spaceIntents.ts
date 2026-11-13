// Create and join intents (design-system 9.5; the contract between P2A and
// P3): the switcher's `create` and `join` items navigate to `/spaces` with
// one of these in the location state, and the Spaces route turns it into the
// matching dialog. The account binding of every product location stays.

import { productLocationState, type ProductLocationState } from "../router/routeDescriptors";

export const SPACE_INTENT_STATE_KEY = "spaceIntent";

export type SpaceIntent = "create" | "join";

export type SpaceIntentLocationState = ProductLocationState & { [SPACE_INTENT_STATE_KEY]: SpaceIntent };

/** A Space route opened by a Space menu: the panel or dialog the scene opens once it is on screen. */
export const SPACE_ACTION_STATE_KEY = "spaceAction";

export type SpaceAction = "invite" | "settings";

export type SpaceActionLocationState = ProductLocationState & { [SPACE_ACTION_STATE_KEY]: SpaceAction };

export function spaceIntentLocationState(accountId: string, intent: SpaceIntent): SpaceIntentLocationState {
  return { ...productLocationState(accountId), [SPACE_INTENT_STATE_KEY]: intent };
}

/** The intent a location carries, or null (anything else, typed or not, is no intent). */
export function readSpaceIntent(state: unknown): SpaceIntent | null {
  if (typeof state !== "object" || state === null || !(SPACE_INTENT_STATE_KEY in state)) return null;
  const value: unknown = (state as Record<string, unknown>)[SPACE_INTENT_STATE_KEY];
  return value === "create" || value === "join" ? value : null;
}

/** A Space route's menu action, or null (anything else is no action). */
export function spaceActionLocationState(accountId: string, action: SpaceAction): SpaceActionLocationState {
  return { ...productLocationState(accountId), [SPACE_ACTION_STATE_KEY]: action };
}

export function readSpaceAction(state: unknown): SpaceAction | null {
  if (typeof state !== "object" || state === null || !(SPACE_ACTION_STATE_KEY in state)) return null;
  const value: unknown = (state as Record<string, unknown>)[SPACE_ACTION_STATE_KEY];
  return value === "invite" || value === "settings" ? value : null;
}
