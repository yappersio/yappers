// Validates the scoped Space route params (`/scoped-spaces/:spaceId?
// /channels/:channelId?`) into a typed selection (ADR 0055 plan slice
// S7b2b). Route params are hostile input (the frontend rule "Deep links are hostile
// input: parse into typed intents, validate, then route or open one Utility
// Layer target"): a param that is present but not a well-formed scoped id
// (64-char lowercase hex, `scopedValidation.ts`'s own `assertScopedId`
// shape) resolves to `"invalid"` rather than being passed on to a bridge
// call, which would otherwise reject it deeper in the stack with a less
// useful error.

import { assertScopedId } from "../../bridge/scopedValidation";

export type ScopedRouteSelection =
  | { kind: "none" }
  | { kind: "space"; spaceId: string }
  | { kind: "channel"; spaceId: string; channelId: string }
  | { kind: "invalid" };

export interface ScopedRouteParams {
  spaceId?: string;
  channelId?: string;
}

/** True when `value` is a well-formed 64-char lowercase-hex scoped id -- reuses `scopedValidation.ts`'s own assertion (the bridge's single source of truth for the wire id shape) rather than a second copy of its pattern. */
export function isScopedRouteId(value: string | undefined): value is string {
  if (value === undefined) return false;
  try {
    assertScopedId(value, "routeId");
    return true;
  } catch {
    return false;
  }
}

export function resolveScopedRouteSelection(
  params: ScopedRouteParams,
): ScopedRouteSelection {
  if (params.spaceId === undefined) {
    return { kind: "none" };
  }
  if (!isScopedRouteId(params.spaceId)) {
    return { kind: "invalid" };
  }
  if (params.channelId === undefined) {
    return { kind: "space", spaceId: params.spaceId };
  }
  if (!isScopedRouteId(params.channelId)) {
    return { kind: "invalid" };
  }
  return {
    kind: "channel",
    spaceId: params.spaceId,
    channelId: params.channelId,
  };
}
