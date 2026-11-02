import { describe, expect, it, vi } from "vitest";

import {
  STALL_PAGES, SHARED_RETAINED_PAGES,
  createSharedContent,
  sharedKindStalled,
  sharedListFooter,
  sharedListView,
  type SharedContent,
  type SharedKindState,
  type SharedPage,
} from "./sharedContentController";
import { visibleSharedRows, type SharedContentKind, type SharedRow } from "./sharedContentModel";

type Row = SharedRow<null>;

const row = (key: string, fileName = `${key}.pdf`): Row => ({
  kind: "file",
  key,
  createdAtMs: 1,
  fileName,
  mediaType: "application/pdf",
  sizeBytes: 10,
  origin: null,
});

interface Read {
  kind: SharedContentKind;
  cursor: string | null;
  limit: number;
  resolve(page: SharedPage<Row>): void;
  reject(error: unknown): void;
}

/** A backend that answers only when the test says so, recording every read. */
function manualLoader() {
  const reads: Read[] = [];
  const load = vi.fn(
    (kind: SharedContentKind, cursor: string | null, limit: number) =>
      new Promise<SharedPage<Row>>((resolve, reject) => {
        reads.push({ kind, cursor, limit, resolve, reject });
      }),
  );
  return { reads, load };
}

function panel(options: { stallPages?: number; pageSize?: number } = {}) {
  const loader = manualLoader();
  const content: SharedContent<Row> = createSharedContent<Row>({ load: loader.load, ...options });
  const kind = (which: SharedContentKind = "files") => content.store.getState().kinds[which];
  return { content, loader, kind };
}

/** Lets the controller's promise chains run. */
async function settle() {
  for (let round = 0; round < 6; round += 1) await Promise.resolve();
}

async function answer(loader: ReturnType<typeof manualLoader>, index: number, page: SharedPage<Row>) {
  loader.reads[index]?.resolve(page);
  await settle();
}

describe("reading a tab", () => {
  it("reads the first page on the first visit, and never again on a return", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    expect(kind().status).toBe("loading");
    expect(loader.reads).toHaveLength(1);
    expect(loader.reads[0]).toMatchObject({ kind: "files", cursor: null, limit: 30 });
    await answer(loader, 0, { rows: [row("a"), row("b")], next: "c1" });
    expect(kind()).toMatchObject({ status: "ready", cursor: "c1" });
    expect(kind().rows.map((entry) => entry.key)).toEqual(["a", "b"]);

    content.select("links");
    content.select("files");
    expect(loader.reads.map((read) => read.kind)).toEqual(["files", "links"]);
  });

  it("keeps each tab's rows apart, whichever answers first", async () => {
    const { content, loader, kind } = panel();
    content.select("media");
    content.select("files");
    await answer(loader, 1, { rows: [row("f1")], next: null });
    await answer(loader, 0, { rows: [row("m1")], next: null });
    expect(kind("media").rows.map((entry) => entry.key)).toEqual(["m1"]);
    expect(kind("files").rows.map((entry) => entry.key)).toEqual(["f1"]);
    expect(content.store.getState().active).toBe("files");
  });

  it("appends older pages on the exact cursor, each row once, and stops once the oldest is read", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("a"), row("b")], next: "9007199254740993" });
    content.loadMore("files");
    expect(loader.reads[1]).toMatchObject({ cursor: "9007199254740993" });
    await answer(loader, 1, { rows: [row("b"), row("c")], next: null });
    expect(kind().rows.map((entry) => entry.key)).toEqual(["a", "b", "c"]);
    expect(kind().cursor).toBeNull();
    content.loadMore("files");
    expect(loader.reads).toHaveLength(2);
  });

  it("issues one read for a double trigger", async () => {
    const { content, loader } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("a")], next: "c1" });
    content.loadMore("files");
    content.loadMore("files");
    content.loadMore("files");
    expect(loader.reads).toHaveLength(2);
  });

  it("asks for the first page when a tab is asked to load before it was ever read", async () => {
    const { content, loader } = panel();
    content.loadMore("links");
    expect(loader.reads[0]).toMatchObject({ kind: "links", cursor: null });
  });
});

