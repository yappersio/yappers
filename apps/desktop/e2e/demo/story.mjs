// All visible actions use the real product UI. No invoke(), store injection,
// preview backend, synthetic delivery ticks, or fake participants.
import { setTimeout as delay } from "node:timers/promises";
import assert from "node:assert/strict";
import { cast, spaces, demoFileName, offlineFileName } from "./config.mjs";
import { activate, click, closeDialog, nav, pasteInto, typeInto, visible } from "./ui.mjs";

// Relay includes delivery metadata inside the message paragraph; exact getByText
// would reject a real message only in that theme.
const message = (page, text) => page.locator('[data-scope="message-row"][data-part="body"]').filter({ hasText: text });

async function textChannel(page, name) {
  await page.bringToFront();
  const link = page.locator('[data-scope="channel-row"][data-part="link"]')
    .filter({ has: page.getByText(name, { exact: true }) });
  await activate(link);
  await visible(page.getByRole("textbox", { name: `Message #${name}`, exact: true }));
}

async function spaceMenu(page, space, action) {
  await click(page, "button", `${space.name} menu`);
  await click(page, "menuitem", action);
}

export async function changeSpace(page, space) {
  await page.bringToFront();
  await activate(page.locator(`[data-switcher-item][data-kind="space"][aria-label^="${space.name}"]`));
  await textChannel(page, space.text);
}

export async function createSpace(page, space) {
  await page.bringToFront();
  await activate(page.locator('[data-switcher-item="create"]'));
  await typeInto(page.getByRole("textbox", { name: "Space name", exact: true }), space.name);
  await click(page, "button", "Create");
  await visible(page.getByRole("button", { name: `${space.name} menu`, exact: true }));
  for (const [name, kind] of [[space.text, "text"], [space.voice, "voice"]]) {
    await spaceMenu(page, space, "Create channel");
    await typeInto(page.getByRole("textbox", { name: "Channel name", exact: true }), name);
    if (kind === "voice") {
      const card = page.locator('[data-scope="choice-cards"][data-part="item"]:has(input[value="voice"])');
      await activate(card);
    }
    await click(page, "button", "Create");
    await page.getByRole("dialog", { name: "Create a channel", exact: true }).waitFor({ state: "hidden" });
  }
  await textChannel(page, space.text);
}

/** People sections (Friends, Pending, ...) may render as links, tabs or buttons. */
export function peopleSection(page, name) {
  return page.getByRole("link", { name }).or(page.getByRole("tab", { name })).or(page.getByRole("button", { name })).first();
}

async function friendCode(page) {
  await page.bringToFront();
  await nav(page, "People");
  const code = await visible(page.locator('[data-scope="short-code"][data-kind="friend"] [data-part="code"]'), 60_000);
  const value = (await code.textContent()).trim();
  if (!/^[A-Z0-9]{5}-[A-Z0-9]{5}$/.test(value)) throw new Error("Friend code is not ready");
  return value;
}

export async function makeFriends(ctx, from, to) {
  const sender = ctx.pages[from];
  const receiver = ctx.pages[to];
  const code = await friendCode(receiver);
  await ctx.shot(`friend-request-${from}-${to}`, from, async () => {
    await nav(sender, "People");
    await click(sender, "button", "Add person");
    await typeInto(sender.getByRole("textbox", { name: "Friend code or invite", exact: true }), code);
    // The dialog looks the short code up first, then offers the request.
    await click(sender, "button", "Find");
    await visible(sender.getByRole("button", { name: "Send request", exact: true }), 90_000);
    await click(sender, "button", "Send request");
    await sender.getByRole("dialog", { name: "Add person", exact: true }).waitFor({ state: "hidden", timeout: 90_000 });
  });
  await ctx.shot(`friend-accept-${to}-${from}`, to, async () => {
    await nav(receiver, "People");
    await activate(peopleSection(receiver, /^Pending/));
    await click(receiver, "button", `Accept ${cast[from].name}`);
    await receiver.getByRole("button", { name: `Accept ${cast[from].name}`, exact: true })
      .waitFor({ state: "hidden", timeout: 90_000 });
    await activate(peopleSection(receiver, /^Friends/));
    await visible(receiver.getByRole("button", { name: `Message ${cast[from].name}`, exact: true }), 60_000);
  });
  await nav(sender, "People");
  await activate(peopleSection(sender, /^Friends/));
  await visible(sender.getByRole("button", { name: `Message ${cast[to].name}`, exact: true }), 60_000);
}

