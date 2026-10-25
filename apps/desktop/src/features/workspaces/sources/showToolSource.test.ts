import { describe, expect, it, vi } from "vitest";
import { showToolSource } from "./showToolSource";

describe("Pins and Files conversation handoff", () => {
  it("opens a closed or parked source before revealing its loaded message", async () => {
    const calls: string[] = [];
    const result = await showToolSource({ load: async () => { calls.push("load"); return "loaded"; }, success: "loaded", isCurrent: () => true, open: () => { calls.push("open"); return true; }, reveal: () => { calls.push("highlight"); } });
    expect(result).toBe("loaded"); expect(calls).toEqual(["load", "open", "highlight"]);
  });
  it("does not open or publish after an account/source change during loading", async () => {
    let current = true, finish!: (value: "shown") => void;
    const open = vi.fn(), reveal = vi.fn();
    const pending = showToolSource({ load: () => new Promise<"shown">(resolve => { finish = resolve; }), success: "shown", isCurrent: () => current, open, reveal });
    current = false; finish("shown"); expect(await pending).toBe("stale");
    expect(open).not.toHaveBeenCalled(); expect(reveal).not.toHaveBeenCalled();
  });
  it("reports failure when a full workspace cannot open the conversation", async () => {
    const reveal = vi.fn();
    expect(await showToolSource({ load: async () => "loaded", success: "loaded", isCurrent: () => true, open: () => false, reveal })).toBe("failed");
    expect(reveal).not.toHaveBeenCalled();
  });
  it("does not invalidate an intended handoff when opening parks the tool itself", async () => {
    let mounted = true; const reveal = vi.fn();
    expect(await showToolSource({ load: async () => "shown", success: "shown", isCurrent: () => mounted, open: () => { mounted = false; return true; }, reveal })).toBe("shown");
    expect(reveal).toHaveBeenCalledOnce();
  });
  it("preserves missing/failed load results without opening another window", async () => {
    const open = vi.fn();
    expect(await showToolSource<"loaded" | "missing">({ load: async () => "missing", success: "loaded", isCurrent: () => true, open })).toBe("missing");
    expect(open).not.toHaveBeenCalled();
  });
});
