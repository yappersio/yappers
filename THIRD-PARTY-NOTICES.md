# Third-party notices

Yappers includes third-party material under its own licenses. Their notices are
kept next to the material:

| Material | Notice |
| --- | --- |
| Fonts (SIL Open Font License) | `apps/desktop/THIRD_PARTY_FONTS.md` |
| Animated Noto Emoji (CC BY 4.0) and Fluent Emoji (MIT) sticker packs | `apps/desktop/THIRD_PARTY_STICKERS.md` |
| Twemoji artwork (CC BY 4.0) and emoji data | `apps/desktop/src/shared/emoji/EMOJI-NOTICES.txt` |
| game-icons.net icons (CC BY 3.0) | `apps/desktop/src/shared/ui/icons/game/LICENSE.txt` |
| WebGPU globe code (MIT) | `apps/desktop/src/features/devices/globe/webgpu/LICENSE.vgpu` |
| Profanity word lists (CC BY 4.0, CC BY-SA 4.0) | `crates/hub-app/data/profanity/` |
| Sample Yapps (MIT) | `apps/webxdc-samples/*/LICENSE` |
| iroh-blobs, patched copy (MIT or Apache-2.0) | `vendor/iroh-blobs/LICENSE-MIT`, `vendor/iroh-blobs/LICENSE-APACHE` |
| Published RFC and Argon2 test vectors | `testdata/NOTICE.md` |

Rust and npm dependencies are pinned in `Cargo.lock` and
`apps/desktop/package-lock.json`. `scripts/public-notices.py` lists their
licenses from the installed dependency trees, and `deny.toml` checks that they
are compatible with AGPL-3.0-only.
