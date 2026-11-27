// The orbit's three drawing families. Keeping the experience mapping here lets feature code
// style the Devices map without branching on a look id.

import type { ExperienceId } from "./experiences";

export type OrbitStyleName = "wire" | "neon" | "soft";

export function orbitStyleFor(experience: ExperienceId): OrbitStyleName {
  if (experience === "relay" || experience === "terminal") return "wire";
  if (experience === "night" || experience === "lens") return "neon";
  return "soft";
}
