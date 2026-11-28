// A look is one experience in one scheme (design-system 2.2). The tables here
// are derived from each pack's `meta.ts`, so a pack folder plus one entry in
// `PACK_CATALOGS` is all a new look touches.

import { horizonMeta } from "../experiences/horizon/meta";
import { lensMeta } from "../experiences/lens/meta";
import { nightMeta } from "../experiences/night/meta";
import { pixelMeta } from "../experiences/pixel/meta";
import { relayMeta } from "../experiences/relay/meta";
import { skyMeta } from "../experiences/sky/meta";
import { terminalMeta } from "../experiences/terminal/meta";
import type { OrbitFamily } from "./orbitStyle";
import type { Scheme } from "./packMeta";

/** Every pack, in picker order; the one table a new pack adds itself to. */
const PACK_CATALOGS = [
  skyMeta, nightMeta, lensMeta, horizonMeta, pixelMeta, relayMeta, terminalMeta,
] as const;

export type ExperienceId = (typeof PACK_CATALOGS)[number]["id"];
export type LookId = (typeof PACK_CATALOGS)[number]["looks"][number]["id"];
export type { Scheme };

export const EXPERIENCE_IDS = PACK_CATALOGS.map((pack) => pack.id) as readonly ExperienceId[];

export const LOOK_IDS = PACK_CATALOGS.flatMap((pack) => pack.looks.map((look) => look.id)) as readonly LookId[];

export interface LookInfo {
  id: LookId;
  experience: ExperienceId;
  scheme: Scheme;
  /** The scheme the experience was designed in; the other look is derived. */
  native: boolean;
}

export const LOOKS = Object.fromEntries(
  PACK_CATALOGS.flatMap((pack) => pack.looks.map((look) => [
    look.id,
    { id: look.id, experience: pack.id, scheme: look.scheme, native: look.native },
  ])),
) as Record<LookId, LookInfo>;

const ORBIT_FAMILY_BY_LOOK = Object.fromEntries(
  PACK_CATALOGS.flatMap((pack) => pack.looks.map((look) => [look.id, pack.orbit])),
) as Record<LookId, OrbitFamily>;

/** The orbit family the pack declares for this look. */
export function orbitFamilyForLook(look: LookId): OrbitFamily {
  return ORBIT_FAMILY_BY_LOOK[look];
}

const SCHEMES = Object.fromEntries(
  PACK_CATALOGS.map((pack) => [pack.id, pack.looks.map((look) => look.scheme)]),
) as unknown as Record<ExperienceId, readonly Scheme[]>;

/** The look of `experience` in `scheme`; a dark-only experience falls back to its dark look. */
export function lookFor(experience: ExperienceId, scheme: Scheme): LookId {
  const schemes = SCHEMES[experience];
  const resolved = schemes.includes(scheme) ? scheme : "dark";
  return `${experience}-${resolved}` as LookId;
}

export function isTwoScheme(experience: ExperienceId): boolean {
  return SCHEMES[experience].length === 2;
}

export function isLookId(value: unknown): value is LookId {
  return typeof value === "string" && (LOOK_IDS as readonly string[]).includes(value);
}
