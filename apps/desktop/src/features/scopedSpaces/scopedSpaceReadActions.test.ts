import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedMarkSpaceRead } from "../../bridge/scopedMessagesBridge";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "./scopedSpaceQueries";
import { fetchScopedSpacesDashboard } from "./scopedSpacesDashboardQuery";
import { markScopedSpaceRead } from "./scopedSpaceReadActions";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedMessagesBridge", () => ({ scopedMarkSpaceRead: vi.fn() }));
vi.mock("./scopedSpaceQueries", () => ({
  fetchScopedSpaceChannels: vi.fn(),
  fetchScopedSpaceList: vi.fn(),
}));
vi.mock("./scopedSpacesDashboardQuery", () => ({ fetchScopedSpacesDashboard: vi.fn() }));

const SPACE_ID = "a".repeat(64);
const STORE = {} as ScopedSpaceQueryStore;

beforeEach(() => {
  vi.mocked(scopedMarkSpaceRead).mockReset().mockResolvedValue({ spaceId: SPACE_ID, channelIds: [] });
  vi.mocked(fetchScopedSpaceChannels).mockReset().mockResolvedValue(undefined);
  vi.mocked(fetchScopedSpaceList).mockReset().mockResolvedValue(undefined);
  vi.mocked(fetchScopedSpacesDashboard).mockReset().mockResolvedValue(undefined);
});

describe("markScopedSpaceRead", () => {
  it("marks the Space read, then refreshes its channels, the dashboard and the Space list", async () => {
    await markScopedSpaceRead(STORE, SPACE_ID);
    expect(scopedMarkSpaceRead).toHaveBeenCalledWith(SPACE_ID);
    expect(fetchScopedSpaceChannels).toHaveBeenCalledWith(STORE, SPACE_ID);
    expect(fetchScopedSpacesDashboard).toHaveBeenCalledWith(STORE);
    expect(fetchScopedSpaceList).toHaveBeenCalledWith(STORE);
  });

  it("refreshes nothing when the backend refuses the mark", async () => {
    vi.mocked(scopedMarkSpaceRead).mockRejectedValue({ code: "scoped_space_not_found" });
    await expect(markScopedSpaceRead(STORE, SPACE_ID)).rejects.toEqual({ code: "scoped_space_not_found" });
    expect(fetchScopedSpaceChannels).not.toHaveBeenCalled();
    expect(fetchScopedSpacesDashboard).not.toHaveBeenCalled();
    expect(fetchScopedSpaceList).not.toHaveBeenCalled();
  });
});
