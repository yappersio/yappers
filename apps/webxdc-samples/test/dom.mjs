// MIT License. Copyright (c) 2026 Yappers contributors.
//
// The smallest DOM a sample app uses, so the Node tests can drive `app.js`
// itself (listeners, render and rollback), not only the pure update engine.

class FakeNode {
  constructor(tag) {
    this.tagName = tag;
    this.children = [];
    this.attributes = {};
    this.listeners = new Map();
    this.className = "";
    this.text = undefined;
    this.type = "";
    this.checked = false;
    this.disabled = false;
    this.hidden = false;
    this.value = "";
    this.placeholder = "";
    this.classList = {
      add: (name) => {
        this.className = this.className ? `${this.className} ${name}` : name;
      },
    };
  }

  set textContent(value) {
    this.text = String(value);
    this.children = [];
  }

  get textContent() {
    return this.text ?? "";
  }

  setAttribute(name, value) {
    this.attributes[name] = String(value);
  }

  getAttribute(name) {
    return this.attributes[name] ?? null;
  }

  append(...children) {
    this.children.push(...children);
  }

  replaceChildren(...children) {
    this.children = children;
    this.text = undefined;
  }

  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(listener);
  }

  emit(type, event = {}) {
    for (const listener of this.listeners.get(type) ?? []) listener(event);
  }

  focus() {}
}

function textOf(node) {
  if (typeof node === "string") return node;
  if (node.children.length === 0) return node.textContent;
  return node.children.map(textOf).join("");
}

export function nodeText(node) {
  return textOf(node);
}

function makeDocument() {
  const nodes = new Map();
  return {
    documentElement: new FakeNode("html"),
    title: "",
    getElementById(id) {
      if (!nodes.has(id)) nodes.set(id, new FakeNode("div"));
      return nodes.get(id);
    },
    createElement(tag) {
      return new FakeNode(tag);
    },
  };
}

let imports = 0;

/// Set the globals `app.js` reads, import a fresh copy of it, and keep the
/// fake timer/frame queues available to the test.
export async function loadApp(path, host, language = "en") {
  const document = makeDocument();
  const timers = [];
  const frames = [];
  const realSetTimeout = globalThis.setTimeout;
  const realRequestAnimationFrame = globalThis.requestAnimationFrame;

  globalThis.window = { webxdc: host };
  globalThis.document = document;
  Object.defineProperty(globalThis, "navigator", {
    value: { language },
    configurable: true,
    writable: true,
  });
  globalThis.setTimeout = (callback) => {
    timers.push(callback);
    return timers.length;
  };
  globalThis.requestAnimationFrame = (callback) => {
    frames.push(callback);
    return frames.length;
  };

  try {
    imports += 1;
    await import(`${new URL(path, import.meta.url).href}?case=${imports}`);
  } finally {
    globalThis.setTimeout = realSetTimeout;
  }

  return {
    document,
    host,
    /// Run the callbacks that `requestAnimationFrame` queued, including any
    /// frame they queue in turn.
    flushFrames() {
      while (frames.length > 0) frames.shift()();
    },
    /// Run the callbacks that `setTimeout` queued (the app's auto-join).
    runTimers() {
      while (timers.length > 0) timers.shift()();
    },
    restore() {
      globalThis.requestAnimationFrame = realRequestAnimationFrame;
    },
  };
}
