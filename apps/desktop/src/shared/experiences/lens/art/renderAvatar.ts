// Aperture avatars are wordless landscape windows. Existing seeds keep their original scene;
// roster additions use remembered indices from the expanded pool.

import type { LookId } from "../../../theme/experiences";
import { fnv1a32 } from "../../../ui/art/seed";
import { expandedArtChoices } from "../../../ui/art/expandedArtChoices";
import { PERSON_SCENES } from "./scenes";

/** The scene index of an account. */
export function personScene(seed: string): number {
  return expandedArtChoices.getState().lens?.[seed] ?? fnv1a32(seed) % 14;
}

export function renderAvatar(seed: string, _initials: string, _look: LookId, px: number): string {
  const scene = PERSON_SCENES[personScene(seed)];
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 64 64">${scene.body}</svg>`;
}
