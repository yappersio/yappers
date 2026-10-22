# Built-in backdrops (C22; device-local)

The catalog is exactly these 142 images, the only backdrop pictures the app has (owner, 2026-10-22).
Each is one full AVIF (quality 50, 2944x1648) and one 320 px AVIF thumbnail in `thumbs/`. Full images
are lazy URL imports; only thumbnails are eager, and only picker cards and small previews show them.
No image is inlined in the application bundle.

- Sets: `sky` 18, `night` 22, `lens` 13, `horizon` 18, `pixel` 23, `relay` 28, `shared` 20.
  - Cities (sky, night, pixel, relay): cologne, copenhagen, istanbul, london, miami, new-york, paris,
    rio-de-janeiro, rome, sydney, vienna.
  - Abstracts: sky 7, night 11, lens 13, horizon 13, pixel 12, relay 17 (`abstract-NN.avif`).
  - Horizon regions: america, anatolia, antarctica, australia, europe (`region-name.avif`).
  - Shared abstracts: 20 (`shared/generative-NN.avif`), 01-12 dark and 13-20 light.
- Ids are look-independent (`shared/ui/art/catalogModel.ts`): `<set>-<name>` (`sky-istanbul`,
  `night-abstract-03`, `horizon-region-europe`) and `generative-NN`. Every image can be chosen in
  every look. A stored id that no longer exists (an older family-relative id, a removed generated
  scene) falls back to the default; nothing else migrates.
- Defaults: each look's Home shows the catalog image of its website art (`LOOK_DEFAULT_IMAGE`):
  Open Sky light `sky-abstract-01`, dark `sky-abstract-03`; Night Transit `night-new-york`;
  Aperture `lens-abstract-09`; Horizon `horizon-abstract-03`; Pixel `pixel-istanbul`; Relay
  `relay-miami`. A Space without a choice, and a profile without a banner, show a stable image of
  the look's own set picked by its id. Onboarding and the lock screen show the set's Copenhagen.
- Every image has a focal point (`FOCUS` in the model, chosen by eye) that cover crops keep in frame,
  so a phone's portrait crop still shows the subject.
- Full-size backdrops are softened by about 2 CSS px, baked once at decode in the effects worker with
  stretched edges (`catalogBitmap`), never per frame. The Pixel set is never softened
  (`SET_SOFTENED`), in any look. Thumbnails and cards are never softened.
- Cards wider than a thumbnail (dashboard banners) draw the full image at their own device size
  through the header-image cache (`useCatalogBackground`); there are no mid-size derivatives.
- Choices are device-local catalog ids (`hub.space-art.v1`); a profile banner is a catalog key.
