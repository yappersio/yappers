# yappers.io

The Yappers website: one page about the app plus a privacy policy, in English, Turkish,
German, Spanish, French and Brazilian Portuguese. The seven worlds are Relay, Open Sky,
Night Transit, Aperture, Horizon, Pixel City and Threshold; Open Sky, Aperture and Pixel City
have light and dark looks. Relay is the default. The **Theme** button opens a picker, and the
choice re-skins the whole page. The saved preference stays in local storage; page links also
carry the look.

It is a plain static site: hand-written CSS and JavaScript modules, no framework, no runtime
dependencies, no cookies, no analytics and no requests to any other host.

## Layout

```text
build.mjs              one LANGUAGES roster; builds pages, sitemap, sprites.css and _headers
src/i18n/en.json       every string, English (Node 18+, no build packages)
src/i18n/tr.json       Turkish; every available catalog must match the English key set
src/pages/*.html       page templates: index (home), privacy, 404
src/partials/*         shared pieces: head, header, footer, theme picker, icons, the scroll story
src/sprites.mjs        Pixel City and Relay pixel art (from the app's Pixel City pack)
src/boot.js            the one inline script: applies the linked or saved look before first paint
src/_headers           Cloudflare Pages headers template (the CSP gets the boot script's hash)
public/                the deployable site (generated HTML + hand-written assets)
  assets/css/site.css    structure, components, the default tokens, the logo motion
  assets/css/worlds.css  the seven worlds: tokens, furniture, portals
  assets/js/site.js      theme picker, world switch, reveal, scroll story, scenes, pointer details
  assets/js/mesh.js      the hero's peer mesh (canvas 2D)
  assets/js/motion.js    the yappers mark in motion (after the logo set's yappers-motion.js)
  assets/art|mascot|thumbs|fonts|img   optimised art, starling cutouts, OFL fonts
tools/                 asset pipelines and a local server
```

`public/*.html`, `public/assets/css/sprites.css` and `public/_headers` are generated: edit
`src/` and run `node build.mjs`. Everything else under `public/assets` is edited directly. Commit
the generated files too, so `public/` is always deployable as it is.

## Preview locally

```sh
node build.mjs
python tools/serve.py 8080      # serves public/ with the _headers rules (CSP included)
```

Open <http://127.0.0.1:8080/> (English), `/tr/` (Turkish), `/privacy/`, `/tr/privacy/`. Any
other path shows the 404 page. `python -m http.server -d public 8080` also works, without the
headers.

## Deploy (Cloudflare Workers)

The site is the static-assets Worker `yappers` (`wrangler.jsonc`). Workers Builds is connected to
this repository: a push to `main` runs `node build.mjs` and then `npx wrangler deploy`. The
custom domain (yappers.io) is attached only when the owner says the site is ready.

`public/_headers` sets the security headers: a Content-Security-Policy that allows only this
site (scripts: `self` plus the SHA-256 of the inline boot script), `nosniff`, `X-Frame-Options`,
a strict referrer policy, a locked-down Permissions-Policy, COOP/CORP and HSTS, plus cache rules
for fonts and art. If you change `src/boot.js`, rebuild so the hash in the CSP matches.

## yapp.contact link page

The owner's `yapp.contact` domain serves one link card, built by the same `build.mjs` from
`src/pages/contact.html` and the site's own worlds. The code is read from the URL fragment
(`https://yapp.contact/#<code>`), so no server receives it. The page sends no request with it,
stores nothing about it and uses `Referrer-Policy: no-referrer`. It is a second static-assets
Worker with its own headers:

```sh
node build.mjs --contact
npx wrangler deploy --config wrangler.contact.jsonc
```

`output-contact/` is generated with its own `_headers`, `robots.txt` and `404.html`. The main
site's build is unchanged; `node build.mjs` still writes `public/` only.

The build also emits `.well-known/assetlinks.json` (Android App Links, package
`io.yappers.app`) and `.well-known/apple-app-site-association` (iOS Universal Links) from
`src/contact/`. Replace the `TEAMID` in the Apple file's `appID` with the Apple Developer team
ID, and keep the Android release certificate fingerprint in `assetlinks.json` current (include
the Play App Signing certificate too when Play re-signs the upload). Deploy both files with the
page.

## Assets

The art is the owner's (reserved, see the app's ARTWORK-NOTICE.md), prepared from the app repo:

