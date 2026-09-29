import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { LinkNode } from "../../shared/theme/decorSlots";

import { PEER_MAP_HOLD_MS, createDepartureHold } from "./usePeerLinkMap";
import { PEERS_PENDING_DELAY_MS } from "./usePeersPending";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

const me: LinkNode = { id: "me", kind: "self", label: "You" };
const peer = (id: string, extra: Partial<LinkNode> = {}): LinkNode => ({ id, kind: "peer", label: id, ...extra });
const ids = (nodes: readonly LinkNode[]) => nodes.map((node) => node.id);

describe("a Space's Peers map held steady", () => {
  it("waits the delay the Waiting for peers note waits", () => {
    expect(PEER_MAP_HOLD_MS).toBe(PEERS_PENDING_DELAY_MS);
  });

  it("draws the source as it is while nobody leaves", () => {
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, vi.fn());
    expect(hold.observe([me, peer("a")])).toEqual([me, peer("a")]);
    const next = [me, peer("a", { path: "direct" }), peer("b")];
    expect(hold.observe(next)).toEqual(next);
  });

  it("keeps a peer that left where it was, dimmed and with no path, until the hold runs out", () => {
    const onRelease = vi.fn();
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, onRelease);
    hold.observe([me, peer("a"), peer("b", { path: "direct", detail: "37 ms" }), peer("c")]);
    const drawn = hold.observe([me, peer("a"), peer("c")]);
    expect(ids(drawn)).toEqual(["me", "a", "b", "c"]);
    expect(drawn[2]).toEqual({ id: "b", kind: "peer", label: "b", state: "inactive" });
    vi.advanceTimersByTime(PEER_MAP_HOLD_MS - 1);
    expect(onRelease).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onRelease).toHaveBeenCalledTimes(1);
    // The caller observes its latest nodes again: the peer is gone.
    expect(ids(hold.observe([me, peer("a"), peer("c")]))).toEqual(["me", "a", "c"]);
  });

  it("never draws a flicker: a peer back inside the hold is a peer that never left", () => {
    const onRelease = vi.fn();
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, onRelease);
    const full = [me, peer("a"), peer("b", { path: "relayed" }), peer("c")];
    hold.observe(full);
    hold.observe([me, peer("a"), peer("c")]);
    vi.advanceTimersByTime(PEER_MAP_HOLD_MS - 1_000);
    const back = hold.observe(full);
    expect(back).toEqual(full);
    vi.advanceTimersByTime(PEER_MAP_HOLD_MS * 2);
    expect(onRelease).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps every other node where it is while one comes and goes", () => {
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, vi.fn());
    const full = [me, peer("a"), peer("b"), peer("c"), peer("d")];
    hold.observe(full);
    expect(ids(hold.observe([me, peer("a"), peer("c"), peer("d")]))).toEqual(ids(full));
    expect(ids(hold.observe(full))).toEqual(ids(full));
  });

  it("holds each of several peers that left in its own place, each for its own delay", () => {
    const onRelease = vi.fn();
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, onRelease);
    hold.observe([me, peer("a"), peer("b"), peer("c"), peer("d")]);
    hold.observe([me, peer("a"), peer("c"), peer("d")]);
    vi.advanceTimersByTime(2_000);
    expect(ids(hold.observe([me, peer("a"), peer("d")]))).toEqual(["me", "a", "b", "c", "d"]);
    vi.advanceTimersByTime(PEER_MAP_HOLD_MS - 2_000);
    expect(onRelease).toHaveBeenCalledTimes(1);
    expect(ids(hold.observe([me, peer("a"), peer("d")]))).toEqual(["me", "a", "c", "d"]);
    vi.advanceTimersByTime(2_000);
    expect(onRelease).toHaveBeenCalledTimes(2);
    expect(ids(hold.observe([me, peer("a"), peer("d")]))).toEqual(["me", "a", "d"]);
  });

  it("holds the last peer, so the map does not empty (and wait) at the first flicker", () => {
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, vi.fn());
    hold.observe([me, peer("a", { path: "direct" })]);
    const drawn = hold.observe([me]);
    expect(ids(drawn)).toEqual(["me", "a"]);
    expect(drawn[1].state).toBe("inactive");
  });

  it("draws an arrival at once, and holds nothing for a link that goes: the peer stays, without a path", () => {
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, vi.fn());
    hold.observe([me, peer("a", { path: "direct" })]);
    const drawn = hold.observe([me, peer("a"), peer("b")]);
    expect(drawn).toEqual([me, peer("a"), peer("b")]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("puts a held peer back after the node that came before it, if that one is still drawn", () => {
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, vi.fn());
    hold.observe([me, peer("a"), peer("b"), peer("c")]);
    // "a" and "b" both leave: "b" goes after "a" (held), which goes after the reader.
    expect(ids(hold.observe([me, peer("c")]))).toEqual(["me", "a", "b", "c"]);
  });

  it("says nothing more after it is disposed", () => {
    const onRelease = vi.fn();
    const hold = createDepartureHold(PEER_MAP_HOLD_MS, onRelease);
    hold.observe([me, peer("a")]);
    hold.observe([me]);
    hold.dispose();
    vi.advanceTimersByTime(PEER_MAP_HOLD_MS * 2);
    expect(onRelease).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });
});
