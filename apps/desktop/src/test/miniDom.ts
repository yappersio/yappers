// A stand-in document, just enough for `react-dom/client` to mount a component in a test: elements,
// text, attributes and events that reach React's root. Static markup (`renderToStaticMarkup`,
// `markup.ts`) runs no effect; a component whose behaviour lies in its effects and in what a press
// does is mounted here instead. It lays nothing out and knows no CSS: every observed element counts
// as on screen.

import { vi } from "vitest";

type Listener = (event: MiniEvent) => void;
interface MiniEvent { type: string; target: MiniNode; [key: string]: unknown }

class MiniNode {
  parentNode: MiniElement | null = null;
  childNodes: MiniNode[] = [];
  private readonly listeners: { type: string; listener: Listener; capture: boolean }[] = [];
  constructor(readonly nodeType: number, readonly nodeName: string, readonly ownerDocument: MiniDocument | null) {}

  get firstChild(): MiniNode | null { return this.childNodes[0] ?? null; }
  get lastChild(): MiniNode | null { return this.childNodes.at(-1) ?? null; }
  get nextSibling(): MiniNode | null {
    const siblings = this.parentNode?.childNodes ?? [];
    return siblings[siblings.indexOf(this) + 1] ?? null;
  }
  get textContent(): string { return this.childNodes.map((child) => child.textContent).join(""); }
  set textContent(text: string) {
    for (const child of this.childNodes) child.parentNode = null;
    this.childNodes = [];
    if (text !== "") this.appendChild(new MiniText(text, this.ownerDocument));
  }
  appendChild(child: MiniNode): MiniNode { return this.insertBefore(child, null); }
  insertBefore(child: MiniNode, before: MiniNode | null): MiniNode {
    child.parentNode?.removeChild(child);
    this.childNodes.splice(before === null ? this.childNodes.length : this.childNodes.indexOf(before), 0, child);
    child.parentNode = this as unknown as MiniElement;
    return child;
  }
  removeChild(child: MiniNode): MiniNode {
    this.childNodes.splice(this.childNodes.indexOf(child), 1);
    child.parentNode = null;
    return child;
  }
  contains(other: MiniNode | null): boolean {
    for (let node = other; node !== null; node = node.parentNode) if (node === this) return true;
    return false;
  }
  addEventListener(type: string, listener: Listener, options?: boolean | { capture?: boolean }): void {
    this.listeners.push({ type, listener, capture: typeof options === "object" ? options.capture === true : options === true });
  }
  removeEventListener(type: string, listener: Listener): void {
    const index = this.listeners.findIndex((held) => held.type === type && held.listener === listener);
    if (index >= 0) this.listeners.splice(index, 1);
  }
  hear(event: MiniEvent, capture: boolean): void {
    for (const held of [...this.listeners]) if (held.type === event.type && held.capture === capture) held.listener(event);
  }
}

class MiniText extends MiniNode {
  constructor(public data: string, document: MiniDocument | null) { super(3, "#text", document); }
  get nodeValue(): string { return this.data; }
  set nodeValue(text: string) { this.data = text; }
  override get textContent(): string { return this.data; }
  override set textContent(text: string) { this.data = text; }
}

export class MiniElement extends MiniNode {
  readonly attributes = new Map<string, string>();
  readonly style: Record<string, unknown> = { setProperty(name: string, value: string) { this[name] = value; } };
  readonly tagName: string;
  constructor(tag: string, readonly namespaceURI: string, document: MiniDocument) {
    super(1, namespaceURI.endsWith("xhtml") ? tag.toUpperCase() : tag, document);
    this.tagName = this.nodeName;
  }
  setAttribute(name: string, value: unknown): void { this.attributes.set(name, String(value)); }
  getAttribute(name: string): string | null { return this.attributes.get(name) ?? null; }
  hasAttribute(name: string): boolean { return this.attributes.has(name); }
  removeAttribute(name: string): void { this.attributes.delete(name); }
  focus(): void {}
  /** Every element under this one, itself first. */
  elements(): MiniElement[] {
    return [this, ...this.childNodes.flatMap((child) => child instanceof MiniElement ? child.elements() : [])];
  }
  querySelectorAll(tag: string): MiniElement[] {
    return this.elements().slice(1).filter((element) => element.tagName === tag.toUpperCase());
  }
  querySelector(tag: string): MiniElement | null { return this.querySelectorAll(tag)[0] ?? null; }
  /** Presses it: a click that goes down to it and back up, as a browser sends it. */
  click(): void {
    const path: MiniNode[] = [];
    for (let node: MiniNode | null = this; node !== null; node = node.parentNode) path.push(node);
    const event: MiniEvent = { type: "click", target: this, button: 0, detail: 1, bubbles: true, cancelable: true,
      timeStamp: performance.now(), preventDefault() {}, stopPropagation() {} };
    for (const node of [...path].reverse()) node.hear(event, true);
    for (const node of path) node.hear(event, false);
  }
}

class MiniDocument extends MiniNode {
  readonly documentElement: MiniElement;
  readonly head: MiniElement;
  readonly body: MiniElement;
  readonly visibilityState = "visible";
  defaultView: unknown = null;
  constructor() {
    super(9, "#document", null);
    this.documentElement = this.createElement("html");
    this.head = this.createElement("head");
    this.body = this.createElement("body");
    this.appendChild(this.documentElement);
    this.documentElement.appendChild(this.head);
    this.documentElement.appendChild(this.body);
  }
  get activeElement(): MiniElement { return this.body; }
  createElement(tag: string): MiniElement { return new MiniElement(tag, "http://www.w3.org/1999/xhtml", this); }
  createElementNS(namespace: string, tag: string): MiniElement { return new MiniElement(tag, namespace, this); }
  createTextNode(text: string): MiniText { return new MiniText(text, this); }
}

/** Makes this the page: call it before `react-dom/client` is first imported, which looks for one. */
export function installMiniDom(): MiniDocument {
  const document = new MiniDocument();
  const events = new EventTarget();
  const window = {
    document, navigator: { userAgent: "", maxTouchPoints: 0 }, HTMLIFrameElement: class {}, event: undefined,
    addEventListener: events.addEventListener.bind(events), removeEventListener: events.removeEventListener.bind(events),
    dispatchEvent: events.dispatchEvent.bind(events), getSelection: () => null,
    setTimeout: (run: () => void, ms?: number) => setTimeout(run, ms), clearTimeout: (id: number) => clearTimeout(id),
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  };
  document.defaultView = window;
  vi.stubGlobal("window", window);
  vi.stubGlobal("document", document);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("IntersectionObserver", class {
    constructor(private readonly seen: (entries: { isIntersecting: boolean }[]) => void) {}
    observe(): void { this.seen([{ isIntersecting: true }]); }
    disconnect(): void {}
  });
  return document;
}
