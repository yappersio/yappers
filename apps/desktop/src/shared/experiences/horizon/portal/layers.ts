// Horizon's world slots and portal layers (design-system 4.4 "Portal", 5.3):
// the parts of a world slot the backdrop renders and a portal animates (the
// place's window and rolls, its atmosphere and limb, and the glass under each
// surface of the shell), how a portal's destination slot is painted, and the
// portal's own layers in its root: the still copies of the arc, of the
// ornament and of the content a panel keeps until the seam passes it, the
// seam of light and the title card. Raw colours and durations are allowed in
// this module (plan 6.6).

import { titleTextLang } from "../../../theme/userTextLang";
import type { TextureCache } from "../../../theme/themePack";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import { paintFrost, paintWorld, type FrostBox } from "../world";
import { syncAnatomy } from "../../../ui/anatomy";

/**
 * The shell's glass surfaces, each a pane of its own in every world slot: the
 * ornament, the three panels (which a portal sinks in a wave) and the title
 * strip's pills (which stay).
 */
export const GLASS_PANES = ["ornament", "nav", "stage", "context", "pills"] as const;
export type GlassPane = (typeof GLASS_PANES)[number];

/**
 * One glass surface under a region: the group a portal sinks, holding the
 * frost of the slot's own world, a second frost a portal's destination slot
 * shows of the world it leaves, and the pane itself (the smoked tint, the
 * panel's shadow, the specular rim and the sheen).
 */
export interface PaneView {
  group: HTMLElement;
  own: HTMLCanvasElement;
  other: HTMLCanvasElement;
  pane: HTMLElement;
}

/** A motion ghost of a slot's roll. */
interface Ghost {
  roll: HTMLElement;
  place: HTMLCanvasElement;
}

/** A world slot's parts (WorldBackdrop's `Slot`). */
export interface SlotView {
  slot: HTMLElement;
  /** The sliding window a portal moves with its seam. */
  window: HTMLElement;
  /** The place's roll, turned about the pivot. */
  roll: HTMLElement;
  place: HTMLCanvasElement;
  /** The two motion ghosts (the mockup's `.roll.ghost`), empty until a portal fills them. */
  ghosts: readonly [Ghost, Ghost];
  atmo: HTMLElement;
  limb: Element;
  panes: Readonly<Record<GlassPane, PaneView>>;
}

function part<T extends Element>(slot: HTMLElement, selector: string): T {
  const element = slot.querySelector<T>(selector);
  if (element === null) throw new Error(`horizon world slot: missing ${selector}`);
  return element;
}

/** The parts of a slot the backdrop rendered. */
export function slotView(slot: HTMLElement): SlotView {
  const rolls = slot.querySelectorAll<HTMLElement>(
    '[data-scope="horizon-world"][data-part="roll"]',
  );
  const ghost = (index: 1 | 2) => {
    const roll = rolls[index];
    if (roll === undefined) throw new Error("horizon world slot: missing ghost");
    return { roll, place: part<HTMLCanvasElement>(roll, 'canvas[data-part="place"]') };
  };
  const panes = {} as Record<GlassPane, PaneView>;
  for (const name of GLASS_PANES) {
    const group = part<HTMLElement>(slot, `[data-part="glass"][data-pane="${name}"]`);
    panes[name] = {
      group,
      own: part<HTMLCanvasElement>(group, 'canvas[data-frost="own"]'),
      other: part<HTMLCanvasElement>(group, 'canvas[data-frost="other"]'),
      pane: part<HTMLElement>(group, '[data-part="pane"]'),
    };
  }
  const roll = rolls[0];
  if (roll === undefined) throw new Error("horizon world slot: missing roll");
  return {
    slot,
    window: part(slot, '[data-scope="horizon-world"][data-part="window"]'),
    roll,
    place: part<HTMLCanvasElement>(roll, 'canvas[data-part="place"]'),
    ghosts: [ghost(1), ghost(2)],
    atmo: part(slot, '[data-scope="horizon-world"][data-part="atmo"]'),
    limb: part(slot, '[data-scope="horizon-world"][data-part="limb"]'),
    panes,
  };
}

/** A place change outside a portal (Home to a Space): the new world fades in (`--dur-base`). */
const WORLD_CROSSFADE_MS = 260;

