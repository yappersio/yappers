import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { PortalContext, PortalRequest } from "../../theme/themePack";
import { CROSSFADE_MS, createCrossfadeDirector } from "./crossfadeDirector";

interface Call {
  name: string;
  keyframes: Keyframe[];
  timing: KeyframeEffectOptions;
}

interface FakeNode {
  name: string;
  dataset: Record<string, string>;
  attributes: Record<string, string>;
  children: FakeNode[];
  textContent: string;
  removed: boolean;
  cancelled: number;
}

let calls: Call[] = [];

function node(name: string): FakeNode & Record<string, unknown> {
  const attributes: Record<string, string> = {};
  const dataAttribute = (key: string) => `data-${key.replace(/[A-Z]/gu, (letter) => `-${letter.toLowerCase()}`)}`;
  const dataset = new Proxy<Record<string, string>>({}, {
    get: (_target, key) => typeof key === "string" ? attributes[dataAttribute(key)] : undefined,
    set: (_target, key, value) => {
      if (typeof key !== "string") return false;
      attributes[dataAttribute(key)] = String(value);
      return true;
    },
    deleteProperty: (_target, key) => {
      if (typeof key !== "string") return false;
      delete attributes[dataAttribute(key)];
      return true;
    },
    ownKeys: () => Object.keys(attributes).filter((key) => key.startsWith("data-")).map((key) =>
      key.slice(5).replace(/-([a-z])/gu, (_match, letter: string) => letter.toUpperCase()),
    ),
    getOwnPropertyDescriptor: (_target, key) => typeof key === "string" && dataAttribute(key) in attributes
      ? { configurable: true, enumerable: true, writable: true, value: attributes[dataAttribute(key)] }
      : undefined,
  });
  const self: FakeNode & Record<string, unknown> = {
    name,
    dataset,
    attributes,
    get className() { return attributes.class ?? ""; },
    set className(value: string) { attributes.class = String(value); },
    children: [],
    textContent: "",
    removed: false,
    cancelled: 0,
    setAttribute(key: string, value: string) {
      attributes[key.toLowerCase()] = String(value);
    },
    getAttribute: (key: string) => attributes[key.toLowerCase()] ?? null,
    removeAttribute: (key: string) => { delete attributes[key.toLowerCase()]; },
    append(...children: FakeNode[]) {
      self.children.push(...children);
    },
    remove() {
      self.removed = true;
    },
    animate(keyframes: Keyframe[], timing: KeyframeEffectOptions) {
      calls.push({ name: self.name === "div" ? "caption" : self.name, keyframes, timing });
      return {
        pause() {},
        startTime: null,
        finished: Promise.resolve(),
        cancel() {
          self.cancelled += 1;
        },
      };
    },
  };
  return self;
}

function context(): { ctx: PortalContext; root: FakeNode & Record<string, unknown> } {
  const root = node("root");
  root.ownerDocument = { createElement: (tag: string) => node(tag) };
  const part = (name: string) => [node(name)] as unknown as HTMLElement[];
  const rect = {} as DOMRect;
  const slotA = node("slotA");
  const slotB = node("slotB");
  const ctx = {
    root,
    world: { slotA: () => slotA, slotB: () => slotB },
    regions: {
      nav: { parts: part("nav"), rect },
      stage: { parts: part("stage"), rect },
      context: { parts: part("context"), rect },
      chrome: node("chrome"),
    },
    look: "sky-light",
    reducedMotion: true,
    viewport: { w: 1440, h: 900, dpr: 1 },
  } as unknown as PortalContext;
  return { ctx, root };
}

const req: PortalRequest = {
  kind: "space",
  from: { place: { kind: "catalog", id: "city-istanbul" }, label: "Home" },
  to: { place: { kind: "generated", seed: "s", variant: 0 }, label: "Night Shift", code: "NSH" },
  navigate: () => undefined,
  arrivalKey: "s",
};

beforeEach(() => {
  calls = [];
  const globals = globalThis as unknown as Record<string, unknown>;
  globals.requestAnimationFrame = (callback: (time: number) => void) => {
    queueMicrotask(() => callback(0));
    return 1;
  };
  globals.cancelAnimationFrame = () => undefined;
  globals.document = { timeline: { currentTime: 0 } };
});