describe("a page with nothing in it", () => {
  it("keeps its cursor, so the list asks again", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [], next: "c1" });
    expect(kind()).toMatchObject({ status: "ready", cursor: "c1", dry: 1 });
    expect(kind().rows).toEqual([]);
    content.loadMore("files");
    expect(loader.reads[1]).toMatchObject({ cursor: "c1" });
  });

  it("stops asking by itself after STALL_PAGES dry pages, and goes on when forced", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    for (let page = 0; page < STALL_PAGES; page += 1) {
      await answer(loader, page, { rows: [], next: `c${page}` });
      if (page < STALL_PAGES - 1) content.loadMore("files");
    }
    expect(sharedKindStalled(kind())).toBe(true);
    content.loadMore("files");
    expect(loader.reads).toHaveLength(STALL_PAGES);

    content.loadMore("files", { force: true });
    expect(loader.reads).toHaveLength(STALL_PAGES + 1);
    expect(loader.reads.at(-1)).toMatchObject({ cursor: `c${STALL_PAGES - 1}` });
    await answer(loader, STALL_PAGES, { rows: [row("late")], next: null });
    expect(kind()).toMatchObject({ dry: 0, cursor: null });
    expect(sharedKindStalled(kind())).toBe(false);
  });

  it("counts a page whose rows the search hides as dry, and a new search starts fresh", async () => {
    const { content, loader, kind } = panel({ stallPages: 2 });
    content.select("files");
    await answer(loader, 0, { rows: [row("a", "alpha.pdf")], next: "c1" });
    content.setQuery("zzz");
    content.loadMore("files");
    await answer(loader, 1, { rows: [row("b", "beta.pdf")], next: "c2" });
    content.loadMore("files");
    await answer(loader, 2, { rows: [row("c", "gamma.pdf")], next: "c3" });
    expect(sharedKindStalled(kind(), 2)).toBe(true);
    content.setQuery("beta");
    expect(kind().dry).toBe(0);
    expect(sharedKindStalled(kind(), 2)).toBe(false);
  });
});

describe("the search", () => {
  it("filters what is read without asking the backend again", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, {
      rows: [row("a", "plan.pdf"), row("b", "photo.png"), row("c", "Plan B.txt")],
      next: null,
    });
    content.setQuery("plan");
    expect(loader.reads).toHaveLength(1);
    const shown = visibleSharedRows(kind().rows, content.store.getState().query);
    expect(shown.map((entry) => entry.key)).toEqual(["a", "c"]);
    content.setQuery("");
    expect(visibleSharedRows(kind().rows, content.store.getState().query)).toHaveLength(3);
  });
});

describe("a failure", () => {
  it("shows the first page's failure with its code, and a retry reads the first page again", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    loader.reads[0]?.reject({ code: "message_history_failed" });
    await settle();
    expect(kind()).toMatchObject({ status: "error", errorCode: "message_history_failed", failedFirst: true });
    content.loadMore("files");
    expect(loader.reads).toHaveLength(1);
    content.retry("files");
    expect(loader.reads[1]).toMatchObject({ cursor: null });
    await answer(loader, 1, { rows: [row("a")], next: null });
    expect(kind()).toMatchObject({ status: "ready", errorCode: null });
  });

  it("keeps the rows and the cursor when a later page fails, and a retry resumes there", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("a")], next: "c1" });
    content.loadMore("files");
    loader.reads[1]?.reject({ code: "scoped_network_unavailable" });
    await settle();
    expect(kind()).toMatchObject({ status: "error", failedFirst: false, cursor: "c1" });
    expect(kind().rows).toHaveLength(1);
    // It never repeats by itself.
    content.loadMore("files");
    expect(loader.reads).toHaveLength(2);
    content.retry("files");
    expect(loader.reads[2]).toMatchObject({ cursor: "c1" });
    await answer(loader, 2, { rows: [row("b")], next: null });
    expect(kind().rows.map((entry) => entry.key)).toEqual(["a", "b"]);
  });

  it("reads a rejection without a code as an unavailable backend", async () => {
    const { content, loader, kind } = panel();
    content.select("links");
    loader.reads[0]?.reject(new Error("boom"));
    await settle();
    expect(kind("links").errorCode).toBe("backend_unavailable");
  });
});

