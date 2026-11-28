# Bundled official Yapps

Every `.xdc` file in this folder ships inside the app and shows in the composer's Yapps picker
under "Official", with no network fetch. `build.rs` lists the folder at build time, so adding a
sample is a data change: copy its `.xdc` here (built by `npm run catalog` in the official Yapps
repository, `dist/<id>.xdc`) and rebuild.

Current files, built from yappers-official-yapps:

- `checklist.xdc` (`b9ba6ca`)
- `tictactoe.xdc` (`3a0a91b`)
- `watch-together.xdc` (`41f8156`)
- `poll.xdc` (`5736a84`)
- `xox-arena.xdc` (`65fc9eb`)
- `boncuk.xdc` (`65fc9eb`)