afterEach(() => {
  const globals = globalThis as unknown as Record<string, unknown>;
  for (const name of ["requestAnimationFrame", "cancelAnimationFrame", "document"]) Reflect.deleteProperty(globals, name);
});

function opacity(call: Call): [unknown, unknown] {
  return [call.keyframes[0].opacity, call.keyframes[call.keyframes.length - 1].opacity];
}

describe("crossfade director (design-system 5.3.2, 5.3.6)", () => {
  it("covers at 200 and reveals from 200 over 200 ms", () => {
    const director = createCrossfadeDirector();
    expect([director.coverAt, director.revealAt, director.duration]).toEqual([CROSSFADE_MS, CROSSFADE_MS, 2 * CROSSFADE_MS]);
    expect(createCrossfadeDirector({ fadeMs: 160 }).duration).toBe(320);
  });

  it("builds the caption hidden with the code and the name in their roles", async () => {
    const { ctx, root } = context();
    await createCrossfadeDirector().prepare(req, ctx);
    const caption = root.children[0];
    expect(caption.attributes["data-portal-layer"]).toBe("");
    expect(caption.attributes["aria-hidden"]).toBe("true");
    expect(caption.attributes["data-scope"]).toBe("portal");
    expect(caption.attributes["data-part"]).toBe("caption");
    expect(caption.attributes.class.split(/\s+/u).sort()).toEqual([
      "hub-has-part", "hub-has-scope", "hub-part-caption", "hub-scope-portal",
    ]);
    expect(caption.children.map((child) => [child.dataset.type, child.textContent])).toEqual([
      ["kicker", "NSH"],
      ["page-title", "Night Shift"],
    ]);
    expect(caption.children.map((child) => [child.attributes["data-part"], child.attributes.class])).toEqual([
      ["caption-code", "hub-has-part hub-part-caption-code"],
      ["caption-label", "hub-has-part hub-part-caption-label"],
    ]);
    expect(calls).toHaveLength(0);
  });

  it("phase A fades the regions and world out and the caption in, holding its pose", async () => {
    const { ctx } = context();
    const prepared = await createCrossfadeDirector().prepare(req, ctx);
    await prepared.cover();
    const byName = Object.fromEntries(calls.map((call) => [call.name, call]));
    for (const name of ["nav", "stage", "context", "slotA"]) expect(opacity(byName[name])).toEqual([1, 0]);
    expect(opacity(byName.caption)).toEqual([0, 1]);
    expect(byName.chrome).toBeUndefined();
    for (const call of calls) {
      expect(call.timing.fill).toBe("forwards");
      expect(call.timing.duration).toBe(CROSSFADE_MS);
      expect(Object.keys(call.keyframes[0])).toEqual(["opacity"]);
    }
  });

  it("phase B fades the caption out and the regions and destination world in", async () => {
    const { ctx } = context();
    const prepared = await createCrossfadeDirector().prepare(req, ctx);
    await prepared.cover();
    calls = [];
    await prepared.reveal();
    const byName = Object.fromEntries(calls.map((call) => [call.name, call]));
    for (const name of ["nav", "stage", "context", "slotB"]) expect(opacity(byName[name])).toEqual([0, 1]);
    expect(opacity(byName.caption)).toEqual([1, 0]);
  });

  it("dispose cancels its animations and removes the caption", async () => {
    const { ctx, root } = context();
    const prepared = await createCrossfadeDirector().prepare(req, ctx);
    await prepared.cover();
    prepared.dispose();
    expect(root.children[0].removed).toBe(true);
    expect(root.children[0].cancelled).toBe(1);
  });

  it("fades only the stage for the peer portal, with no caption and no world", async () => {
    const { ctx, root } = context();
    const prepared = await createCrossfadeDirector({ fadeMs: 160, stageOnly: true }).prepare(req, ctx);
    expect(root.children).toHaveLength(0);
    await prepared.cover();
    expect(calls.map((call) => call.name)).toEqual(["stage"]);
    calls = [];
    await prepared.reveal();
    expect(calls.map((call) => call.name)).toEqual(["stage"]);
  });

  it("leaves the world alone when the place does not change", async () => {
    const { ctx } = context();
    const same: PortalRequest = { ...req, from: { ...req.from, place: req.to.place } };
    const prepared = await createCrossfadeDirector().prepare(same, ctx);
    await prepared.cover();
    expect(calls.map((call) => call.name).sort()).toEqual(["caption", "context", "nav", "stage"]);
  });
});