```sh
python tools/prepare_art.py <path-to-iroh-hub> public/assets          # world art, cards, thumbs
python tools/mascot_cutouts.py <iroh-hub>/.design/mascot-and-branding-concepts public/assets/mascot --export
python tools/mascot_variants.py public/assets/mascot                  # Pixel City and Relay starlings
sh tools/prepare_fonts.sh <path-to-iroh-hub>                          # OFL fonts, trimmed
```

They need Pillow (with AVIF), NumPy, SciPy and fontTools. The fonts are Monda, Fira Code, Saira
(stands in for Bahnschrift outside Windows) and Inter (stands in for Segoe UI), all under the SIL
Open Font License (licences next to the files); none declares a Reserved Font Name, so the trimmed
copies keep their names.

## Budgets and behaviour

- The sharper October refresh allows up to 290 KB per large hero (AVIF and WebP) and 145 KB per
  small hero. The full-page background reuses that image, without a low-resolution blur. Other
  worlds' art loads only when a world is chosen; the picker's previews load when it opens.
- Animations are transform and opacity, except the mesh canvas and a few masked radii during a
  world switch. The mesh pauses off screen and in background tabs and lowers its resolution if
  frames run long; decorative loops pause when their section is off screen.
- `prefers-reduced-motion`: no ambient motion, a still frame of the mesh, and a short cross-fade
  instead of the portals.
- Without JavaScript the page reads fully in the Relay world.

## Local visual verification

With the local server running, use an existing Playwright installation (no install or network
download is needed):

```sh
node tools/preview_check.mjs --module <absolute-path-to-playwright/index.mjs> --capture
node tools/preview_check.mjs --module <absolute-path-to-playwright/index.mjs> --header-only --capture
python tools/contrast_check.py output/batch14/preview-results.json output/batch14/header-results.json
node tools/check_languages.mjs --module <absolute-path-to-playwright/index.mjs>
```

The preview script checks rendered node, label and chip boxes in all ten looks, both languages,
at 320, 375, 768, 1024, 1440 and 1920 pixels. It checks the packet clearance masks, the canvas reservations,
the app scenes and both small feature illustrations. It exits with a failure for overlaps,
horizontal overflow, browser errors, cookies or external requests. Captures sample the SVG's
24-second combined cycle, the scenes' 10-second cycle and the hero mesh's delivery/fallback cycle.
The contrast check compares foregrounds against actual text-free screenshot pixels, including
footer hover states, and reports the worst pixel per text element. Results and screenshots stay
under ignored `output/batch14/`. `--quick` checks three looks at two widths; `--contrast-only`
skips the scene sweep. `--header-only` also captures and measures the open native language menu.

All six language catalogs (`en`, `tr`, `de`, `es`, `fr`, `pt-BR`) are included. English stays at `/`, and other languages use their lowercase
path (`/pt-br/` for `pt-BR`). Every available language gets home, privacy and 404 pages, a native
HTML language picker, hreflang alternates and sitemap entries. The language check temporarily
copies English into missing catalogs, verifies the build and native picker, then removes only
those fixtures and their generated pages in `finally`. The 404 pages stay out of the sitemap.

## Before launch

- Download buttons point to <https://github.com/yappersio/yappers/releases/latest> for Windows,
  Linux and experimental Android builds; availability depends on the release assets. Mac and
  iPhone remain in the works. No live release check was made for this offline refresh.
- contact@yappers.io and security@yappers.io must be live.
- App claims were checked against iroh-hub revision `4701bb43f`: regional relays and pkarr,
  relay-only DHT address publication, sealed short-code DHT records, n0 relay fallback, mobile
  wake-up push and Private/Standard modes. Re-read the policy whenever these change.

## November polish verification

`node tools/preview_check.mjs --module <playwright/index.mjs> --reduced-motion` repeats
all ten looks at all six widths with reduced motion. Add `--world threshold` to check just
that look after an art or layout adjustment. `--contrast-only --capture` includes
the privacy benefits and open theme picker. Captures remain under ignored `output/`;
before/after reviews for this change are in `output/polish-2026-11-03/`.

Threshold uses the desktop pack internally named `terminal`, displayed as **Threshold**.
Its black/white/grey palette comes from `styles/tokens/looks/terminal-dark.css` and
`styles/tokens/experiences/terminal.css`; the custom grid font, one-bit logo and deterministic
planet renderer come from `shared/experiences/terminal/`. To refresh the site assets:

