import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { DefaultSound, SpaceSound } from "../../bridge/soundboardBridge";
import { I18nProvider, useI18n } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, type MarkupNode } from "../../test/markup";
import { DEFAULT_SOUND_PACK } from "./defaultPack";
import { PadGrid, padName } from "./SoundboardPanel";
import { defaultTiles, padSlots, PAD_BANK_ROWS, PAD_COLUMNS, spaceTiles, type SoundTile } from "./soundboardModel";
import type { SoundboardActions } from "./useSoundboard";

const SPACE = "1".repeat(64);
const DEFAULT_SOUNDS: DefaultSound[] = DEFAULT_SOUND_PACK.map((entry) => ({
  id: entry.id,
  key: entry.key,
  emoji: entry.emoji,
  durationMs: 1_000,
  available: true,
}));
const spaceSound = (index: number): SpaceSound => ({
  soundId: String(index).repeat(64),
  name: `Sound ${index}`,
  emoji: null,
  durationMs: 1_000,
  bytes: 1_000,
  uploaderAccountId: "5".repeat(64),
  createdAtMs: 0,
  available: true,
});

const noop = () => undefined;
const actions: SoundboardActions = {
  press: noop,
  preview: noop,
  stopPreview: async () => undefined,
  toggleFavourite: noop,
  setMuted: noop,
  setGain: noop,
  setPeer: noop,
};

type Live = { playingKey?: string | null; coolingDown?: boolean; cooldownKey?: string | null; waitSeconds?: number };
type Mark = { fromMs: number; untilMs: number };

function Grid({ tiles, minPads, addable, live = {}, playMark = null, coolMark = null, addLabel, onAdd }: {
  tiles: readonly SoundTile[];
  minPads?: number;
  addable?: number;
  live?: Live;
  playMark?: Mark | null;
  coolMark?: Mark | null;
  addLabel?: string;
  onAdd?(): void;
}) {
  const { messages } = useI18n();
  return (
    <PadGrid slots={padSlots(tiles, PAD_COLUMNS, { minPads, addable })}
      live={{ fetching: new Set(), playingKey: live.playingKey ?? null, coolingDown: live.coolingDown ?? false, previewingKey: null }}
      playMark={playMark} coolMark={coolMark} waitSeconds={live.waitSeconds ?? 0} cooldownKey={live.cooldownKey ?? null}
      text={messages.voice.soundboard} actions={actions} addLabel={addLabel} onAdd={onAdd} />
  );
}

function render(element: React.ReactElement, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>{element}</I18nProvider>,
  );
}

function all(node: MarkupNode, test: (node: MarkupNode) => boolean, out: MarkupNode[] = []): MarkupNode[] {
  if (test(node)) out.push(node);
  for (const child of node.children) all(child, test, out);
  return out;
}

/** The bank's cells, in order: each pad and each plain empty place. */
function pads(html: string): MarkupNode[] {
  const root = parseMarkup(html);
  const grid = all(root, (node) => node.attrs.role === "group")[0];
  expect(grid).toBeDefined();
  return grid!.children.filter((child) => child.tag !== "#text");
}

const kind = (pad: MarkupNode) => pad.attrs["data-kind"];
const padButton = (pad: MarkupNode) => all(pad, (node) => node.attrs["data-soundboard-pad"] !== undefined)[0]!;
const focusStops = (html: string) =>
  all(parseMarkup(html), (node) => node.attrs["data-soundboard-pad"] !== undefined && node.attrs.tabindex === "0");

const defaults = defaultTiles(DEFAULT_SOUNDS, []);
const own = spaceTiles(SPACE, [spaceSound(2), spaceSound(3), spaceSound(4)], []);
const BANK = PAD_COLUMNS * PAD_BANK_ROWS;

