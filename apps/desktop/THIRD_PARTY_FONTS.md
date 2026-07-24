# Desktop Font Provenance

Retrieved 2026-07-24 from the versioned Google Fonts static asset service.
Font binaries are stored unchanged. Both families use the SIL Open Font
License 1.1; corresponding license texts are committed beside the assets with
trailing whitespace normalized.

| Local file | Upstream | SHA-256 |
| --- | --- | --- |
| `monda-latin.woff2` | `https://fonts.gstatic.com/s/monda/v19/TK3tWkYFABsmjsphPho.woff2` | `A4FB4459C45DFF089FCBD84E119EE5AC8FB200FB4B0A86CC5AB4F7690F187173` |
| `monda-latin-ext.woff2` | `https://fonts.gstatic.com/s/monda/v19/TK3tWkYFABsmjspvPho7vA.woff2` | `6E96B3484F047D9E12FA151A07D52E1E6DFB6BF189280EA58DE3C4F93C13143E` |
| `fira-code-latin.woff2` | `https://fonts.gstatic.com/s/firacode/v27/uU9NCBsR6Z2vfE9aq3bh3dSD.woff2` | `771BF4B79A97FC005D12866168BD39D868A9DD3D5903008FE8B796723C8A56F4` |
| `fira-code-latin-ext.woff2` | `https://fonts.gstatic.com/s/firacode/v27/uU9NCBsR6Z2vfE9aq3bh09SDulI.woff2` | `801677342D1191C5E964719BBCB5834F5DA3C39A00E1E1501F450B1379FCC116` |

Upstream family metadata and OFL sources:

- `https://github.com/google/fonts/tree/main/ofl/monda`
- `https://github.com/google/fonts/tree/main/ofl/firacode`

The paired Latin and Latin Extended subsets cover English and Turkish glyphs,
including `ÇĞİÖŞÜçğıöşü`. Playwright fixtures exercise those characters and
long English labels. No runtime font request leaves the application.
