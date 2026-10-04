import { describe, expect, it, vi } from "vitest";
import type { PortalPhase } from "../../ui/portal/types";
import { createPaneMeasureSchedule, portalPoseHeld } from "./paneMeasureSchedule";

function fixture() {
  let phase: PortalPhase = "idle", next = 0;
  const callbacks = new Map<number, () => void>(), all = new Map<number, () => void>();
  const geometry = { width: 396, height: 584 };
  const read = vi.fn(() => ({ ...geometry }));
  const published: typeof geometry[] = [];
  const cancelFrame = vi.fn((id: number) => { callbacks.delete(id); });
  const schedule = createPaneMeasureSchedule({ blocked: () => portalPoseHeld(phase),
    frame(callback) { const id = ++next; callbacks.set(id, callback); all.set(id, callback); return id; },
    cancelFrame, measure() { published.push(read()); } });
  return { schedule, read, published, geometry, callbacks, all, cancelFrame, setPhase(value: PortalPhase) { phase = value; },
    flush() { const ready = [...callbacks.values()]; callbacks.clear(); ready.forEach((callback) => callback()); } };
}
describe("Horizon resting-pane measurement ownership", () => {
  it("allows the initial preparing layout to be measured before any portal pose", () => {
    const f = fixture(); f.setPhase("preparing"); f.schedule.request(); f.flush();
    expect(f.published).toEqual([{ width: 396, height: 584 }]); f.schedule.dispose();
  });
  it("never caches a posed box during cover, hold or reveal", () => {
    const f = fixture();
    for (const phase of ["cover", "hold", "reveal"] as const) {
      f.setPhase(phase); f.geometry.width = 369; f.geometry.height = 516;
      f.schedule.request(); f.flush();
    }
    expect(f.read).not.toHaveBeenCalled(); expect(f.callbacks.size).toBe(0); f.schedule.dispose();
  });
  it("publishes one fresh final layout after queued travel or resize, not the earlier posed snapshot", () => {
    const f = fixture(); f.setPhase("cover"); f.schedule.request();
    f.geometry.width = 369; f.geometry.height = 516; f.setPhase("reveal"); f.schedule.request();
    f.geometry.width = 985; f.geometry.height = 898; f.setPhase("settle");
    f.schedule.request(); f.schedule.request(); f.flush();
    expect(f.read).toHaveBeenCalledOnce(); expect(f.published).toEqual([{ width: 985, height: 898 }]); f.schedule.dispose();
  });
  it("rejects a canceled late frame when a new portal owns the surfaces", () => {
    const f = fixture(); f.schedule.request(); const stale = [...f.all.values()][0];
    f.setPhase("cover"); f.schedule.request(); expect(f.cancelFrame).toHaveBeenCalledOnce(); stale();
    expect(f.read).not.toHaveBeenCalled(); f.setPhase("idle"); f.schedule.request(); f.flush();
    expect(f.read).toHaveBeenCalledOnce(); f.schedule.dispose();
  });
  it("leaves local dock layout/native pane publication live while portal idle and stops all late work on unmount", () => {
    const f = fixture(); f.geometry.width = 698; f.schedule.request(); f.flush();
    expect(f.published).toEqual([{ width: 698, height: 584 }]);
    f.schedule.request(); const stale = [...f.all.values()].at(-1); f.schedule.dispose(); stale?.();
    f.schedule.request(); f.flush(); expect(f.read).toHaveBeenCalledOnce();
  });
});
