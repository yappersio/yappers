import { describe, expect, it, vi } from "vitest";

import { createLayerStack, type LayerStackHost } from "../../shared/ui/overlay/layerStack";
import { APP_ROOT_ID, LAYER_ROOT_NAMES, layerRootId } from "../../shared/ui/overlay/useLayerRoot";
import {
  APP_LOCKED_ATTRIBUTE,
  closeLayersWhileLocked,
  coverApp,
  coveredRootIds,
  type LockDocument,
  type LockNode,
} from "./lockDom";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readdirSync, readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
  readdirSync(path: URL, options: { recursive: true; encoding: "utf8" }): string[];
};

class FakeNode implements LockNode {
  readonly attributes = new Map<string, string>();
  constructor(initial: Record<string, string> = {}) {
    for (const [name, value] of Object.entries(initial)) this.attributes.set(name, value);
  }
  getAttribute(name: string) {
    return this.attributes.get(name) ?? null;
  }
  setAttribute(name: string, value: string) {
    this.attributes.set(name, value);
  }
  removeAttribute(name: string) {
    this.attributes.delete(name);
  }
}

function fakeDocument(present: readonly string[] = coveredRootIds(), initial: Record<string, Record<string, string>> = {}) {
  const html = new FakeNode();
  const nodes = new Map(present.map((id) => [id, new FakeNode(initial[id])]));
  const doc: LockDocument = {
    documentElement: html,
    getElementById: (id) => nodes.get(id) ?? null,
  };
  return { doc, html, nodes };
}

describe("covering the app", () => {
  it("covers the app root and every layer root, and none other", () => {
    expect(coveredRootIds()).toEqual([APP_ROOT_ID, ...LAYER_ROOT_NAMES.map(layerRootId)]);
    expect(coveredRootIds()).toContain("hub-layer-modal-1");
    expect(coveredRootIds()).toContain("hub-layer-toast");
    expect(coveredRootIds()).toContain("hub-layer-announce");
    expect(coveredRootIds()).not.toContain("hub-lock-root");
  });

  it("marks the page locked and every root aria-hidden, and puts it all back", () => {
    const { doc, html, nodes } = fakeDocument();
    const uncover = coverApp(doc);
    expect(html.getAttribute(APP_LOCKED_ATTRIBUTE)).toBe("");
    for (const node of nodes.values()) expect(node.getAttribute("aria-hidden")).toBe("true");
    uncover();
    expect(html.getAttribute(APP_LOCKED_ATTRIBUTE)).toBeNull();
    for (const node of nodes.values()) expect(node.getAttribute("aria-hidden")).toBeNull();
  });

  it("gives back a root's own aria-hidden as it was", () => {
    const { doc, nodes } = fakeDocument(coveredRootIds(), { root: { "aria-hidden": "false" } });
    const uncover = coverApp(doc);
    expect(nodes.get("root")?.getAttribute("aria-hidden")).toBe("true");
    uncover();
    expect(nodes.get("root")?.getAttribute("aria-hidden")).toBe("false");
  });

  it("covers the roots there are, without failing on one that does not exist", () => {
    const { doc, nodes } = fakeDocument(["root", "hub-layer-toast"]);
    const uncover = coverApp(doc);
    expect(nodes.get("root")?.getAttribute("aria-hidden")).toBe("true");
    expect(nodes.get("hub-layer-toast")?.getAttribute("aria-hidden")).toBe("true");
    expect(() => uncover()).not.toThrow();
  });
});

/** The layer stack over a host with no page: the tests push layers and read what they were told. */
function stackWithLayers() {
  const host: LayerStackHost = {
    listen: () => () => undefined,
    applyInert: () => undefined,
    activeElement: () => null,
    tabbables: () => [],
    containerOf: (element) => element,
  };
  const stack = createLayerStack(host);
  const element = {} as Element;
  const push = (kind: "dialog" | "palette" | "menu", modal = false) => {
    const onDismiss = vi.fn();
    const handle = stack.push({ kind, modal, element: () => element, onDismiss });
    return { onDismiss, handle };
  };
  return { stack, push };
}

