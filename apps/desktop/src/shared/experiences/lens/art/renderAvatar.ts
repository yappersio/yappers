// Aperture's avatars (design-system 4.3 "Avatars as lenses", 11.7; the
// mockup's `avatar()`): every person is a tiny portal onto a place of their
// own, one of the mockup's fourteen scenes, `fnv1a32(accountId) % 14`, the
// same index that picks their colours (palettes.ts). The metal ring and the
// glass highlight are the avatar's skin (styles/skins/shell-lens.css), so
// the picture is only the scene. Initials are not drawn: the scene is the
// person's mark, and the avatar's accessible name carries the name.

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