export async function inviteAndJoin(ctx, owner, guest, space) {
  const a = ctx.pages[owner];
  const b = ctx.pages[guest];
  const guestName = cast[guest].name;
  const ownerName = cast[owner].name;
  // Each friend gets their own invite, delivered as a message in your DM.
  await ctx.shot(`invite-${owner}-${guest}-${space.text}`, owner, async () => {
    await spaceMenu(a, space, "Invite people");
    await click(a, "button", `Invite ${guestName}`);
    await visible(a.getByText("Message delivered.", { exact: true }).first(), 90_000);
    await closeDialog(a);
  });
  await ctx.shot(`join-${guest}-${space.text}`, guest, async () => {
    await nav(b, "People");
    await activate(peopleSection(b, /^Friends/));
    await click(b, "button", `Message ${ownerName}`);
    const join = b.getByRole("button", { name: `Join ${space.name}`, exact: true });
    await visible(join, 120_000);
    await activate(join);
    // The card opens Join a Space with the invite filled in; confirm it there.
    const dialog = b.getByRole("dialog", { name: "Join a Space", exact: true });
    await visible(dialog.getByRole("button", { name: "Join", exact: true }), 60_000);
    await activate(dialog.getByRole("button", { name: "Join", exact: true }));
    await dialog.waitFor({ state: "hidden", timeout: 120_000 });
    await textChannel(b, space.text);
  });
}

async function say(ctx, sender, space, text, index) {
  await ctx.shot(`chat-${space.text}-${index}`, sender, async () => {
    const page = ctx.pages[sender];
    const field = page.getByRole("textbox", { name: `Message #${space.text}`, exact: true });
    await typeInto(field, text);
    await field.press("Enter");
    await visible(message(page, text), 60_000);
  });
  // Verify real remote arrival. Never substitute a locally queued row for delivery.
  for (let i = 0; i < ctx.pages.length; i++) {
    if (i === sender || ctx.pages[i] === null) continue;
    await ctx.pages[i].bringToFront();
    await visible(message(ctx.pages[i], text), 90_000);
  }
}

async function download(page, name) {
  const card = await visible(page.locator('[data-scope="space-attachment"][data-part="root"]').filter({ hasText: name }), 120_000);
  await activate(card.getByRole("button", { name: "Download", exact: true }));
  await visible(page.locator('[data-scope="space-attachment"][data-attachment-state="available"]').filter({ hasText: name }), 120_000);
}

async function offlineCatchUp(ctx, space) {
  await say(ctx, 0, space, "I'll be offline for a minute. Keep planning — I'll catch up when I'm back.", "going-offline");
  // Close-to-tray is not offline. Stop the actual owned process and await its exit.
  // Keep membership, account identity, WebView profile and the complete data directory.
  await ctx.disconnect(0);
  const missed = [
    [1, "Alice is offline. Let's finish the weekend plan."],
    [2, "Sure. I'll bring the camera."],
    [1, "Meet at the riverside cafe at ten?"],
    [2, "Ten works. I'll book a table for three."],
    [1, "I'll handle the walking route."],
    [2, "Let's keep it short if the weather turns."],
    [1, "I added a backup stop near the station."],
    [2, "Perfect. We can decide over coffee."],
    [1, "I'll share the updated checklist here."],
    [2, "Everything will be here for Alice when she returns."],
  ];
  for (let i = 0; i < missed.length; i++) await say(ctx, missed[i][0], space, missed[i][1], `offline-${i + 1}`);
  await ctx.pages[1].bringToFront();
  await click(ctx.pages[1], "button", "Attach files");
  await ctx.pause(`In Bob's native file picker choose ${ctx.offlineFile}. Then press Enter here. Alice is still stopped; recording is OFF.`);
  await visible(ctx.pages[1].getByText(offlineFileName, { exact: true }));
  await ctx.shot("offline-share-file", 1, async () => {
    await click(ctx.pages[1], "button", "Send");
    await visible(ctx.pages[1].locator('[data-scope="space-attachment"][data-part="root"]').filter({ hasText: offlineFileName }));
  });
  await ctx.shot("kevin-downloads-offline-file", 2, () => download(ctx.pages[2], offlineFileName));
  // A real restart, never a page reload or a replacement account.
  await ctx.restart(0);
  await ctx.shot("alice-catches-up", 0, async () => {
    await changeSpace(ctx.pages[0], space);
    for (const [, text] of missed) await visible(message(ctx.pages[0], text), 120_000);
    await visible(ctx.pages[0].locator('[data-scope="space-attachment"][data-part="root"]').filter({ hasText: offlineFileName }), 120_000);
  });
  await ctx.shot("alice-downloads-missed-file", 0, () => download(ctx.pages[0], offlineFileName));
  await say(ctx, 0, space, "I'm back — all ten messages are here, and I've got the checklist. See you at ten!", "caught-up");
}