describe("a lock with things left open", () => {
  it("closes a dialog, the command palette and a menu that are open when the lock hits", () => {
    const { stack, push } = stackWithLayers();
    const dialog = push("dialog", true);
    const palette = push("palette", true);
    const menu = push("menu");
    const stop = closeLayersWhileLocked(stack);
    for (const layer of [dialog, palette, menu]) expect(layer.onDismiss).toHaveBeenCalledWith("lock");
    stop();
  });

  it("closes what opens while locked, the moment it opens (a deep link's dialog)", () => {
    const { stack, push } = stackWithLayers();
    const stop = closeLayersWhileLocked(stack);
    const late = push("dialog", true);
    expect(late.onDismiss).toHaveBeenCalledWith("lock");
    stop();
  });

  it("leaves layers alone once the lock is over", () => {
    const { stack, push } = stackWithLayers();
    const stop = closeLayersWhileLocked(stack);
    stop();
    const after = push("dialog", true);
    expect(after.onDismiss).not.toHaveBeenCalled();
  });

  it("does not loop when closing a layer changes the stack", () => {
    const { stack, push } = stackWithLayers();
    const first = push("dialog", true);
    first.onDismiss.mockImplementation(() => first.handle.remove());
    const second = push("menu");
    second.onDismiss.mockImplementation(() => second.handle.remove());
    const stop = closeLayersWhileLocked(stack);
    expect(first.onDismiss).toHaveBeenCalledTimes(1);
    expect(second.onDismiss).toHaveBeenCalledTimes(1);
    expect(stack.size()).toBe(0);
    stop();
  });
});

// The stylesheet is half of what covering does; these are the two rules a mistake in it would turn
// into a locked-out window (an empty lock root swallowing every press) or a leak (the app painted).
describe("the lock layer's stylesheet", () => {
  const css = readFileSync(new URL("../../styles/features/app-lock.css", import.meta.url), "utf8");
  const rule = (selector: string): string => {
    const start = css.indexOf(`${selector} {`);
    expect(start, selector).toBeGreaterThan(-1);
    return css.slice(start, css.indexOf("}", start));
  };

  it("lets a press through the lock root while it holds nothing, and takes the press for what it holds", () => {
    expect(rule("#hub-lock-root")).toContain("pointer-events: none");
    expect(rule("#hub-lock-root > *")).toContain("pointer-events: auto");
  });

  it("gives an empty lock root no box at all: nothing painted, no press lands on it, no accessibility node", () => {
    expect(rule("#hub-lock-root:empty")).toContain("display: none");
  });

  it("is the only stylesheet that styles the lock root, so no look's skin can give an empty one a box or a pointer", () => {
    const styles = new URL("../../styles/", import.meta.url);
    const sheets = readdirSync(styles, { recursive: true, encoding: "utf8" })
      .filter((path) => path.endsWith(".css"))
      .map((path) => path.replaceAll("\\", "/"));
    expect(sheets.length).toBeGreaterThan(50);
    const stylingIt = sheets.filter((path) => {
      const text = readFileSync(new URL(path, styles), "utf8");
      return text.includes("hub-lock-root") || text.includes("data-hub-lock-layer");
    });
    expect(stylingIt).toEqual(["features/app-lock.css"]);
    // The lock screen's own skins never set a pointer rule of their own.
    const skins = readFileSync(new URL("skins/app-lock.css", styles), "utf8");
    expect(skins).not.toMatch(/pointer-events/u);
  });

  it("stacks the lock root above every layer root", () => {
    expect(rule("#hub-lock-root")).toContain("z-index: var(--hub-layer-lock)");
    const lock = Number(/--hub-layer-lock:\s*(\d+)/u.exec(css)?.[1]);
    const foundation = readFileSync(new URL("../../styles/tokens/foundation.css", import.meta.url), "utf8");
    const layers = [...foundation.matchAll(/--hub-layer-(?:sheet|floating|toast|drag|tooltip|modal|modal-2|transition|texture):\s*(\d+)/gu)];
    expect(layers.length).toBeGreaterThan(5);
    for (const layer of layers) expect(lock).toBeGreaterThan(Number(layer[1]));
  });

  it("hides the app root and every layer root while the page is marked locked", () => {
    expect(rule("html[data-app-locked] :is(#root, [data-hub-layer-root])")).toContain("visibility: hidden");
  });
});
