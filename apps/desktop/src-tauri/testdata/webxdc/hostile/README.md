# Hostile webxdc fixture

`hostile.xdc` is the zip this folder describes: `index.html`, `probe.js`,
`probe-lib.js`, `style.css`, `manifest.toml`, `icon.png` and `sw.js`, all
**stored** (uncompressed) because the desktop build uses `zip` with
`default-features = false`.

`probe.js` tries every escape listed in design 3.2 and reports each outcome to
the host over `window.parent.postMessage`. The host page
(`apps/desktop/src/dev/webxdcSpike/host.ts`) is the only code that touches the
Tauri bridge; the probe's `tauri_invoke` result is the gate.

Rebuild the `.xdc` after editing a source file:

```powershell
python - <<'PY'
import base64, pathlib, zipfile
root = pathlib.Path("apps/desktop/src-tauri/testdata/webxdc/hostile")
out = root.parent / "hostile.xdc"
names = ["index.html", "probe.js", "probe-lib.js", "style.css", "manifest.toml", "icon.png", "sw.js"]
with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as archive:
    for name in names:
        archive.write(root / name, name)
PY
```

Keep the order above: the unit test reads `index.html`, `probe.js` and
`icon.png` from the generated archive.
