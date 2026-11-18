# Hostile webxdc fixture

`hostile.xdc` is the zip this folder describes: `index.html`, `probe.js`,
`probe-lib.js`, `style.css`, `manifest.toml`, `icon.png` and `sw.js`, all
**stored** (uncompressed) because the desktop build uses `zip` with
`default-features = false`.

`probe.js` tries every escape listed in note 33 section 8.4 and reports each
outcome to the host over wry's `window.ipc.postMessage` bridge, with the three
closed kinds `result`, `done` and `storage`. The app runs in a raw
`wry::WebView` child that Tauri never builds; the host page
(`apps/desktop/src/dev/webxdcSpike/host.ts`) only places and hides that native
view. The probes `tauri_invoke`, `main_ipc`, `main_dom` and the zero-connection
sink are the gates.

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
