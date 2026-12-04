import { describe, expect, it } from "vitest";
import source from "../src-tauri/src/webxdc/frame_guard.js?raw";

// A small DOM model with just what the frame guard reads: node types, local names, child lists,
// shadow roots (open and closed) whose content no selector reaches, and iframes whose realm exists
// only while they are connected. Each realm records whether the guard ran in it.

type Realm = { __webxdcFrameGuard?: boolean; eval: (code: string) => void };

class FakeNode {
  parent: FakeNode | null = null;
  host: FakeElement | null = null;
  children: FakeNode[] = [];
  captures: ((event: { target: FakeNode }) => void)[] = [];
  constructor(readonly type: number) {}
  addEventListener(type: string, listener: (event: { target: FakeNode }) => void, capture?: boolean): void {
    if (type === "load" && capture === true) this.captures.push(listener);
  }
  get nodeType(): number {
    return this.type;
  }
  get parentNode(): FakeNode | null {
    return this.parent;
  }
  appendChild<T extends FakeNode>(child: T): T {
    return this.attach(child);
  }
  /** The engine's own insertion, which no page-level wrapper sees (the parser's). */
  attach<T extends FakeNode>(child: T): T {
    const nodes = child.type === 11 && child.host === null ? [...child.children] : [child];
    if (child.type === 11 && child.host === null) child.children = [];
    for (const node of nodes) {
      node.parent?.children.splice(node.parent.children.indexOf(node), 1);
      node.parent = this;
      this.children.push(node);
    }
    // A src-less frame fires `load` inside the inserting call, as the engines do.
    for (const node of nodes) {
      for (const frame of [node, ...node.descendants()]) {
        if (frame instanceof FakeIFrame && frame.connected) frame.fireLoad();
      }
    }
    return child;
  }
  insertBefore<T extends FakeNode>(child: T): T {
    return this.attach(child);
  }
  replaceChild<T extends FakeNode>(child: T): T {
    return this.attach(child);
  }
  /** In the document tree itself, not inside a shadow tree. */
  get inDocumentTree(): boolean {
    let node: FakeNode | null = this;
    while (node !== null) {
      if (node.type === 9) return true;
      node = node.parent;
    }
    return false;
  }
  get connected(): boolean {
    let node: FakeNode | null = this;
    while (node !== null) {
      if (node.type === 9) return true;
      node = node.parent ?? node.host;
    }
    return false;
  }
  descendants(): FakeElement[] {
    const found: FakeElement[] = [];
    for (const child of this.children) {
      if (child instanceof FakeElement) found.push(child);
      found.push(...child.descendants());
    }
    return found;
  }
  querySelectorAll(selector: string): FakeElement[] {
    const all = this.descendants();
    return selector === "*" ? all : all.filter((element) => /^i?frame$/.test(element.name));
  }
  /** Markup parsing, reduced to the iframes it names. */
  setHTMLUnsafe(markup: string): void {
    this.children = [];
    for (let at = markup.indexOf("<iframe"); at !== -1; at = markup.indexOf("<iframe", at + 1)) {
      this.attach(new FakeIFrame());
    }
  }
}

class FakeElement extends FakeNode {
  shadow: FakeShadowRoot | null = null;
  mode = "open";
  constructor(readonly name: string) {
    super(1);
  }
  get localName(): string {
    return this.name;
  }
  get shadowRoot(): FakeShadowRoot | null {
    return this.mode === "open" ? this.shadow : null;
  }
  attachShadow(init: { mode: string }): FakeShadowRoot {
    this.mode = init.mode;
    this.shadow = new FakeShadowRoot(this);
    return this.shadow;
  }
}

class FakeFragment extends FakeNode {
  constructor() {
    super(11);
  }
}

class FakeShadowRoot extends FakeFragment {
  constructor(host: FakeElement) {
    super();
    this.host = host;
  }
}

const frames: FakeIFrame[] = [];

class FakeIFrame extends FakeElement {
  realm: Realm | null = null;
  loaded = false;
  onload: (() => void) | null = null;
  /** `load` along a non-composed path: capture listeners outermost first, then the frame's own. */
  fireLoad(): void {
    if (this.loaded) return;
    this.loaded = true;
    const path: FakeNode[] = [];
    for (let node: FakeNode | null = this.parent; node !== null; node = node.parent) path.unshift(node);
    for (const node of path) for (const listener of node.captures) listener({ target: this });
    this.onload?.();
  }
  constructor() {
    super("iframe");
    frames.push(this);
  }
  get contentWindow(): Realm | null {
    if (!this.connected) return null;
    if (this.realm === null) {
      const realm: Realm = {
        eval: () => {
          realm.__webxdcFrameGuard = true;
        },
      };
      this.realm = realm;
    }
    return this.realm;
  }
}