```sh
node tools/prepare_threshold.mjs <iroh-hub-worktree>
```

The generator reads only desktop theme/art sources. It needs Node 24's TypeScript stripping;
the ordinary site build still has no dependencies and needs no asset-generation step.

`node tools/check_motion.mjs --module <playwright/index.mjs>` checks live reduced-motion
changes and restoration, SVG offscreen pausing, scene playback and the responsive story in
Relay, Open Sky and Threshold, in English and Turkish. On phones and tablets the diagram
shows a complete overview; with reduced motion the explanation reads as a compact article.

## Invite and architecture copy checks

Use `--widths 375,768,1440` with `tools/preview_check.mjs` to focus the viewport sweep.
The checker includes the invite card and the architecture points in rendered geometry and
contrast captures. For contrast at those three widths, add `--contrast-only --capture` and
run `python tools/contrast_check.py output/batch14/contrast-results.json` afterward.

The invite illustration uses a localized label and QR icon, with no example web endpoint.
The architecture copy describes sync between online devices and history held by members;
it does not promise that device-local settings such as appearance sync to other devices.

`--copy-only --capture --widths 375,768,1440` captures just the invite card and the new
architecture points for focused follow-up measurements. Decorative avatar artwork is
excluded from text contrast; the invite label and all explanatory text remain measured.

## Notched border verification

`public/assets/css/notches.css` owns structural notches. The parent clips the silhouette;
one continuous polygon paints the inset perimeter. The diagonal inset uses the same normal
width as the straight sides. Filled buttons share the silhouette without an added outline;
keyboard focus uses that same perimeter. Other looks and help retain their native corners.

```sh
node tools/check_corners.mjs --module <absolute-path-to-playwright/index.mjs>
python tools/check_corner_pixels.py
```

The audit visits home, the picker, privacy and 404 in every look, plus both help appearances,
in English and Turkish at 375, 768, 1440 and 1920 px, DPR 1 and 2. It inventories clipped
elements, checks the border geometry and captures actual, hover and keyboard-focus corners.
Opaque white/black diagnostic paints isolate raster coverage from the surrounding artwork;
the pixel check checks connectivity and integrated stroke width. Raw crops, exact-pixel
nearest-neighbour zooms and contact sheets stay in ignored `output/corner-audit-2026-11-03/`.

## Shareable looks, text and preview frames

Page URLs accept `experience` using the picker/boot family names: `relay`, `sky`, `night`,
`lens`, `horizon`, `pixel`, `threshold`. Add `mode=dark` for a dual look's dark variant;
omitting mode means light for Sky, Aperture and Pixel City. Single-mode looks remain dark.
An explicit query wins over storage. Unknown values fall back to Relay. Picking a look uses
`history.replaceState`, preserves other query values and the hash, and never reloads the page.
Local page links, language links, help/search links and English help aliases carry the look.
Help retains its separate light/dark reading preference. The site policy describes URL values
being sent with page requests; it no longer says that a shared look never leaves the device.

The wordmark symbol owns its stroke padding. Every use starts at an unshifted `(0, 0)`
viewport, avoiding the double viewBox offset that cut its last letter and descender. Threshold
preview frames use actual borders above child surfaces, with a single sidebar divider; the
reference is the desktop `styles/skins/shell-terminal.css`, its terminal palette, and
`shared/experiences/terminal/PreviewArt.tsx`. Inset-only Horizon window rims were corrected too.

```sh
python tools/serve.py 8083
node tools/check_theme_links.mjs --module <playwright/index.mjs>
node tools/check_type_frames.mjs --module <playwright/index.mjs> --port 8083
python tools/check_wordmark_pixels.py
```

The type/frame audit covers all ten looks, EN/TR, 375/768/1440/1920 px and DPR 1/2, plus both
help appearances. It checks stroked SVG bounds, marketing text ink against clipping ancestors,
whole preview frames, unread-badge contrast, and scene backdrops. Wordmark pixel probes compare
the viewport boundary with and without clipping; interior browser rasterization differences
are retained as diagnostics. All before/after images and reports are ignored under
`output/theme-text-threshold-2026-11-03/`. The preview server's connection queue supports
parallel captures. `preview_check.mjs` also accepts `--port`, `--report`, and
`--contrast-region <selector> --region-name <name> --open-picker` for focused recaptures.
