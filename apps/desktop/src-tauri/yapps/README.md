# Bundled official Yapps

Every `.xdc` file in this folder ships inside the app and shows in the composer's Yapps picker
under "Official", with no network fetch. `build.rs` lists the folder at build time, so adding a
sample is a data change: copy its `.xdc` here (built by `npm run catalog` in the official Yapps
repository, `dist/<id>.xdc`) and rebuild.

Current files, built from yappers-official-yapps `3150f09`:

- `checklist.xdc`
- `tictactoe.xdc`
- `watch-together.xdc`
- `poll.xdc`
- `xox-arena.xdc`
- `boncuk.xdc`
- `chess.xdc`
- `whiteboard.xdc`
- `dice.xdc`
- `when.xdc`
- `guess.xdc`
