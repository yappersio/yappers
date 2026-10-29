// Aperture avatars are wordless landscape windows, identical for every viewer of a seed.

import type { LookId } from "../../../theme/experiences";
import { fnv1a32 } from "../../../ui/art/seed";
import { PERSON_SCENES } from "./scenes";

/** The scene index of an account. */
export function personScene(seed: string): number {
  return fnv1a32(seed) % PERSON_SCENES.length;
}

export function renderAvatar(seed: string, _initials: string, _look: LookId, px: number): string {
  const scene = PERSON_SCENES[personScene(seed)];
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 64 64">${scene.body}</svg>`;
}
