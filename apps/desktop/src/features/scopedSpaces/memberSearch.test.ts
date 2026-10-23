import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ScopedSpaceMember, ScopedSpaceMemberSearch } from "../../bridge/scopedSpacesBridge";
import { MEMBER_SEARCH_DELAY_MS, MemberSearch, type MemberSearchState } from "./memberSearch";

const member = (index: number) => ({ accountId: `member-${index}`, displayName: `Member ${index}` } as ScopedSpaceMember);
const deferred = () => {
  let resolve!: (value: ScopedSpaceMemberSearch) => void;
  const promise = new Promise<ScopedSpaceMemberSearch>(r => { resolve = r; });
  return { resolve, promise };
};
describe("member index search", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  it("debounces typing and reaches the last member of 5,000 without loading the prefix", async () => {
    const read = vi.fn(async () => ({ members: [member(4999)], next: null }));
    let state!: MemberSearchState;
    const search = new MemberSearch("space", read, value => { state = value; });
    for (const query of ["M", "Me", "Member 4999"]) search.start(query);
    expect(read).not.toHaveBeenCalled();
    expect(state.status).toBe("loading");
    await vi.advanceTimersByTimeAsync(MEMBER_SEARCH_DELAY_MS);
    expect(read).toHaveBeenCalledExactlyOnceWith("space", "Member 4999", null, 50);
    expect(state.members[0]?.accountId).toBe("member-4999");
  });
  it("keeps an empty continuation page searchable and bounds concurrent page reads", async () => {
    const later = deferred();
    const read = vi.fn().mockResolvedValueOnce({ members: [], next: "cursor" }).mockReturnValueOnce(later.promise);
    let state!: MemberSearchState;
    const search = new MemberSearch("space", read, value => { state = value; });
    search.start("Member");
    await vi.advanceTimersByTimeAsync(MEMBER_SEARCH_DELAY_MS);
    expect(state).toMatchObject({ status: "ready", next: "cursor", members: [] });
    search.more(); search.more();
    expect(read).toHaveBeenCalledTimes(2);
    expect(read).toHaveBeenLastCalledWith("space", "Member", "cursor", 50);
    later.resolve({ members: [member(4999)], next: null });
    await vi.advanceTimersByTimeAsync(0);
    expect(state).toMatchObject({ status: "ready", next: null, members: [member(4999)] });
  });
  it("ignores responses after a new query, clearing or disposal", async () => {
    const old = deferred();
    const read = vi.fn().mockReturnValueOnce(old.promise).mockResolvedValue({ members: [member(2)], next: null });
    let state!: MemberSearchState;
    const search = new MemberSearch("space", read, value => { state = value; });
    search.start("old"); await vi.advanceTimersByTimeAsync(MEMBER_SEARCH_DELAY_MS);
    search.start("new"); await vi.advanceTimersByTimeAsync(MEMBER_SEARCH_DELAY_MS);
    old.resolve({ members: [member(1)], next: null }); await vi.advanceTimersByTimeAsync(0);
    expect(state.members).toEqual([member(2)]);
    search.start(""); search.more();
    expect(state).toMatchObject({ query: "", members: [], status: "ready" });
    search.start("disposed"); search.stop();
    await vi.advanceTimersByTimeAsync(MEMBER_SEARCH_DELAY_MS);
    expect(read).toHaveBeenCalledTimes(2);
  });
  it("retains results on failure and retries the same cursor only on demand", async () => {
    const read = vi.fn().mockResolvedValueOnce({ members: [member(1)], next: "cursor" })
      .mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce({ members: [member(2)], next: null });
    let state!: MemberSearchState;
    const search = new MemberSearch("space", read, value => { state = value; });
    search.start("Member"); await vi.advanceTimersByTimeAsync(MEMBER_SEARCH_DELAY_MS);
    search.more(); await vi.advanceTimersByTimeAsync(0);
    expect(state).toMatchObject({ status: "error", next: "cursor", members: [member(1)] });
    await vi.advanceTimersByTimeAsync(60_000); expect(read).toHaveBeenCalledTimes(2);
    search.more(); await vi.advanceTimersByTimeAsync(0);
    expect(state.members).toEqual([member(1), member(2)]);
  });
});
