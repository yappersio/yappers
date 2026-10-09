# Desktop Font Provenance

Retrieved 2026-07-24 from the versioned Google Fonts static asset service.
Saira and Inter were retrieved 2026-10-09 the same way, as variable fonts
limited to the axes the app uses (Saira width 75-100 %, weight 300-700; Inter
weight 300-700). Font binaries are stored unchanged. All families use the SIL
Open Font License 1.1; corresponding license texts are committed beside the
assets with trailing whitespace normalized.

| Local file | Upstream | SHA-256 |
| --- | --- | --- |
| `monda-latin.woff2` | `https://fonts.gstatic.com/s/monda/v19/TK3tWkYFABsmjsphPho.woff2` | `A4FB4459C45DFF089FCBD84E119EE5AC8FB200FB4B0A86CC5AB4F7690F187173` |
| `monda-latin-ext.woff2` | `https://fonts.gstatic.com/s/monda/v19/TK3tWkYFABsmjspvPho7vA.woff2` | `6E96B3484F047D9E12FA151A07D52E1E6DFB6BF189280EA58DE3C4F93C13143E` |
| `fira-code-latin.woff2` | `https://fonts.gstatic.com/s/firacode/v27/uU9NCBsR6Z2vfE9aq3bh3dSD.woff2` | `771BF4B79A97FC005D12866168BD39D868A9DD3D5903008FE8B796723C8A56F4` |
| `fira-code-latin-ext.woff2` | `https://fonts.gstatic.com/s/firacode/v27/uU9NCBsR6Z2vfE9aq3bh09SDulI.woff2` | `801677342D1191C5E964719BBCB5834F5DA3C39A00E1E1501F450B1379FCC116` |
| `saira-latin.woff2` | `https://fonts.gstatic.com/s/saira/v23/memwYa2wxmKQyNknTZM.woff2` | `D5F1EE1CE85A2F6611D76BCD98738132F4706B099DC167F02C2093A1EC5EB975` |
| `saira-latin-ext.woff2` | `https://fonts.gstatic.com/s/saira/v23/memwYa2wxmKQyNkpTZMtUw.woff2` | `B2494ED8940883147AEB981EF31DEE4B00B366DAEFC2CC4E2AC5720CE44879A8` |
| `inter-latin.woff2` | `https://fonts.gstatic.com/s/inter/v20/UcCo3FwrK3iLTcviYwY.woff2` | `2C295D99E26DCF357D4D01BCF270FD6924B600C9A13DD8C363EF114F4C6976FA` |
| `inter-latin-ext.woff2` | `https://fonts.gstatic.com/s/inter/v20/UcCo3FwrK3iLTcvsYwYL8g.woff2` | `5E6D4FE9D9F4BFF8B2A2469D25AB19576BB85331E22C6ED51398E16F95D56A9C` |

Upstream family metadata and OFL sources:

- `https://github.com/google/fonts/tree/main/ofl/monda`
- `https://github.com/google/fonts/tree/main/ofl/firacode`
- `https://github.com/google/fonts/tree/main/ofl/saira`
- `https://github.com/google/fonts/tree/main/ofl/inter`

The paired Latin and Latin Extended subsets cover English and Turkish glyphs,
including `ÇĞİÖŞÜçğıöşü`. Playwright fixtures exercise those characters and
long English labels. No runtime font request leaves the application.

Saira and Inter replace Windows-only faces where those are absent (Android,
macOS, Linux): Saira backs "Hub Bahnschrift" after `local("Bahnschrift")`, and
Inter follows the Segoe UI entries of each UI stack, so Windows never loads
either.
