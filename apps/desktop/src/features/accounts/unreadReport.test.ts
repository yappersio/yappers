import { beforeEach, describe, expect, it, vi } from "vitest";

import { accountsReportUnread } from "../../bridge/accountsBridge";
import {
  reportAccountUnread,
  resetAccountUnreadReportForTest,
} from "./unreadReport";

vi.mock("../../bridge/accountsBridge", () => ({ accountsReportUnread: vi.fn() }));

beforeEach(() => {
  vi.mocked(accountsReportUnread).mockReset();
  vi.mocked(accountsReportUnread).mockResolvedValue();
  resetAccountUnreadReportForTest();
});

describe("the account unread report", () => {
  it("sends a changed count and skips the same one", async () => {
    reportAccountUnread(3);
    reportAccountUnread(3);
    reportAccountUnread(4);
    await Promise.resolve();
    expect(accountsReportUnread).toHaveBeenCalledTimes(2);
    expect(accountsReportUnread).toHaveBeenNthCalledWith(1, 3);
    expect(accountsReportUnread).toHaveBeenNthCalledWith(2, 4);
  });

  it("retries a refused count on the next change", async () => {
    vi.mocked(accountsReportUnread).mockRejectedValueOnce(new Error("locked"));
    reportAccountUnread(3);
    await Promise.resolve();
    reportAccountUnread(3);
    await Promise.resolve();
    expect(accountsReportUnread).toHaveBeenCalledTimes(2);
  });
});