describe("what was shared meanwhile", () => {
  it("replaces the loaded page and uses its fresh frontier", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("b"), row("c")], next: "c1" });
    content.refreshNewest();
    expect(loader.reads[1]).toMatchObject({ cursor: null });
    await answer(loader, 1, { rows: [row("a"), row("b")], next: "c1" });
    expect(kind().rows.map((entry) => entry.key)).toEqual(["a", "b"]);
    expect(kind().cursor).toBe("c1");
  });

  it("reads only the tabs already read", async () => {
    const { content, loader } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [], next: null });
    content.refreshNewest();
    expect(loader.reads.map((read) => read.kind)).toEqual(["files", "files"]);
  });

  it("starts the list over when the newest page has nothing in common with it (a gap may lie between)", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("old1"), row("old2")], next: "c1" });
    content.refreshNewest();
    await answer(loader, 1, { rows: [row("n1"), row("n2")], next: "c9" });
    expect(kind().rows.map((entry) => entry.key)).toEqual(["n1", "n2"]);
    expect(kind().cursor).toBe("c9");
  });

  it("waits for a read that is running, then reads the newest page", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("b")], next: "c1" });
    content.loadMore("files");
    content.refreshNewest();
    expect(loader.reads).toHaveLength(2);
    await answer(loader, 1, { rows: [row("a0")], next: null });
    expect(loader.reads).toHaveLength(3);
    expect(loader.reads[2]).toMatchObject({ cursor: null });
    await answer(loader, 2, { rows: [row("z"), row("b")], next: "fresh-next" });
    expect(loader.reads[3]).toMatchObject({ cursor: "fresh-next" });
    await answer(loader, 3, { rows: [row("a0")], next: null });
    expect(kind().rows.map((entry) => entry.key)).toEqual(["z", "b", "a0"]);
  });

  it("stays silent when the refresh fails: what is shown stays", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("a")], next: null });
    content.refreshNewest();
    loader.reads[1]?.reject({ code: "scoped_network_unavailable" });
    await settle();
    expect(kind()).toMatchObject({ status: "ready", errorCode: null });
    expect(kind().rows).toHaveLength(1);
  });
});

describe("reconciling loaded ranges", () => {
  it("replaces edited links and removes deleted links", async () => {
    const { content, loader, kind } = panel();
    const link = (key: string, url: string): Row => ({
      kind: "link", key, url, createdAtMs: 1, origin: null,
    });
    content.select("links");
    await answer(loader, 0, { rows: [link("same", "https://old.example"),
      link("deleted", "https://gone.example")], next: null });
    content.refreshNewest();
    await answer(loader, 1, { rows: [link("same", "https://new.example")], next: null });
    expect(kind("links").rows).toEqual([link("same", "https://new.example")]);
  });

  it("reconciles older pages and coalesces refresh bursts", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("a"), row("deleted")], next: "old-next" });
    content.loadMore("files");
    await answer(loader, 1, { rows: [row("b", "before.pdf")], next: "old-end" });
    content.refreshNewest(); content.refreshNewest(); content.refreshNewest();
    expect(loader.reads).toHaveLength(3);
    await answer(loader, 2, { rows: [row("a")], next: "new-next" });
    expect(kind().rows).toHaveLength(3);
    await answer(loader, 3, { rows: [row("b", "after.pdf")], next: "new-end" });
    expect(kind().rows).toMatchObject([{ fileName: "a.pdf" }, { fileName: "after.pdf" }]);
    expect(kind().cursor).toBe("new-end");
    expect(loader.reads).toHaveLength(5);
    await answer(loader, 4, { rows: [], next: null });
    expect(kind().rows).toEqual([]);
    expect(kind().cursor).toBeNull();
  });
  it("discards partial refreshes if an older page fails", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("a")], next: "next" });
    content.loadMore("files");
    await answer(loader, 1, { rows: [row("b")], next: null });
    content.refreshNewest();
    await answer(loader, 2, { rows: [row("new")], next: "next" });
    loader.reads[3].reject(new Error("offline")); await settle();
    expect(kind().rows.map(r => r.key)).toEqual(["a", "b"]);
    expect(kind().cursor).toBeNull();
  });
});