export function crossfadeWorld(incoming: Element): Animation {
  return incoming.animate([{ opacity: 0 }, { opacity: 1 }], {
    duration: WORLD_CROSSFADE_MS,
    easing: "linear",
    fill: "forwards",
  });
}

// ---------------------------------------------------------------------------
// The destination slot, painted at Prepare while it is unseen.

/** A glass group's box as the backdrop last placed it (its inline style; no layout is read). */
function groupBox(group: HTMLElement): FrostBox | null {
  if (group.hidden) return null;
  const value = (name: "left" | "top" | "width" | "height") => Number.parseFloat(group.style[name]);
  const box = { x: value("left"), y: value("top"), w: value("width"), h: value("height") };
  return Object.values(box).every(Number.isFinite) ? box : null;
}

/** Copies a small canvas (a frost pane) into another. */
function copyCanvas(from: HTMLCanvasElement, to: HTMLCanvasElement): boolean {
  if (from.width === 0 || from.height === 0 || from.hidden) return false;
  to.width = from.width;
  to.height = from.height;
  const ctx = to.getContext("2d");
  if (ctx === null) return false;
  ctx.drawImage(from, 0, 0);
  return true;
}

/**
 * Paints the destination slot: its world (a clone of the cached bitmap), its
 * two ghosts at half resolution, and under each glass surface the frost of
 * the destination (`own`) and of the world it leaves (`other`, copied from
 * the source slot's panes). Nothing of it shows until a portal reveals it.
 */
export async function paintDestination(
  destination: SlotView,
  source: SlotView,
  keys: { world: string; glass: string } | null,
  textures: TextureCache,
  target: { width: number; height: number; dpr: number },
): Promise<void> {
  for (const name of GLASS_PANES) {
    const into = destination.panes[name];
    into.other.hidden = !copyCanvas(source.panes[name].own, into.other);
    const box = groupBox(into.group);
    into.own.hidden =
      keys === null || box === null || !paintFrost(into.own, keys.glass, textures, box, target);
  }
  if (keys === null) return;
  await Promise.all([
    paintWorld(destination.place, keys.world, textures),
    paintGhosts(destination, keys.world, textures),
  ]);
}

/** A slot's two ghosts at half resolution, from its cached world (the roll's motion blur). */
export async function paintGhosts(
  view: SlotView,
  key: string | null,
  textures: TextureCache,
): Promise<void> {
  const bitmap = key === null ? null : textures.get(key);
  if (bitmap === null) return;
  await Promise.all(
    view.ghosts.map(async (ghost) => {
      const half = await createImageBitmap(bitmap, {
        resizeWidth: Math.max(1, Math.round(bitmap.width / 2)),
        resizeHeight: Math.max(1, Math.round(bitmap.height / 2)),
        resizeQuality: "low",
      });
      ghost.place.getContext("bitmaprenderer")?.transferFromImageBitmap(half);
    }),
  );
}

// ---------------------------------------------------------------------------
// The portal root's layers.

/** A layer of a portal's root, built hidden (the engine shows and promotes it at Commit). */
export function portalLayer(doc: Document, part: string): HTMLDivElement {
  const layer = doc.createElement("div");
  layer.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  layer.dataset.scope = "horizon-portal";
  layer.dataset.part = part;
  syncAnatomy(layer);
  layer.style.position = "absolute";
  layer.style.left = "0px";
  layer.style.top = "0px";
  layer.style.visibility = "hidden";
  return layer;
}

/** The live hooks a still copy must not repeat: names, focus stops, item keys and ids. */
const NAMING = [
  "aria-label",
  "aria-current",
  "aria-expanded",
  "aria-haspopup",
  "aria-controls",
  "tabindex",
  "id",
];
const KEYS = [
  "data-switcher-item",
  "data-switcher-more",
  "data-focus-target",
  "data-focus-origin",
  "data-region",
];

/** A still, inert copy of a live element (its canvases blank; the copy is decoration). */
export function stillCopy(element: Element): HTMLElement {
  const copy = element.cloneNode(true) as HTMLElement;
  for (const node of [copy, ...copy.querySelectorAll<HTMLElement>("*")]) {
    for (const name of [...NAMING, ...KEYS]) node.removeAttribute(name);
  }
  copy.setAttribute("aria-hidden", "true");
  copy.inert = true;
  return copy;
}

