import { describe, expect, it, vi } from "vitest";

import { SCOPED_MEMBER_PAGE_MAX, type ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

import { createScopedAuthorMembers } from "./scopedAuthorMembers";
import { scopedMembersKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

const member = (accountId: string, displayName = `name ${accountId}`): ScopedSpaceMember => ({
  accountId, isOwner: false, isLocal: false, displayName, membershipOperationId: `op-${accountId}`,
  isAdmin: false, roleIds: [], hasAvatar: false, profileRevision: null, photoHash: null,
  automated: false,
});

function setup(members: (spaceId: string, ids: readonly string[]) => ScopedSpaceMember[] = (_, ids) => ids.map((id) => member(id))) {
  const query = createScopedSpaceQueryStore();
  query.getState().activateAccount("me");
  const read = vi.fn(async (spaceId: string, ids: readonly string[]) => members(spaceId, ids));
  const authors = createScopedAuthorMembers({ query, read });
  return { query, read, authors, rows: (spaceId: string) => authors.store.getState().rows[spaceId] ?? {} };
}

describe("Author rows read by id", () => {
  it("does not lose a bot card that arrives during the initial typer row read", async () => {
    const { authors, read, rows } = setup(() => [member("bot", "Yappers")]);
    let release!: (rows: ScopedSpaceMember[]) => void;
    read.mockImplementationOnce(() => new Promise(resolve => { release = resolve; }));
    authors.lease("me", "space", ["bot"]);
    await Promise.resolve();
    authors.refresh("space", ["bot"]);
    release([{ ...member("bot"), displayName: null }]);
    await authors.settled();
    expect(rows("space").bot?.displayName).toBe("Yappers");
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("reads the authors of every window of a Space once, together", async () => {
    const { read, authors, rows } = setup();
    authors.lease("me", "space", ["a", "b"]);
    authors.lease("me", "space", ["b", "c"]);
    authors.lease("me", "other", ["a"]);
    await authors.settled();
    expect(read).toHaveBeenCalledTimes(2);
    expect(read).toHaveBeenCalledWith("space", ["a", "b", "c"]);
    expect(read).toHaveBeenCalledWith("other", ["a"]);
    expect(Object.keys(rows("space")).sort()).toEqual(["a", "b", "c"]);
    authors.lease("me", "space", ["a", "c"]);
    await authors.settled();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("never reads a row the member list already holds, nor a non-member twice", async () => {
    const { query, read, authors, rows } = setup((_, ids) => ids.filter((id) => id !== "gone").map((id) => member(id)));
    query.getState().replace(scopedMembersKey("space"), {
      kind: "members", spaceId: "space", status: "ready", members: [member("listed")], requestGeneration: 1, errorCode: null,
    });
    authors.lease("me", "space", ["listed", "gone", "new"]);
    await authors.settled();
    expect(read).toHaveBeenCalledWith("space", ["gone", "new"]);
    expect(Object.keys(rows("space"))).toEqual(["new"]);
    authors.lease("me", "space", ["gone"]);
    await authors.settled();
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("reads at most one page per call, however many authors a view shows", async () => {
    const { read, authors } = setup();
    authors.lease("me", "space", Array.from({ length: SCOPED_MEMBER_PAGE_MAX + 20 }, (_, i) => `id-${i}`));
    await authors.settled();
    expect(read.mock.calls.map(([, ids]) => ids.length)).toEqual([SCOPED_MEMBER_PAGE_MAX, 20]);
  });

  it("reads a changed card again, and on a Space change keeps only the rows a view shows", async () => {
    let name = "Lina";
    const { read, authors, rows } = setup((_, ids) => ids.map((id) => member(id, id === "x" ? name : id)));
    const release = authors.lease("me", "space", ["x", "y"]);
    await authors.settled();
    name = "Lina Haddad";
    authors.refresh("space", ["x", "unrelated"]);
    await authors.settled();
    expect(read).toHaveBeenLastCalledWith("space", ["x"]);
    expect(rows("space").x?.displayName).toBe("Lina Haddad");
    release();
    authors.lease("me", "space", ["y"]);
    authors.refresh("space", null);
    await authors.settled();
    expect(read).toHaveBeenLastCalledWith("space", ["y"]);
    expect(Object.keys(rows("space"))).toEqual(["y"]);
  });

  it("starts over for another account", async () => {
    const { authors, rows } = setup();
    authors.lease("me", "space", ["a"]);
    await authors.settled();
    authors.lease("someone-else", "space", ["b"]);
    await authors.settled();
    expect(authors.store.getState().accountId).toBe("someone-else");
    expect(Object.keys(rows("space"))).toEqual(["b"]);
  });
});
