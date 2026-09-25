// P1A, P1B, P1C, P1D and P1E's shared gallery catalogue (hub-rebuild-plan.md
// 6.3): every id starting with `gallery-` mounts a gallery page instead of
// the app (`src/dev/previewBackend.ts`). `gallery-tokens` and `gallery-picker`
// mount `shared/theme/TokenGallery.tsx`; the rest mount today's
// `test/PrimitiveFixture.tsx` until their owner builds a gallery of its own.
// `world` is unused by gallery ids (there is no backend behind a gallery
// page) and is only here so every catalogue entry has the same shape.

export const GALLERY_SCENARIOS = [
  { id: "gallery-tokens", world: "default" },
  { id: "gallery-picker", world: "default" },
  { id: "gallery-primitives", world: "default" },
  { id: "gallery-overlays", world: "default" },
  { id: "gallery-art", world: "default" },
  { id: "gallery-composites", world: "default" },
];
