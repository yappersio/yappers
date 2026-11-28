# Yapper sticker pack generator

Generates the bundled `apps/desktop/src/assets/stickers/yappers-mascot/` pack (CC0-1.0, original art drawn in code with Pillow).

- `python build.py` rebuilds every sticker into the current folder; `python build.py hi lol` rebuilds some; `python build.py --preview` remakes the preview sheets.
- Output files use underscores (`this_is_fine.webp`); the app's pack folder uses hyphens (`this-is-fine.webp`) and its own `pack.json` (titles per language, emoji lists).
- Spec: animated WebP 320×320, transparent, ≤450 KB, ~2 s loop.
