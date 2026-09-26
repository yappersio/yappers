// Pixel City's empty-state art (design-system 4.5, 11.8): one small pixel
// scene per family, on 24 x 24 cells in the city's sky, drawn edge to edge
// at the size (48, 96 or 200 px): an empty lot with a crane, two sprites on
// a bench, a door with a mailbox, a clear sky with one cloud, a mail
// carrier walking, a computer beside an empty desk, a closed shop shutter.
// No words; the night look draws the same scenes under the night sky.

import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_FAMILY, EMPTY_ART_PX, type EmptyArtFamily } from "../../../ui/art/emptyArtKinds";
import { isPixelLook, type PixelLook } from "../palettes";
import { PixelGrid, gridSvg, skyStops, type Sprite } from "./pixelArt";
import { avatarSprite } from "./renderAvatar";
import { CLOUD_ROWS, CRANE, DOOR } from "./sprites";

const CELLS = 24;
const HORIZON = 18;

const SKY: Readonly<Record<PixelLook, ReadonlyArray<readonly [number, string]>>> = {
  "pixel-light": [
    [0, "#93c1ea"],
    [7, "#c3ddf3"],
    [13, "#e2eef9"],
  ],
  "pixel-dark": [
    [0, "#0c1a33"],
    [7, "#11264a"],
    [13, "#183563"],
  ],
};

const GROUND: Readonly<Record<PixelLook, { top: string; deep: string; cloud: Sprite["palette"] }>> = {
  "pixel-light": { top: "#e8d9b8", deep: "#cdb382", cloud: { H: "#fffdf0", C: "#fbefcc", S: "#c9ddee" } },
  "pixel-dark": { top: "#163a55", deep: "#0f2c42", cloud: { H: "#aebfcc", C: "#7f95a5", S: "#3f5a6d" } },
};

/** The two people of the scenes: fixed seeds, so the pictures never change (a stamp skips their tiles). */
const PEOPLE = ["pixel-empty-a", "pixel-empty-b"] as const;

function scene(look: PixelLook, family: EmptyArtFamily): PixelGrid {
  const grid = new PixelGrid(CELLS, CELLS);
  const ground = GROUND[look];
  skyStops(grid, SKY[look], HORIZON);
  grid.band(HORIZON, CELLS, ground.top);
  grid.band(HORIZON + 3, CELLS, ground.deep);
  grid.dither(HORIZON + 3, ground.top, ground.deep);
  switch (family) {
    case "place": {
      grid.sprite(CRANE, 7, HORIZON - 14);
      for (let x = 1; x < CELLS - 1; x += 3) grid.rect(x, HORIZON - 2, 2, 1, "#c8442b");
      grid.rect(0, HORIZON - 1, CELLS, 1, "#56697a");
      break;
    }
    case "start": {
      grid.rect(3, HORIZON - 3, 18, 1, "#9c4029");
      grid.rect(4, HORIZON - 2, 1, 2, "#6b4a33");
      grid.rect(19, HORIZON - 2, 1, 2, "#6b4a33");
      grid.sprite(avatarSprite(PEOPLE[0], look), 0, HORIZON - 14);
      grid.sprite(avatarSprite(PEOPLE[1], look), 12, HORIZON - 14);
      break;
    }
    case "people": {
      grid.sprite(DOOR, 3, HORIZON - 13);
      grid.rect(17, HORIZON - 9, 5, 4, "#c8442b");
      grid.rect(17, HORIZON - 9, 5, 1, "#9b2d1a");
      grid.rect(18, HORIZON - 7, 3, 1, "#0d2130");
      grid.rect(19, HORIZON - 5, 1, 5, "#56697a");
      break;
    }
    case "nothing": {
      grid.sprite({ rows: CLOUD_ROWS.b, palette: ground.cloud }, 5, 5);
      break;
    }
    case "waiting": {
      for (let x = 1; x < CELLS; x += 3) grid.set(x, HORIZON + 1, "#8e9aa5");
      grid.sprite(avatarSprite(PEOPLE[0], look), 6, HORIZON - 12);
      grid.rect(15, HORIZON - 4, 4, 3, "#c9861d");
      grid.rect(15, HORIZON - 4, 4, 1, "#8a5200");
      break;
    }
    case "devices": {
      grid.rect(2, HORIZON - 9, 9, 7, "#193040");
      grid.rect(3, HORIZON - 8, 7, 5, "#63a2dc");
      grid.rect(5, HORIZON - 2, 3, 1, "#56697a");
      grid.rect(1, HORIZON - 1, 11, 1, "#6b4a33");
      grid.rect(13, HORIZON - 1, 10, 1, "#6b4a33");
      grid.rect(14, HORIZON, 1, 3, "#6b4a33");
      grid.rect(21, HORIZON, 1, 3, "#6b4a33");
      break;
    }
    case "trouble": {
      grid.rect(3, HORIZON - 14, 18, 14, "#e6ddc6");
      grid.rect(3, HORIZON - 14, 18, 2, "#c8442b");
      for (let y = HORIZON - 10; y < HORIZON; y += 1) grid.rect(5, y, 14, 1, y % 2 === 0 ? "#8e9aa5" : "#56697a");
      grid.rect(11, HORIZON - 3, 2, 1, "#0d2130");
      break;
    }
  }
  return grid;
}

export function renderEmpty(kind: EmptyArtKind, look: LookId, size: "inline" | "panel" | "page"): string {
  const px = EMPTY_ART_PX[size];
  return gridSvg(scene(isPixelLook(look) ? look : "pixel-light", EMPTY_ART_FAMILY[kind]), px, px);
}
