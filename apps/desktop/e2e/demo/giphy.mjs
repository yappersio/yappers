// GIPHY production-key review story: GIF tab, "Powered By GIPHY" mark, and a GIF
// sent and received in a DM and in a Space channel. Everything goes through the
// real UI; the receiver's arrival is awaited, never assumed. Stickers are the
// user's or the Space's own images, not GIPHY content, so they are not shown.
import { setTimeout as delay } from "node:timers/promises";
import { giphySpace } from "./config.mjs";
import { changeSpace, createSpace, inviteAndJoin, makeFriends, peopleSection } from "./story.mjs";
import { activate, click, nav, typeInto, visible } from "./ui.mjs";

const picker = (page) => page.getByRole("dialog", { name: "Expressions", exact: true });
const tiles = (page) => picker(page).locator('[data-part="gif-grid"] [data-gif-tile]');
const loadedCards = (page) => page.locator('[data-scope="gif-card"][data-part="root"][data-state="loaded"]');

async function openDm(page, peer) {
  await nav(page, "People");
  await activate(peopleSection(page, /^Friends/));
  await click(page, "button", `Message ${peer}`);
  await visible(page.getByRole("textbox", { name: `Message to ${peer}`, exact: true }));
}

// Fails clearly on a keyless build so it is never recorded.
const watched = new WeakSet();
function watchGiphy(page) {
  if (!watched.has(page)) {
    watched.add(page);
    // Status and path only: the request URL carries the key.
    page.on("response", (response) => {
      const url = new URL(response.url());
      if (url.hostname !== "api.giphy.com") return;
      console.error(`GIPHY ${url.pathname} -> HTTP ${response.status()}`);
      // Shape of the first media URLs only (path with long tokens masked, no query).
      response.json().then((body) => {
        for (const item of (body?.data ?? []).slice(0, 2)) {
          for (const key of ["fixed_height", "fixed_height_still"]) {
            const media = new URL(item.images[key].url);
            const path = media.pathname.replace(/[A-Za-z0-9._=-]{24,}/g, (m) => `<${m.slice(0, 3)}..len${m.length}>`);
            console.error(`  ${key}: ${media.hostname}${path} w=${JSON.stringify(item.images[key].width)}`);
          }
        }
      }).catch(() => {});
    });
    page.on("requestfailed", (request) => {
      const url = new URL(request.url());
      if (url.hostname === "api.giphy.com") console.error(`GIPHY ${url.pathname} -> failed: ${request.failure()?.errorText}`);
    });
  }
}
async function waitForGifs(page) {
  watchGiphy(page);
  const deadline = Date.now() + 45_000;
  while (Date.now() < deadline) {
    const note = picker(page).locator('[data-part="gif-note"]');
    if (await note.count() > 0 && await note.first().isVisible()) {
      const text = (await note.first().textContent())?.trim() ?? "";
      if (text.includes("aren't available")) {
        throw new Error("The GIF tab says GIFs are unavailable: this build has no GIPHY key. Rebuild with GIPHY_KEY1 set.");
      }
      throw new Error("The GIF tab shows no results (offline, rate limited or empty); fix before recording.");
    }
    if (await tiles(page).count() > 0 && await tiles(page).first().isVisible()) return;
    await delay(200);
  }
  throw new Error("GIF results did not load in time.");
}

async function openGifTab(page) {
  await page.bringToFront();
  if (!(await picker(page).isVisible())) {
    await activate(page.getByRole("button", { name: "Emoji, GIFs and stickers", exact: true }));
    await visible(picker(page));
  }
  watchGiphy(page);
  const tab = picker(page).getByRole("radio", { name: "GIFs", exact: true });
  if ((await tab.getAttribute("aria-checked")) !== "true") await activate(tab);
  // Only shown when connection privacy asks first; tick "don't ask again" so one
  // preflight answer covers the recorded scenes.
  await delay(800);
  const privacy = page.getByRole("dialog", { name: /^GIPHY will see your IP address/ });
  if (await privacy.isVisible()) {
    await activate(privacy.getByRole("checkbox", { name: "Don't ask again this session" }));
    await activate(privacy.getByRole("button", { name: "Continue", exact: true }));
  }
  await waitForGifs(page);
  await visible(picker(page).locator('[data-part="attribution"] img.hub-giphy-mark'));
}

async function closePicker(page) {
  if (await picker(page).isVisible()) {
    await page.keyboard.press("Escape");
    await picker(page).waitFor({ state: "hidden" });
  }
}

async function sendGif(page, query) {
  await openGifTab(page);
  await typeInto(picker(page).locator('[data-part="gif"] input'), query);
  await waitForGifs(page);
  const before = await loadedCards(page).count();
  // The masonry grid reflows while previews load, so the tile never reads as stable: wait for it to
  // show, then point at it and click without the stability wait.
  const tile = tiles(page).first();
  await visible(tile);
  await delay(1_500);
  await tile.scrollIntoViewIfNeeded().catch(() => {});
  await tile.hover({ force: true }).catch(() => {});
  await delay(800);
  await tile.click({ force: true, delay: 100 });
  await delay(1_200);
  await closePicker(page);
  await awaitGif(page, before);
}

// A new GIF card whose image really loaded from GIPHY.
async function awaitGif(page, before) {
  const deadline = Date.now() + 90_000;
  while (Date.now() < deadline) {
    if (await loadedCards(page).count() > before) {
      const image = loadedCards(page).last().locator("img");
      if (await image.evaluate((img) => img.complete && img.naturalWidth > 0).catch(() => false)) return;
    }
    await delay(250);
  }
  throw new Error("The GIF did not appear with a loaded image.");
}

export async function playGiphyStory(ctx) {
  const [alice, bob] = ctx.pages;
  const quiet = { ...ctx, shot: ctx.quiet };
  const space = giphySpace;

  // Before recording: friendship, Space, membership, and the keyless-build preflight.
  await makeFriends(quiet, 0, 1);
  await ctx.quiet("create-space", 0, () => createSpace(alice, space));
  await inviteAndJoin(quiet, 0, 1, space);
  await ctx.quiet("preflight-gif-tab", 0, async () => {
    await openDm(alice, "Bob");
    await openGifTab(alice);
    await closePicker(alice);
  });

  await ctx.shot("giphy-dm-picker", 0, async () => {
    await openDm(alice, "Bob");
    await openGifTab(alice);
    await delay(2_000);
  });
  await ctx.shot("giphy-dm-send", 0, () => sendGif(alice, "hello"));
  await ctx.shot("giphy-dm-bob", 1, async () => {
    await openDm(bob, "Alice");
    await awaitGif(bob, 0);
  });
  await ctx.shot("giphy-space-picker", 0, async () => {
    await changeSpace(alice, space);
    await openGifTab(alice);
    await delay(2_000);
  });
  await ctx.shot("giphy-space-send", 0, () => sendGif(alice, "celebrate"));
  await ctx.shot("giphy-space-bob", 1, async () => {
    await changeSpace(bob, space);
    await awaitGif(bob, 0);
  });
}