class FakeDocument extends FakeNode {
  body = new FakeElement("body");
  written = "";
  constructor() {
    super(9);
    this.attach(this.body);
  }
  /** The parser's stream, reduced to a frame once its pieces make a whole tag. */
  write(...pieces: string[]): void {
    this.written += pieces.join("");
    if (/<iframe[^>]*>/.test(this.written)) {
      this.written = "";
      this.body.attach(new FakeIFrame());
    }
  }
}

function install() {
  frames.length = 0;
  const document = new FakeDocument();
  const target = {};
  Object.defineProperty(target, "length", {
    configurable: true,
    enumerable: true,
    // The engine's frame list, modelled as the spec's document-tree frames only: a frame in a
    // shadow tree is reached by walking the shadow roots.
    get: () => frames.filter((frame) => frame.inDocumentTree).length,
  });
  const window = new Proxy(target as Record<string | number, unknown>, {
    get(object, key) {
      if (typeof key === "string" && /^\d+$/.test(key)) {
        return frames.filter((frame) => frame.inDocumentTree)[Number(key)]?.contentWindow;
      }
      return Reflect.get(object, key);
    },
  });
  const run = new Function(
    "window",
    "document",
    "Node",
    "Element",
    "DocumentFragment",
    "Document",
    "HTMLIFrameElement",
    "CharacterData",
    "ShadowRoot",
    "Range",
    "MutationObserver",
    "Event",
    `${source}\nwebxdcFrameGuard("/* prelude */");`,
  );
  class FakeCharacterData extends FakeNode {}
  run(
    window,
    document,
    FakeNode,
    FakeElement,
    FakeFragment,
    FakeDocument,
    FakeIFrame,
    FakeCharacterData,
    FakeShadowRoot,
    undefined,
    undefined,
    undefined,
  );
  return document;
}

describe("the mobile frame guard", () => {
  it("guards a frame a shadow root's setHTMLUnsafe makes", () => {
    const document = install();
    const host = document.body.appendChild(new FakeElement("div"));
    const root = host.attachShadow({ mode: "open" });
    root.setHTMLUnsafe("<iframe></iframe>");
    const frame = root.children[0] as FakeIFrame;
    expect(frame.contentWindow?.__webxdcFrameGuard).toBe(true);
  });

  it("guards a frame inside a closed shadow root when its host is connected", () => {
    const document = install();
    const host = new FakeElement("div");
    const root = host.attachShadow({ mode: "closed" });
    const frame = root.appendChild(new FakeIFrame());
    expect(frame.contentWindow).toBeNull();
    document.body.appendChild(host);
    expect(frame.contentWindow?.__webxdcFrameGuard).toBe(true);
  });

  // Review YA-9: the frame's own load handler runs inside the inserting call.
  it("guards a frame before its own load handler runs", () => {
    const document = install();
    const frame = new FakeIFrame();
    let seen: boolean | undefined;
    frame.onload = () => {
      seen = frame.contentWindow?.__webxdcFrameGuard;
    };
    document.body.appendChild(frame);
    expect(seen).toBe(true);
  });

  it("guards a frame in a shadow root before its own load handler runs", () => {
    const document = install();
    const host = document.body.appendChild(new FakeElement("div"));
    const root = host.attachShadow({ mode: "closed" });
    const frame = new FakeIFrame();
    let seen: boolean | undefined;
    frame.onload = () => {
      seen = frame.contentWindow?.__webxdcFrameGuard;
    };
    root.attach(frame);
    expect(seen).toBe(true);
  });

  it("guards a frame whose tag document.write gets in pieces", () => {
    const document = install();
    document.write("<ifr", "ame id=split></ifr", "ame>");
    expect(frames.at(-1)?.contentWindow?.__webxdcFrameGuard).toBe(true);
    document.write("<ifr");
    document.write("ame>");
    expect(frames.at(-1)?.contentWindow?.__webxdcFrameGuard).toBe(true);
  });

  it("still guards a frame appended directly", () => {
    const document = install();
    const frame = document.body.appendChild(new FakeIFrame());
    expect(frame.contentWindow?.__webxdcFrameGuard).toBe(true);
  });
});
