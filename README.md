# yappers.io

The Yappers website: one page about the app plus a privacy policy, in English and Turkish, in the
app's six worlds (Relay, Open Sky, Night Transit, Aperture, Horizon, Pixel City; Open Sky, Aperture
and Pixel City in light and dark). Relay is the default; the **Theme** button in the header opens a
picker, and the choice re-skins the whole page (type, colour, textures, art, the logo and mascot,
dividers, buttons, motion) with that world's own transition. The choice is kept in the browser's
local storage only.

It is a plain static site: hand-written CSS and JavaScript modules, no framework, no runtime
dependencies, no cookies, no analytics and no requests to any other host.

## Layout

```text
build.mjs              builds public/*.html, sprites.css and _headers (Node 18+, no packages)
src/i18n/en.json       every string, English
src/i18n/tr.json       every string, Turkish (build fails if the two key sets differ)
src/pages/*.html       page templates: index (home), privacy, 404
src/partials/*         shared pieces: head, header, footer, theme picker, icons, the scroll story
src/sprites.mjs        Pixel City and Relay pixel art (from the app's Pixel City pack)
src/boot.js            the one inline script: applies the saved world before first paint
src/_headers           Cloudflare Pages headers template (the CSP gets the boot script's hash)
public/                the deployable site (generated HTML + hand-written assets)
  assets/css/site.css    structure, components, the default tokens, the logo motion
  assets/css/worlds.css  the six worlds: tokens, furniture, portals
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

## Deploy (Cloudflare Pages)

- **Git integration:** framework preset *None*, build command `node build.mjs` (or empty, since
  `public/` is committed), build output directory `public`.
- **Direct upload:** `npx wrangler pages deploy public --project-name <project>` from a machine
  that has Wrangler.

`public/_headers` sets the security headers: a Content-Security-Policy that allows only this
site (scripts: `self` plus the SHA-256 of the inline boot script), `nosniff`, `X-Frame-Options`,
a strict referrer policy, a locked-down Permissions-Policy, COOP/CORP and HSTS, plus cache rules
for fonts and art. If you change `src/boot.js`, rebuild so the hash in the CSP matches.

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

- First load of the home page: about 250 KB over the wire on Windows (fonts come from the system
  there), about 360 KB elsewhere; the hero picture is the largest file (100-145 KB AVIF). Other
  worlds' art loads only when a world is chosen; the picker's previews load when it opens.
- Animations are transform and opacity, except the mesh canvas and a few masked radii during a
  world switch. The mesh pauses off screen and in background tabs and lowers its resolution if
  frames run long; decorative loops pause when their section is off screen.
- `prefers-reduced-motion`: no ambient motion, a still frame of the mesh, and a short cross-fade
  instead of the portals.
- Without JavaScript the page reads fully in the Relay world.

## Placeholders to confirm before launch

- Download buttons point to <https://github.com/yappersio/yappers/releases/latest> for Windows and
  Linux; macOS and Android say *coming soon*. Update `src/pages/index.html` when releases exist.
- contact@yappers.io and security@yappers.io must be live.
- The privacy policy describes Cloudflare as the host and the app's relays, mailbox and pkarr
  discovery as they are in the alpha: only the project's own server (relay1.yappers.io), with
  users free to add their own relays and mailbox in Settings. Re-read it whenever that changes.
