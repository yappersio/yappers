import type { ScopedSpaceMember, ScopedSpaceMemberSearch } from "../../bridge/scopedSpacesBridge";

export interface MemberSearchState {
  spaceId: string; query: string; members: readonly ScopedSpaceMember[]; next: string | null;
  status: "loading" | "ready" | "error";
}
type ReadPage = (spaceId: string, query: string, after: string | null, limit: number) => Promise<ScopedSpaceMemberSearch>;
export const MEMBER_SEARCH_DELAY_MS = 200;

/** Debounced indexed search, one bounded page at a time. Old requests cannot replace a new query. */
export class MemberSearch {
  private generation = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private state: MemberSearchState;
  constructor(private readonly spaceId: string, private readonly read: ReadPage,
    private readonly changed: (state: MemberSearchState) => void) {
    this.state = { spaceId, query: "", members: [], next: null, status: "ready" };
  }
  private publish(state: MemberSearchState) { this.state = state; this.changed(state); }
  start(query: string): void {
    this.stop();
    this.publish({ spaceId: this.spaceId, query, members: [], next: null, status: query ? "loading" : "ready" });
    if (query) this.timer = setTimeout(() => void this.page(null), MEMBER_SEARCH_DELAY_MS);
  }
  stop(): void { ++this.generation; clearTimeout(this.timer); }
  more(): void {
    if (this.state.status === "loading" || (!this.state.next && this.state.status !== "error")) return;
    void this.page(this.state.next);
  }
  private async page(after: string | null): Promise<void> {
    const own = this.generation, query = this.state.query;
    this.publish({ ...this.state, status: "loading" });
    try {
      const page = await this.read(this.spaceId, query, after, 50);
      if (own !== this.generation) return;
      const members = new Map(this.state.members.map(member => [member.accountId, member]));
      for (const member of page.members) members.set(member.accountId, member);
      // A broken cursor ends with an error, never a repeated page loop or a false no-match.
      if (page.next !== null && page.next === after) throw new Error("member search cursor did not advance");
      this.publish({ ...this.state, members: [...members.values()], next: page.next, status: "ready" });
    } catch {
      if (own === this.generation) this.publish({ ...this.state, status: "error" });
    }
  }
}