describe("what a tab shows", () => {
  const kind = (overrides: Partial<SharedKindState<Row>> = {}): SharedKindState<Row> => ({
    rows: [],
    cursor: null,
    status: "ready",
    errorCode: null,
    failedFirst: false, startPage: 0, readingPrevious: false,
    dry: 0,
    ...overrides,
  });

  it("waits while the first page is on its way, and shows the first page's failure", () => {
    expect(sharedListView(kind({ status: "idle" }), 0)).toEqual({ kind: "loading" });
    expect(sharedListView(kind({ status: "loading" }), 0)).toEqual({ kind: "loading" });
    expect(sharedListView(kind({ status: "error", failedFirst: true }), 0)).toEqual({ kind: "failed" });
  });

  it("tells nothing shared from a search that hides everything, and whether older messages remain", () => {
    expect(sharedListView(kind(), 0)).toEqual({ kind: "empty", more: false });
    expect(sharedListView(kind({ cursor: "c1" }), 0)).toEqual({ kind: "empty", more: true });
    expect(sharedListView(kind({ rows: [row("a")] }), 0)).toEqual({ kind: "no-match", more: false });
    expect(sharedListView(kind({ rows: [row("a")], cursor: "c1" }), 0)).toEqual({ kind: "no-match", more: true });
  });

  it("shows the rows once any is visible, also while the next page reads or failed", () => {
    expect(sharedListView(kind({ rows: [row("a")] }), 1)).toEqual({ kind: "rows" });
    expect(sharedListView(kind({ rows: [row("a")], status: "more", cursor: "c1" }), 1)).toEqual({ kind: "rows" });
    expect(sharedListView(kind({ rows: [row("a")], status: "error", cursor: "c1" }), 1)).toEqual({ kind: "rows" });
  });

  it("puts the right footer under the rows", () => {
    expect(sharedListFooter(kind({ status: "more", cursor: "c1" }), 3)).toBe("looking");
    expect(sharedListFooter(kind({ status: "error", cursor: "c1" }), 3)).toBe("failed");
    expect(sharedListFooter(kind({ status: "error", failedFirst: true }), 0)).toBe("none");
    expect(sharedListFooter(kind({ cursor: "c1" }), 3)).toBe("sentinel");
    expect(sharedListFooter(kind({ cursor: "c1", dry: STALL_PAGES }), 3)).toBe("stalled");
    expect(sharedListFooter(kind(), 3)).toBe("end");
    expect(sharedListFooter(kind(), 0)).toBe("none");
    expect(sharedListFooter(kind({ status: "loading" }), 0)).toBe("none");
    expect(sharedListFooter(kind({ status: "idle" }), 0)).toBe("none");
  });
});

