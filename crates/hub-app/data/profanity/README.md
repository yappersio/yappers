# Built-in word lists (T37)

The presets a Space's word filter (T34) can switch on. The files are the upstream lists, unmodified; the filter
applies the exclusions below in code. They are not synced: a Space rule only turns a preset on.

| File | Source | Licence | Attribution |
|---|---|---|---|
| `en-ldnoobw.txt` | [LDNOOBW](https://github.com/LDNOOBW/List-of-Dirty-Naughty-Obscene-and-Otherwise-Bad-Words), file `en`, commit `5faf2ba42d7b1c0977169ec3611df25a3c08eb13` | CC BY 4.0 (`LICENSE-CC-BY-4.0.txt`) | © 2012-2020 Shutterstock, Inc. |
| `tr-ldnoobw.txt` | the same repository, file `tr` | CC BY 4.0 | © 2012-2020 Shutterstock, Inc. |
| `tr-ooguz.txt` | [turkce-kufur-karaliste](https://github.com/ooguz/turkce-kufur-karaliste), file `karaliste.txt`, commit `56962ae66c3160871e1b9a4ba70f94c90e5a64e5` | CC BY-SA 4.0 (`LICENSE-CC-BY-SA-4.0.txt`) | ooguz |

Downloaded once on 2026-09-30 (owner-approved). The app credits both in Settings > About.

## Exclusions
The filter folds case and diacritics and matches whole words, so a short entry that is also an everyday word would
catch innocent messages, in the other language too. These entries are skipped:
- Turkish: `am` (English "I am"), `ana` ("main", "mother"), `mal` ("goods"), `ag` ("ağ", network), `cim` ("çim",
  grass), `pic` (English "pic"), `oc`, `oç` and `OÇ` (English "OC"), `emi`, `sie`, `cif`, `amm` (a hesitation).
  Also the entries that folding `ı` to `i` turns into everyday words: `siki` ("sıkı"), `sikti` ("sıktı"), `sikip`
  ("sıkıp"), `sikici` ("sıkıcı", boring), `cikar` ("çıkar"); the family words `anam`, `anan`, `anana`, `anasi`;
  `yaram` ("my wound"), `meme` (English "meme") and `allah`.
- English: `xx` (kisses), `nsfw` (a content tag), `suck`, `sex`, `sexy`, `scat`, `tit`, `butt`.
An admin can still add any of them to the Space's own list.