/** The shell root's state the skin's rules key on (the rail's labels, the width class). */
const SHELL_STATE = ["sysnav", "width"] as const;

/**
 * A layer for still copies of live parts, carrying the shell's scope and its
 * state so the skin's rules for those parts apply to the copies as they do
 * to the parts (a rail of icons stays a rail of icons, owner 2026-10-03).
 */
export function copyLayer(doc: Document, part: string): HTMLDivElement {
  const layer = portalLayer(doc, part);
  const scope = doc.createElement("div");
  scope.dataset.scope = "shell";
  scope.dataset.part = "portal-copy";
  syncAnatomy(scope);
  const shell = doc.querySelector<HTMLElement>('[data-scope="shell"][data-part="root"]');
  for (const key of SHELL_STATE) {
    const value = shell?.dataset[key];
    if (value !== undefined) scope.dataset[key] = value;
  }
  layer.append(scope);
  return layer;
}

/** Places a copy at a live element's box (window CSS px). */
export function placeCopy(copy: HTMLElement, box: DOMRect): void {
  Object.assign(copy.style, {
    position: "absolute",
    left: `${box.x}px`,
    top: `${box.y}px`,
    width: `${box.width}px`,
    height: `${box.height}px`,
    margin: "0px",
  });
}

/** The seam of light (the mockup's `.seam`): the one screen-blended layer, and its six parts. */
export interface SeamParts {
  layer: HTMLDivElement;
  beam: HTMLElement;
  core: HTMLElement;
  flare: HTMLElement;
  streak: HTMLElement;
  rays: HTMLElement;
  sparks: HTMLElement;
}

export function seamLayer(doc: Document): SeamParts {
  const layer = portalLayer(doc, "seam");
  layer.setAttribute("aria-hidden", "true");
  const make = (name: string) => {
    const element = doc.createElement("div");
    element.dataset.part = name;
    syncAnatomy(element);
    layer.append(element);
    return element;
  };
  // The mockup's order: beam, rays, core, sparks, streak, flare.
  const beam = make("beam");
  const rays = make("rays");
  const core = make("core");
  const sparks = make("sparks");
  const streak = make("streak");
  const flare = make("flare");
  return { layer, beam, core, flare, streak, rays, sparks };
}

/** A name in the title card, in its own language (a Turkish name keeps its dotted capitals). */
function nameSpan(doc: Document, text: string): HTMLSpanElement {
  const span = doc.createElement("span");
  const lang = titleTextLang(text);
  if (lang !== undefined) span.lang = lang;
  span.textContent = text;
  return span;
}

/**
 * The title card (the mockup's `.pcard`): "FROM -> TO" in Fira caps, the
 * destination's name in Bahnschrift light 68 caps (smaller for a long name),
 * and the facts the backend reported. Centred over the stage. `name` is the
 * name's text, which the portal scales.
 */
export function titleLayer(
  doc: Document,
  from: string,
  to: string,
  facts: string[],
  stage: DOMRect,
): { layer: HTMLDivElement; name: HTMLElement } {
  const layer = portalLayer(doc, "title");
  layer.setAttribute("aria-hidden", "true");
  Object.assign(layer.style, {
    left: `${stage.x}px`,
    top: `${stage.y + 198}px`,
    width: `${stage.width}px`,
  });
  const veil = doc.createElement("div");
  veil.dataset.part = "veil";
  syncAnatomy(veil);
  const kicker = doc.createElement("div");
  kicker.dataset.part = "kicker";
  syncAnatomy(kicker);
  const arrow = doc.createElement("span");
  arrow.dataset.part = "arrow";
  syncAnatomy(arrow);
  arrow.textContent = "\u27f6";
  kicker.append(nameSpan(doc, from), arrow, nameSpan(doc, to));
  const name = doc.createElement("div");
  name.dataset.part = "name";
  syncAnatomy(name);
  if (to.length > 18) name.dataset.length = "longer";
  else if (to.length > 12) name.dataset.length = "long";
  // The tracking closes as a scale of the name's own text (the line keeps its box).
  const text = nameSpan(doc, to);
  name.append(text);
  layer.append(veil, kicker, name);
  if (facts.length > 0) {
    const line = doc.createElement("div");
    line.dataset.part = "facts";
    syncAnatomy(line);
    line.textContent = facts.join(" \u00b7 ");
    layer.append(line);
  }
  return { layer, name: text };
}
