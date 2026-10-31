// A look is one experience in one scheme (design-system 2.2).

export const EXPERIENCE_IDS = [
  "sky", "night", "lens", "horizon", "pixel", "relay", "terminal",
] as const;
export type ExperienceId = (typeof EXPERIENCE_IDS)[number];

export const LOOK_IDS = [
  "sky-light",
  "sky-dark",
  "night-dark",
  "lens-light",
  "lens-dark",
  "horizon-dark",
  "pixel-light",
  "pixel-dark",
  "relay-dark",
  "terminal-dark",
] as const;
export type LookId = (typeof LOOK_IDS)[number];

export type Scheme = "light" | "dark";

export interface LookInfo {
  id: LookId;
  experience: ExperienceId;
  scheme: Scheme;
  /** The scheme the experience was designed in; the other look is derived. */
  native: boolean;
}

export const LOOKS: Record<LookId, LookInfo> = {
  "sky-light": { id: "sky-light", experience: "sky", scheme: "light", native: true },
  "sky-dark": { id: "sky-dark", experience: "sky", scheme: "dark", native: false },
  "night-dark": { id: "night-dark", experience: "night", scheme: "dark", native: true },
  "lens-light": { id: "lens-light", experience: "lens", scheme: "light", native: true },
  "lens-dark": { id: "lens-dark", experience: "lens", scheme: "dark", native: false },
  "horizon-dark": { id: "horizon-dark", experience: "horizon", scheme: "dark", native: true },
  "pixel-light": { id: "pixel-light", experience: "pixel", scheme: "light", native: true },
  "pixel-dark": { id: "pixel-dark", experience: "pixel", scheme: "dark", native: false },
  "relay-dark": { id: "relay-dark", experience: "relay", scheme: "dark", native: true },
  "terminal-dark": { id: "terminal-dark", experience: "terminal", scheme: "dark", native: true },
};

const SCHEMES: Record<ExperienceId, readonly Scheme[]> = {
  sky: ["light", "dark"],
  night: ["dark"],
  lens: ["light", "dark"],
  horizon: ["dark"],
  pixel: ["light", "dark"],
  relay: ["dark"],
  terminal: ["dark"],
};

/** The look of `experience` in `scheme`; a dark-only experience falls back to its dark look. */
export function lookFor(experience: ExperienceId, scheme: Scheme): LookId {
  const schemes = SCHEMES[experience];
  const resolved = schemes.includes(scheme) ? scheme : "dark";
  return `${experience}-${resolved}` as LookId;
}

/** `["light", "dark"]` for a two-scheme experience, `["dark"]` for a dark-only one. */
export function schemesOf(experience: ExperienceId): readonly Scheme[] {
  return SCHEMES[experience];
}

export function isTwoScheme(experience: ExperienceId): boolean {
  return SCHEMES[experience].length === 2;
}

export function isLookId(value: unknown): value is LookId {
  return typeof value === "string" && (LOOK_IDS as readonly string[]).includes(value);
}

export function isExperienceId(value: unknown): value is ExperienceId {
  return typeof value === "string" && (EXPERIENCE_IDS as readonly string[]).includes(value);
}
