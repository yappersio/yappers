# Built-in backdrops (C22; device-local)

Owner images are encoded as AVIF quality 50 at their source dimensions. Full images are lazy URL imports;
picker and small preview images use separate 320px thumbnails. No image is inlined in the application bundle.
Cards drawn wider than a thumbnail in device pixels (dashboard banners, a 2x screen) use 800px WebP variants in
`mid/` (quality 0.6, 142 files, 3.9 MB), made by `scripts/build-backdrop-mids.mjs`; rerun it after adding or
replacing a backdrop. No device decodes a full original into an `<img>`.

- Cities: 11 each for sky, night, pixel and relay. Lens and Horizon share sky's city images.
  cologne, copenhagen, istanbul, london, miami, new-york, paris, rio-de-janeiro, rome, sydney, vienna.
- Abstracts: sky 7, night 11, lens 13, horizon 13, pixel 12, relay 17 (`abstract-NN.avif`).
- Horizon regions: america, anatolia, antarctica, australia, europe (`region-name.avif`).
- Shared Generative: 20 (`shared/generative-NN.avif`), 01–12 dark and 13–20 light.
  Pickers put the active scheme first; every family resolves the same shared URL for a Generative id.
- 142 unique full images and 142 thumbnails. Look sets contain sky 38, night 42, lens 44,
  horizon 49, pixel 43 and relay 48 images. Pickers additionally offer four generated scenes.
- New sources (56): aperture-0..12 → lens 01..13; horizon-0..12 → horizon 01..13;
  horizon-region → five regions; night-8..10 → night 09..11; relay-15..16 → relay 16..17;
  bg-1..20 → shared Generative 01..20. All were supplied in October 2026 at 2944×1648.
- Existing 86 AVIFs retain their encoded bytes. Four existing September sources were 1456×816
  and had already been upscaled; Pixel used nearest-neighbour. Their new thumbnails preserve existing framing.
- Home starts at the current look's Istanbul. Onboarding/lock uses Copenhagen, then the look's own
  transition into Home. A Space defaults to a deterministic id-based image in its current look's set.
  Generated scenes are selectable, never automatic defaults. A Space photo remains the upper image layer.
- Choices are device-local catalog ids. Legacy Istanbul maps to catalog Istanbul; legacy Tokyo or an
  unknown kind/id falls back safely. Valid ids temporarily unavailable in a look retain their stored choice.
  No signed/synced Space format is changed. T46's photo/synced-catalog proposal remains separate.
- The former onboarding PNGs/video and the two-id artwork adapter are retired. Existing private derived
  cache rows simply become unused; no database deletion or destructive migration runs at startup.
