# Hostile webxdc fixture

`hostile.xdc` is the zip this folder describes: `index.html`, `probe.js`,
`probe-lib.js`, `style.css`, `manifest.toml`, `icon.png`, `sw.js`,
`scripted.svg` and `doctype-bypass.html`. It is
stored (uncompressed) so the fixture bytes stay stable, but the product reader
also accepts deflated entries.

`index.html` carries six static resource hints aimed at the probe harness's
fixed hint port `127.0.0.1:47613`; the served copy must have all of them
neutralised. `probe.js` runs the S0b escape probes and the S2 product probes. It writes every
result into `window.__WEBXDC_PROBE__`; the off-screen harness
(`apps/desktop/e2e/webxdc-probe.mjs`) reads it over CDP. The app runs in the
product raw `wry::WebView` child, and the only messages it sends are the
product bridge's `send-update`, `storage` and `heartbeat`.

Rebuild the `.xdc` after editing a source file:

```powershell
python - <<'PY'
import pathlib, zipfile
root = pathlib.Path("apps/desktop/src-tauri/testdata/webxdc/hostile")
out = root.parent / "hostile.xdc"
names = ["index.html", "probe.js", "probe-lib.js", "style.css", "manifest.toml", "icon.png", "sw.js", "scripted.svg", "doctype-bypass.html"]
with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as archive:
    for name in names:
        archive.write(root / name, name)
PY
```

Keep the order above: the Rust unit test reads `index.html`, `probe.js` and
`icon.png` from the generated archive.
