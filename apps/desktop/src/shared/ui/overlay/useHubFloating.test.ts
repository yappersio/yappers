import {describe, expect, it, vi} from "vitest";
import {finishOverlayExit, overlayExitAnimations} from "./useHubFloating";

function pending() {
  let finish!: () => void;
  const animation = {finished:new Promise<void>((resolve) => {finish=resolve;})};
  return {animation, finish};
}

describe("owned overlay exit lifetime", () => {
  it("default keeps the original subtree query", () => {
    const animation = pending().animation;
    const query = vi.fn(() => [animation]);
    const node = {getAnimations:query};
    expect(overlayExitAnimations(node)).toEqual([animation]);
    expect(query).toHaveBeenCalledExactlyOnceWith({subtree:true});
    expect(overlayExitAnimations(null)).toEqual([]);
  });
  it("finite dock exit completes without waiting for an infinite descendant", async () => {
    const finite = pending();
    const infinite = {finished:new Promise<void>(() => undefined)};
    const query = vi.fn(() => [finite.animation, infinite]);
    const node = {getAnimations:query};
    const finish = vi.fn();
    const wait = finishOverlayExit(overlayExitAnimations(node, () => [finite.animation]), () => 1, 1, finish);
    expect(query).not.toHaveBeenCalled();
    expect(finish).not.toHaveBeenCalled();
    finite.finish();
    await wait;
    expect(finish).toHaveBeenCalledTimes(1);
  });
  it("reopening invalidates old completion and a newer exit still completes", async () => {
    let generation = 1;
    const old = pending();
    const finish = vi.fn();
    const stale = finishOverlayExit([old.animation], () => generation, generation, finish);
    generation += 1;
    old.finish();
    await stale;
    expect(finish).not.toHaveBeenCalled();
    const next = pending();
    const current = finishOverlayExit([next.animation], () => generation, generation, finish);
    next.finish();
    await current;
    expect(finish).toHaveBeenCalledTimes(1);
  });
});
