// F1 evidence: a member-list change in the 500-member Space, with 300 messages loaded, and how
// many message rows and author headers render because of it. A DevTools-style commit hook counts
// components per commit (as `ui-cpu.mjs` does), so this measures rows, not just timeline commits.
// Numeric only; no message text is read.
import { chromium } from "playwright-core";
import { previewIds } from "../preview/index.mjs";

const arg = (name, fallback) => {
  const index = process.argv.indexOf(name);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg("--port", "1446"));
const trigger = arg("--trigger", "space");
const named = arg("--named", "true") !== "false";
const spaceId = previewIds.space("crowd-large-space");
const channelId = previewIds.channel("crowd-large-space", "general");

/** Before React loads: counts the components each commit rendered. */
function installRenderCounter() {
  const counts = new Map();
  const named = (fiber) => {
    const type = fiber.type;
    if (type === null || type === undefined) return null;
    if (typeof type === "function") return type.displayName || type.name || null;
    if (typeof type === "object") {
      const inner = type.render ?? type.type;
      return type.displayName || inner?.displayName || inner?.name || null;
    }
    return null;
  };
  const visit = (fiber) => {
    for (let node = fiber; node !== null; node = node.sibling) {
      if ([0, 1, 11, 14, 15].includes(node.tag) && (node.alternate === null || (node.flags & 1) !== 0)) {
        const name = named(node);
        if (name !== null) counts.set(name, (counts.get(name) ?? 0) + 1);
      }
      if (node.child !== null && (node.alternate === null || node.child !== node.alternate.child)) visit(node.child);
    }
  };
  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject(renderer) {
      this.renderers.set(1, renderer);
      return 1;
    },
    checkDCE() {},
    onScheduleFiberRoot() {},
    onCommitFiberRoot(_id, root) {
      if (window.__UI_CPU_COUNTING__) visit(root.current.child);
    },
    onCommitFiberUnmount() {},
    onPostCommitFiberRoot() {},
  };
  window.__UI_CPU_COUNTS__ = {
    reset() {
      counts.clear();
    },
    read() {
      return [...counts].sort((a, b) => b[1] - a[1]);
    },
  };
}

const browser = await chromium.launch({ channel: "msedge", headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
const page = await context.newPage();
const errors = [];
page.on("pageerror", (error) => errors.push(error.message));
page.on("console", (message) => {
  if (message.type() === "error") errors.push(message.text());
});
await page.addInitScript(installRenderCounter);
await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
const query = new URLSearchParams({ scenario: "shell-switcher-many", look: "terminal-dark", locale: "en",
  quality: "full", route: `/spaces/${spaceId}/channels/${channelId}`, run: "none" });
await page.goto(`http://127.0.0.1:${port}/?${query}`);
await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready && window.__HUB_REACT_PROFILE__);
await page.evaluate(() => window.__HUB_PREVIEW__.ready);
await page.evaluate(async ({ spaceId, channelId }) => {
  const resources = performance.getEntriesByType("resource");
  const load = (filename) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${filename}.ts`)).name);
  const [state, messages, queries] = await Promise.all([
    load("scopedSpaceQueryStore"), load("scopedChannelMessagesQuery"), load("scopedSpaceQueries"),
  ]);
  const store = state.scopedSpaceQueryStore;
  // The channel view draws author headers from the Space roster, so load it first.
  await queries.fetchScopedSpaceMembers(store, spaceId);
  const key = `messages:${spaceId}:${channelId}`;
  for (let round = 0; round < 20 && store.getState().entries[key].messages.length < 300; round++) {
    await messages.loadOlderScopedChannelMessages(store, spaceId, channelId);
  }
  if (store.getState().entries[key].messages.length < 300) throw new Error("300-message setup failed");
  window.__MEMBER_DEBUG__ = {
    accountId: store.getState().accountId,
    members: store.getState().entries[`members:${spaceId}`]?.members?.length ?? null,
    generation: store.getState().entries[`members:${spaceId}`]?.requestGeneration ?? null,
    memberArray: store.getState().entries[`members:${spaceId}`]?.members ?? null,
    groups: document.querySelectorAll('[data-scope="space-message-group"]').length,
  };
}, { spaceId, channelId });
await page.waitForTimeout(1200);
// Count only the commits this change causes.
await page.evaluate(() => {
  window.__UI_CPU_COUNTS__.reset();
  window.__UI_CPU_COUNTING__ = true;
});
await page.evaluate(({ accountId, spaceId, trigger, named }) => trigger === "pad"
  ? window.__HUB_PREVIEW__.backend.invoke("preview_pad_members", { spaceId, count: 1, named })
  : window.__HUB_TEST__.emitInvalidated({
    revision: 999_999, accountId, sessionId: 1,
    full: false, fullCause: null, scopes: [{ kind: "space", spaceId }],
  }), { accountId: previewIds.localAccountId, spaceId, trigger, named });
await page.waitForTimeout(1800);
const result = await page.evaluate(async ({ spaceId }) => {
  window.__UI_CPU_COUNTING__ = false;
  const resources = performance.getEntriesByType("resource");
  const load = (filename) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${filename}.ts`)).name);
  const state = await load("scopedSpaceQueryStore");
  const entry = state.scopedSpaceQueryStore.getState().entries[`members:${spaceId}`];
  const counts = Object.fromEntries(window.__UI_CPU_COUNTS__.read());
  const profile = window.__HUB_REACT_PROFILE__.read();
  return {
    rows: counts.ScopedMessageRow ?? 0,
    timelineRows: counts.TimelineRow ?? 0,
    authorGroups: counts.AuthorGroup ?? 0,
    messageGroups: counts.HubMessageGroup ?? 0,
    timeline: counts.ScopedChannelTimeline ?? 0,
    timelineCommits: profile.scopes.timeline?.commits ?? 0,
    desktop: profile.scopes.desktop?.commits ?? 0,
    top: window.__UI_CPU_COUNTS__.read().slice(0, 20),
    debug: { ...window.__MEMBER_DEBUG__, memberArray: undefined,
      sameArray: window.__MEMBER_DEBUG__.memberArray === entry?.members,
      afterMembers: entry?.members?.length ?? null,
      afterGeneration: entry?.requestGeneration ?? null,
      afterStatus: entry?.status ?? null },
  };
}, { spaceId });
console.log(JSON.stringify({ ...result, errors }, null, 2));
await browser.close();
