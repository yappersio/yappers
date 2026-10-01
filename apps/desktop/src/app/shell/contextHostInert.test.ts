import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createContextInertRestore } from "./contextHostInert";

class FakeElement {
  isConnected = true;
  blocked = false;
  visible = true;
  ownInert = false;
  readonly writes: boolean[] = [];
  readonly children: FakeElement[] = [];
  readonly focus = vi.fn();
  ownerDocument = { activeElement: null as FakeElement | null };
  get inert() { return this.ownInert; }
  set inert(value: boolean) { this.ownInert = value; this.writes.push(value); }
  closest() { return this.blocked || this.ownInert ? this : null; }
  checkVisibility() { return this.visible; }
  contains(other: unknown) { return other === this || this.children.includes(other as FakeElement); }
}

function setup() {
  let depth = 0;
  const listeners = new Set<() => void>();
  const scheduled = new Map<number, FrameRequestCallback>();
  let next = 0;
  const controller = createContextInertRestore({
    modalDepth: () => depth,
    subscribe: (listener) => { listeners.add(listener); return () => listeners.delete(listener); },
  }, {
    request: (callback) => { scheduled.set(++next, callback); return next; },
    cancel: (frame) => { scheduled.delete(frame); },
  });
  return {
    controller,
    scheduled,
    depth(value: number) { depth = value; for (const listener of listeners) listener(); },
    flush() { const ready = [...scheduled.values()]; scheduled.clear(); ready.forEach((callback) => callback(0)); },
    listeners,
    attach: (owner: FakeElement | null) => controller.attach(owner as unknown as HTMLElement | null),
  };
}

describe("context host native inert restoration", () => {
  let previous: unknown;
  beforeEach(() => {
    previous = globalThis.HTMLElement;
    (globalThis as { HTMLElement: unknown }).HTMLElement = FakeElement;
  });
  afterEach(() => { (globalThis as { HTMLElement: unknown }).HTMLElement = previous; });

  it("refreshes only after a modal episode ends, including a context attached later", () => {
    const run = setup();
    const owner = new FakeElement();
    run.attach(owner);
    run.flush();
    expect(owner.writes).toEqual([]);
    run.attach(null);
    run.depth(1);
    run.depth(0);
    run.attach(owner);
    run.flush();
    expect(owner.writes).toEqual([true, false]);
    run.attach(owner);
    run.depth(0);
    run.flush();
    expect(owner.writes).toEqual([true, false]);
    run.controller.dispose();
  });

  it("keeps a new modal, hidden Activity, disconnected host and independently inert scope untouched", () => {
    for (const kind of ["modal", "hidden", "disconnected", "ancestor-inert", "own-inert"] as const) {
      const run = setup();
      const owner = new FakeElement();
      run.attach(owner);
      run.depth(1);
      run.depth(0);
      if (kind === "modal") run.depth(1);
      if (kind === "hidden") owner.visible = false;
      if (kind === "disconnected") owner.isConnected = false;
      if (kind === "ancestor-inert") owner.blocked = true;
      if (kind === "own-inert") owner.ownInert = true;
      run.flush();
      expect(owner.writes, kind).toEqual([]);
      run.controller.dispose();
    }
  });

  it("preserves a focused descendant with preventScroll while leaving outside focus alone", () => {
    const run = setup();
    const owner = new FakeElement();
    const child = new FakeElement();
    owner.children.push(child);
    owner.ownerDocument.activeElement = child;
    run.attach(owner);
    run.depth(1);
    run.depth(0);
    run.flush();
    expect(child.focus).toHaveBeenCalledWith({ preventScroll: true });
    const outside = new FakeElement();
    owner.ownerDocument.activeElement = outside;
    run.depth(1);
    run.depth(0);
    run.flush();
    expect(outside.focus).not.toHaveBeenCalled();
    run.controller.dispose();
  });

  it("cancels on host replacement and disposal and cannot mutate a retired subtree", () => {
    const run = setup();
    const first = new FakeElement();
    const second = new FakeElement();
    run.attach(first);
    run.depth(1);
    run.depth(0);
    const retired = [...run.scheduled.values()][0]!;
    run.attach(second);
    retired(0);
    expect(first.writes).toEqual([]);
    run.flush();
    expect(second.writes).toEqual([true, false]);
    run.depth(1);
    run.depth(0);
    const abandoned = [...run.scheduled.values()][0]!;
    run.controller.dispose();
    abandoned(0);
    expect(run.scheduled.size).toBe(0);
    expect(run.listeners.size).toBe(0);
    expect(second.writes).toEqual([true, false]);
  });
});
