import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createSalvageBackend,
  type PreviewWorld,
  type SalvageWorld,
} from "../../e2e/preview/index.mjs";
import { parseOldData, parseSalvageStatus } from "../bridge/salvageBridge";

function backend(salvage: SalvageWorld) {
  const world = buildPreviewWorld("onboarding", { salvage }) as PreviewWorld;
  return createSalvageBackend(world);
}

beforeEach(() => {
  vi.useFakeTimers();
  let saved: string | null = null;
  vi.stubGlobal("window", {
    setTimeout,
    clearTimeout,
    localStorage: {
      getItem: () => saved,
      setItem: (_key: string, value: string) => {
        saved = value;
      },
    },
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("the preview recovery job", () => {
  it("answers the journal, scans and reads the categories", async () => {
    const job = backend({ state: "available" });
    expect(parseSalvageStatus(await job.invoke("salvage_status")).state).toBe("available");
    const scanning = job.invoke("salvage_scan");
    await vi.advanceTimersByTimeAsync(700);
    const scanned = parseSalvageStatus(await scanning);
    expect(scanned.state).toBe("scanned");
    expect(scanned.categories.find((row) => row.key === "friends")).toMatchObject({
      read: 213,
      damaged: 2,
      available: true,
      outcome: "skipped",
    });
  });

  it("imports the chosen categories one by one and completes", async () => {
    const job = backend({ state: "scanned", importStepMs: 100 });
    const started = parseSalvageStatus(
      await job.invoke("salvage_import", { categories: ["keys", "friends"] }),
    );
    expect(started.state).toBe("importing");
    await vi.advanceTimersByTimeAsync(100);
    const one = parseSalvageStatus(await job.invoke("salvage_status"));
    expect(one.categories.find((row) => row.key === "keys")).toMatchObject({
      done: true,
      outcome: "imported",
    });
    await vi.advanceTimersByTimeAsync(200);
    const done = parseSalvageStatus(await job.invoke("salvage_status"));
    expect(done.state).toBe("completed");
    expect(done.categories.find((row) => row.key === "friends")).toMatchObject({
      done: true,
      outcome: "imported",
    });
  });

  it("finishes a category with a note code as noted, not imported", async () => {
    const job = backend({
      state: "scanned",
      importStepMs: 100,
      categories: {
        dm_history: {
          note_code: "database_unreadable",
          read: 48_120,
          damaged: 37,
        },
      },
    });
    await job.invoke("salvage_import", { categories: ["dm_history"] });
    await vi.advanceTimersByTimeAsync(200);
    const done = parseSalvageStatus(await job.invoke("salvage_status"));
    expect(done.state).toBe("completed");
    expect(done.categories.find((row) => row.key === "dm_history")).toMatchObject({
      done: true,
      outcome: "noted",
      noteCode: "database_unreadable",
    });
  });

  it("asks for the old password and refuses a wrong one", async () => {
    const job = backend({ state: "scanned", rootNeedsPassword: true, password: "right" });
    await expect(
      job.invoke("salvage_import", { categories: ["keys"] }),
    ).rejects.toEqual({ code: "salvage_password_required" });
    await expect(
      job.invoke("salvage_import", { categories: ["keys"], password: "wrong" }),
    ).rejects.toEqual({ code: "salvage_root_unreadable" });
    const started = parseSalvageStatus(
      await job.invoke("salvage_import", { categories: ["keys"], password: "right" }),
    );
    expect(started.state).toBe("importing");
  });

  it("refuses an empty or unknown category list", async () => {
    const job = backend({ state: "scanned" });
    await expect(job.invoke("salvage_import", { categories: [] })).rejects.toEqual({
      code: "salvage_category_invalid",
    });
    await expect(
      job.invoke("salvage_import", { categories: ["everything"] }),
    ).rejects.toEqual({ code: "salvage_category_invalid" });
  });

  it("skips, and lists and deletes the old folder", async () => {
    const job = backend({ state: "scanned" });
    const skipped = parseSalvageStatus(await job.invoke("salvage_skip"));
    expect(skipped.state).toBe("skipped");
    const rows = (await job.invoke("list_old_data")) as unknown[];
    expect(rows.map(parseOldData)).toHaveLength(2);
    const first = parseOldData(rows[0]);
    const deleting = job.invoke("delete_old_data", { path: first.path });
    await vi.advanceTimersByTimeAsync(300);
    await deleting;
    const left = (await job.invoke("list_old_data")) as unknown[];
    expect(left.map(parseOldData)).toHaveLength(1);
    const status = parseSalvageStatus(await job.invoke("salvage_status"));
    expect(status.state).toBe("unavailable");
    expect(status.source).toBeNull();
  });
});