describe("the soundboard's pad bank", () => {
  it("fills the default pack's last row with plain empty pads, four across", () => {
    const cells = pads(render(<Grid tiles={defaults} />));
    expect(cells).toHaveLength(16);
    expect(cells.slice(0, 14).every((pad) => kind(pad) === "sound")).toBe(true);
    expect(cells.slice(14).map(kind)).toEqual(["blank", "blank"]);
    expect(cells[14]!.attrs["aria-hidden"]).toBe("true");
  });

  it("is one tab stop: only the first pad is in the tab order", () => {
    const stops = focusStops(render(<Grid tiles={defaults} />));
    expect(stops).toHaveLength(1);
    expect(stops[0]!.attrs["aria-label"]).toBe("Play Airhorn");
  });

  it("names each pad for playing it and keeps the star and the preview out of the tab order", () => {
    const html = render(<Grid tiles={defaults} />);
    expect(byRole(html, "group", "Sounds")).not.toBeNull();
    expect(byRole(html, "button", "Play Rimshot")).not.toBeNull();
    expect(byRole(html, "button", "Add Rimshot to favourites")?.attrs.tabindex).toBe("-1");
    expect(byRole(html, "button", "Preview Rimshot")?.attrs.tabindex).toBe("-1");
  });

  it("gives a manager's own pack a 4 x 4 bank whose empty pads add a sound", () => {
    const cells = pads(render(<Grid tiles={own} minPads={BANK} addable={45} onAdd={noop} />));
    expect(cells).toHaveLength(16);
    expect(cells.slice(0, 3).every((pad) => kind(pad) === "sound")).toBe(true);
    expect(cells.slice(3).every((pad) => kind(pad) === "add")).toBe(true);
    const add = padButton(cells[3]!);
    expect(add.attrs["aria-label"]).toBe("Add sound");
    expect(add.attrs["aria-haspopup"]).toBe("dialog");
    expect(add.attrs.tabindex).toBe("-1");
  });

  it("gives everyone else plain empty pads, and no way to add", () => {
    const html = render(<Grid tiles={own} />);
    expect(pads(html).map(kind)).toEqual(["sound", "sound", "sound", "blank"]);
    expect(byRole(html, "button", "Add sound")).toBeNull();
  });

  it("names the add pad in Turkish", () => {
    const html = render(<Grid tiles={[]} minPads={BANK} addable={48} onAdd={noop} />, "tr");
    const cells = pads(html);
    expect(cells.every((pad) => kind(pad) === "add")).toBe(true);
    expect(padButton(cells[0]!).attrs["aria-label"]).toBe("Ses ekle");
  });

  it("lights the playing pad and runs its meter from where the play stands", () => {
    const now = Date.now();
    const cells = pads(render(<Grid tiles={defaults} live={{ playingKey: "default:1" }}
      playMark={{ fromMs: now - 200, untilMs: now + 5_000 }} />));
    expect(cells[0]!.attrs["data-state"]).toBe("playing");
    expect(padButton(cells[0]!).attrs["aria-description"]).toBe("Playing");
    const meter = all(cells[0]!, (node) => node.attrs["data-kind"] === "play");
    expect(meter).toHaveLength(1);
    expect(meter[0]!.attrs.style).toContain("--pad-meter-length:5200ms");
    expect(all(cells[1]!, (node) => node.attrs["data-kind"] === "play")).toHaveLength(0);
  });

  it("shows the cooldown on every pad, and the wait on the refused one", () => {
    const now = Date.now();
    const cells = pads(render(<Grid tiles={defaults} live={{ coolingDown: true, cooldownKey: "default:2", waitSeconds: 3 }}
      coolMark={{ fromMs: now, untilMs: now + 3_000 }} />));
    expect(cells[0]!.attrs["data-state"]).toBe("cooldown");
    expect(all(cells[0]!, (node) => node.attrs["data-kind"] === "cool")).toHaveLength(1);
    expect(cells[1]!.attrs["data-wait"]).toBe("true");
    expect(padButton(cells[1]!).attrs["aria-description"]).toBe("Wait 3s");
    expect(cells[0]!.attrs["data-wait"]).toBeUndefined();
  });

  it("marks a starred pad and names its star for taking it out of the favourites", () => {
    const starred = defaultTiles(DEFAULT_SOUNDS, [{ kind: "default", id: 3 }]);
    const html = render(<Grid tiles={starred} />);
    expect(pads(html)[2]!.attrs["data-favourite"]).toBe("true");
    expect(byRole(html, "button", "Remove Sad trombone from favourites")?.attrs["aria-pressed"]).toBe("true");
  });

  it("says why a pad does not play, in its description", () => {
    const unshipped = defaultTiles([{ ...DEFAULT_SOUNDS[0]!, available: false }], []);
    const cells = pads(render(<Grid tiles={unshipped} />));
    expect(cells[0]!.attrs["data-state"]).toBe("comingSoon");
    expect(padButton(cells[0]!).attrs["aria-disabled"]).toBe("true");
    expect(padButton(cells[0]!).attrs["aria-description"]).toBe("Coming soon");
  });

  it("names the add pads for the place a new sound goes to", () => {
    const html = render(<Grid tiles={own} minPads={BANK} addable={45} addLabel="Add a sound to Tokyo Crew" onAdd={noop} />);
    expect(padButton(pads(html)[3]!).attrs["aria-label"]).toBe("Add a sound to Tokyo Crew");
  });
});

describe("a pad's name", () => {
  it("never breaks at its hyphens", () => {
    expect(padName("beni-sen-mi-sikayet")).toBe("beni\u2011sen\u2011mi\u2011sikayet");
    expect(padName("Train doors")).toBe("Train doors");
  });
});

describe("the soundboard's ownership copy", () => {
  function Copy({ place }: { place: string }) {
    const { messages } = useI18n();
    const text = messages.voice.soundboard;
    return <p>{[text.sharedIn(place), text.addingTo(place), text.addTo(place), text.favouritesHint].join("|")}</p>;
  }

  it("says a Space's pack is shared with everyone in it, and where a new sound goes", () => {
    const [shared, adding, add, favourites] = parseCopy(render(<Copy place="Tokyo Crew" />));
    expect(shared).toBe("Shared with everyone in Tokyo Crew");
    expect(adding).toBe("Adding to Tokyo Crew. Everyone there can play it.");
    expect(add).toBe("Add a sound to Tokyo Crew");
    expect(favourites).toBe("Your starred sounds. Only you see this list.");
  });

  it("names the place in Turkish without a case ending on it", () => {
    const [shared, adding] = parseCopy(render(<Copy place="Tokyo Crew" />, "tr"));
    expect(shared).toBe("Tokyo Crew içindeki herkesle paylaşılır");
    expect(adding).toContain("Eklenecek yer: Tokyo Crew.");
  });
});

function parseCopy(html: string): string[] {
  return textOf(parseMarkup(html)).split("|");
}

function textOf(node: MarkupNode): string {
  return node.tag === "#text" ? node.text ?? "" : node.children.map(textOf).join("");
}