describe("rows the panel hides (test round 1, T29j: a blocked author's files)", () => {
  const hiddenPanel = (blocked: Set<string>, options: { stallPages?: number } = {}) => {
    const loader = manualLoader();
    const content: SharedContent<Row> = createSharedContent<Row>({
      load: loader.load,
      // The keys name their author: "b-..." is a blocked author's.
      hidden: (entry) => blocked.has(entry.key.split("-")[0] ?? ""),
      ...options,
    });
    const kind = (which: SharedContentKind = "files") => content.store.getState().kinds[which];
    return { content, loader, kind };
  };

  it("keeps hidden rows in what it read, so an unblock needs no new read", async () => {
    const blocked = new Set(["b"]);
    const { content, loader, kind } = hiddenPanel(blocked);
    content.select("files");
    await answer(loader, 0, { rows: [row("a-1"), row("b-1"), row("a-2")], next: null });
    expect(kind().rows.map((entry) => entry.key)).toEqual(["a-1", "b-1", "a-2"]);
    blocked.clear();
    expect(loader.reads).toHaveLength(1);
    expect(kind().rows).toHaveLength(3);
  });

  it("counts a page of only hidden rows as one that added nothing, and stops asking by itself", async () => {
    const { content, loader, kind } = hiddenPanel(new Set(["b"]), { stallPages: 2 });
    content.select("files");
    await answer(loader, 0, { rows: [row("b-1"), row("b-2")], next: "c1" });
    expect(kind().dry).toBe(1);
    content.loadMore("files");
    await answer(loader, 1, { rows: [row("b-3")], next: "c2" });
    expect(kind().dry).toBe(2);
    expect(sharedKindStalled(kind(), 2)).toBe(true);
    content.loadMore("files");
    expect(loader.reads).toHaveLength(2);
    content.loadMore("files", { force: true });
    expect(loader.reads).toHaveLength(3);
  });

  it("does not count a page as dry when it adds one row the panel shows", async () => {
    const { content, loader, kind } = hiddenPanel(new Set(["b"]));
    content.select("files");
    await answer(loader, 0, { rows: [row("b-1"), row("b-2")], next: "c1" });
    expect(kind().dry).toBe(1);
    content.loadMore("files");
    await answer(loader, 1, { rows: [row("b-3"), row("a-1")], next: "c2" });
    expect(kind().dry).toBe(0);
  });

  it("reads who is hidden at each page: a block while the panel is open counts from the next one", async () => {
    const blocked = new Set<string>();
    const { content, loader, kind } = hiddenPanel(blocked);
    content.select("files");
    await answer(loader, 0, { rows: [row("b-1")], next: "c1" });
    expect(kind().dry).toBe(0);
    blocked.add("b");
    content.loadMore("files");
    await answer(loader, 1, { rows: [row("b-2")], next: "c2" });
    expect(kind().dry).toBe(1);
  });

  it("has no opinion of its own: with no predicate every row counts", async () => {
    const { content, loader, kind } = panel();
    content.select("files");
    await answer(loader, 0, { rows: [row("b-1")], next: "c1" });
    expect(kind().dry).toBe(0);
  });

  it("tells a tab whose files are all hidden from one a search found nothing in", () => {
    const state = (rows: Row[]): SharedKindState<Row> => ({
      rows,
      cursor: null,
      status: "ready",
      errorCode: null,
      failedFirst: false, startPage: 0, readingPrevious: false,
      dry: 0,
    });
    // Three rows read, all a blocked author's: as empty as if nothing was shared.
    expect(sharedListView(state([row("b-1"), row("b-2"), row("b-3")]), 0, 0)).toEqual({
      kind: "empty",
      more: false,
    });
    // Rows the panel shows that a search hides are a search's own "nothing matches".
    expect(sharedListView(state([row("a-1")]), 0, 1)).toEqual({ kind: "no-match", more: false });
    // Left out, the count of unhidden rows is all the rows.
    expect(sharedListView(state([row("a-1")]), 0)).toEqual({ kind: "no-match", more: false });
  });
});


it("bounds retained pages, reloads evicted cursors in both directions and retries the exact failed page", async () => {
  const { content, loader, kind } = panel();
  content.select("files");
  for (let i = 0; i < 9; i++) {
    if (i > 0) content.loadMore("files");
    await answer(loader, i, { rows: [row(String(i))], next: `cursor-${i + 1}` });
    expect(kind().rows.length).toBeLessThanOrEqual(SHARED_RETAINED_PAGES);
  }
  expect(kind().startPage).toBe(4);
  expect(kind().rows[0]?.key).toBe("4");
  content.loadPrevious("files");
  expect(loader.reads[9]?.cursor).toBe("cursor-3");
  loader.reads[9]!.reject(new Error("failed")); await settle();
  expect(kind().startPage).toBe(4);
  expect(kind().rows).toHaveLength(5);
  content.retry("files");
  expect(loader.reads[10]?.cursor).toBe("cursor-3");
  await answer(loader, 10, { rows: [row("3")], next: "cursor-4" });
  expect(kind().rows.map(row => row.key)).toEqual(["3", "4", "5", "6", "7"]);
  content.loadMore("files");
  expect(loader.reads[11]?.cursor).toBe("cursor-8");
  await answer(loader, 11, { rows: [row("8")], next: "cursor-9" });
  content.refreshNewest();
  for (let i = 0; i < 5; i++) {
    expect(loader.reads[12 + i]?.cursor).toBe(`cursor-${4 + i}`);
    await answer(loader, 12 + i, { rows: [row(String(4 + i))], next: `cursor-${5 + i}` });
  }
  expect(loader.reads).toHaveLength(17);
  expect(kind().rows).toHaveLength(5);
});
