# Fantasy icons: attribution

The 254 icons in this library come from [game-icons.net](https://game-icons.net). They are
licensed under Creative Commons Attribution 3.0 (CC BY 3.0, https://creativecommons.org/licenses/by/3.0/).
`LICENSE.txt` is the notice that ships with the set. Please keep the credit
"Icons made by {artist}": the About screen lists the artists (`credits.ts`).

## Changes

The shapes are the artists' own, unchanged. Each icon lost its black background square, and
its foreground is filled with the current text colour (`currentColor`) instead of white, so
the icon takes the colour of the place it sits in.

## Artists

| Artist | Icons | Page (as the set lists it) |
| --- | --- | --- |
| Lorc | 114 | http://lorcblog.blogspot.com |
| Delapouite | 107 | http://delapouite.com |
| Skoll | 15 |  |
| Caro Asercion | 7 |  |
| Kier Heyl | 2 |  |
| Aussiesim | 1 |  |
| Carl Olsen | 1 | https://twitter.com/unstoppableCarl |
| Cathelineau | 1 |  |
| DarkZaitzev | 1 | http://darkzaitzev.deviantart.com |
| Lord Berandas | 1 | http://berandas.deviantart.com |
| Sbed | 1 | http://opengameart.org/content/95-game-icons |
| SeregaCthtuf | 1 |  |
| Willdabeast | 1 | http://wjbstories.blogspot.com |
| Zajkonur | 1 |  |

## Maintaining the list

`curated.json` lists the chosen icons: the source file in the set, the id, the category, the
name and the search words (English, then Turkish without diacritics). To change the library,
edit it and run `node scripts/build-game-icons.mjs --src <the set's "icons" folder>` in
`apps/desktop`. The script rewrites `icons.ts`, `credits.ts`, this file, `LICENSE.txt`
and the contact sheet `docs/design/icons/game-icons-sheet.html`.

Categories: Roles and ranks, Magic, Creatures, Nature, Objects, Music and play, Craft and tech, Places, Food and fun.
