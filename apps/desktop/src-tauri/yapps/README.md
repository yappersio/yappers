# Bundled official Yapps

Every `.xdc` file in this folder ships inside the app and shows in the composer's Yapps picker
under "Official", with no network fetch. `build.rs` lists the folder at build time, so adding a
sample is a data change: copy its `.xdc` here (built by `npm run catalog` in the official Yapps
repository, `dist/<id>.xdc`) and rebuild.

Current files, built from yappers-official-yapps:

- `checklist.xdc` (`6dc8fd4`)
- `tictactoe.xdc` (`6dc8fd4`)
- `watch-together.xdc` (`6dc8fd4`)
- `poll.xdc` (`6dc8fd4`)
- `xox-arena.xdc` (`6dc8fd4`)
- `boncuk.xdc` (`6dc8fd4`)
