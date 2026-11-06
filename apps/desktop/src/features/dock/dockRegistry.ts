import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import {
  entityRefKey,
  type PersistedEntityRef,
} from "../../shared/entities/EntityRef";

export interface SpaceDockTarget {
  kind: "space";
  ref: Extract<PersistedEntityRef, { kind: "space" }>;
  space: Pick<ScopedSpaceSummary, "spaceId" | "name" | "avatar" | "isOwner">;
  target: { kind: "route"; route: "spaces" };
}

/**
 * What the Dock document may hold (owner decision D12, amended 2026-09-26):
 * Spaces and Space groups only. People and devices have their own
 * destinations; `reconcileLayoutEligibility` drops any such entry left in a
 * stored document.
 */
export type DockEntityTarget = SpaceDockTarget;

export function deriveDockEntityTargets({
  spaces,
}: {
  spaces: readonly ScopedSpaceSummary[];
}): Map<string, DockEntityTarget> {
  const targets = new Map<string, DockEntityTarget>();
  for (const space of spaces) {
    const ref: SpaceDockTarget["ref"] = {
      kind: "space",
      spaceId: space.spaceId,
    };
    targets.set(entityRefKey(ref), {
      kind: "space",
      ref,
      space: {
        spaceId: space.spaceId,
        name: space.name,
        avatar: space.avatar,
        isOwner: space.isOwner,
      },
      target: { kind: "route", route: "spaces" },
    });
  }
  return targets;
}