export async function playStory(ctx) {
  for (let i = 0; i < 3; i++) await ctx.shot(`intro-${cast[i].id}`, i, async () => { await nav(ctx.pages[i], "Home"); });
  for (const [from, to] of [[0, 1], [0, 2], [1, 2]]) await makeFriends(ctx, from, to);

  const workshop = spaces[0];
  const afterHours = spaces[1];
  await ctx.shot("create-workshop", 0, () => createSpace(ctx.pages[0], workshop));
  await inviteAndJoin(ctx, 0, 1, workshop);
  await inviteAndJoin(ctx, 0, 2, workshop);
  const workshopLines = [
    [0, "Hey Bob, hey Kevin — welcome to The Workshop!"],
    [1, "Made it. Aperture looks great with this space."],
    [2, "I'm on Open Sky. Same conversation, different view."],
    [0, "Let's keep project ideas here and weekend plans in another space."],
  ];
  for (let i = 0; i < workshopLines.length; i++) await say(ctx, workshopLines[i][0], workshop, workshopLines[i][1], i);

  await ctx.shot("create-after-hours", 1, () => createSpace(ctx.pages[1], afterHours));
  await inviteAndJoin(ctx, 1, 0, afterHours);
  await inviteAndJoin(ctx, 1, 2, afterHours);
  const weekendLines = [
    [1, "This one's for everything after work. Coffee this weekend?"],
    [2, "Saturday works for me."],
    [0, "I'm in. I'll share the plan back in The Workshop."],
  ];
  for (let i = 0; i < weekendLines.length; i++) await say(ctx, weekendLines[i][0], afterHours, weekendLines[i][1], i);

  for (let i = 0; i < 3; i++) {
    await ctx.shot(`return-workshop-${cast[i].id}`, i, async () => {
      await changeSpace(ctx.pages[i], workshop);
      await visible(message(ctx.pages[i], workshopLines[0][1]));
    });
  }

  await finishStory(ctx);
}

export async function finishStory(ctx) {
  const workshop = spaces[0];
  const sharedFileName = ctx.sharedFileName ?? demoFileName;

  // Native Windows pickers aren't part of a WebView screencast. An operator
  // (human or native UI automation) chooses this one demo file before the shot.
  await ctx.pages[0].bringToFront();
  if (!ctx.initialFileSelected) {
    await click(ctx.pages[0], "button", "Attach files");
    await ctx.pause(`In Alice's native file picker choose ${ctx.file}. Then press Enter here. No recording is running.`);
  }
  await visible(ctx.pages[0].getByText(sharedFileName, { exact: true }));
  await ctx.shot("share-file", 0, async () => {
    const field = ctx.pages[0].getByRole("textbox", { name: "Message #general", exact: true });
    await typeInto(field, ctx.sharedFileName ? "Here's the logo for our space. What do you think?" : "Here's the plan. Shall we jump into the lounge?");
    await field.press("Enter");
    await visible(ctx.pages[0].locator('[data-scope="space-attachment"][data-part="root"]').filter({ hasText: sharedFileName }));
  });
  await ctx.shot("download-file", 1, async () => {
    await download(ctx.pages[1], sharedFileName);
  });

  await offlineCatchUp(ctx, workshop);

  for (let i = 0; i < 3; i++) {
    await ctx.shot(`voice-join-${cast[i].id}`, i, async () => {
      await click(ctx.pages[i], "button", "Join voice channel lounge");
      await visible(ctx.pages[i].locator('[data-scope="voice-channel"][data-connected="true"]').filter({ hasText: "lounge" }), 30_000);
      await delay(800);
      assert.equal(await ctx.pages[i].locator('[data-voice-part="media-error"]:visible').count(), 0,
        "Voice joined without healthy media; do not present this as a completed voice scene");
    });
  }
  for (let i = 0; i < 3; i++) {
    await ctx.shot(`voice-group-${cast[i].id}`, i, async () => {
      const people = ctx.pages[i].getByRole("list", { name: /lounge/ });
      const list = await visible(people);
      for (const name of ["Alice", "Bob", "Kevin"]) await visible(list.getByText(name, { exact: false }), 60_000);
      await delay(1_000);
    });
  }
}
