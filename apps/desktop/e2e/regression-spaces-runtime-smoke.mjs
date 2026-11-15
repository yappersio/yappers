// Real-client regression checks for the 0.0.1 Space issues (#11, #23, #94,
// #137, #164, #201, checklist 8/9) plus the short-code join path. Two or three
// off-screen clients, local mailbox only.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { readForegroundWindow } from "./runtime/foreground-state.mjs";
import { runtimeExecutable } from "./runtime/runtime-feature.mjs";
import {
  createRuntimeRoot,
  prepareRuntimeClients,
  launchDesktopClient,
  stopDesktopClient,
  removeRuntimeRoot,
  pollUntil,
} from "./runtime/harness.mjs";
import { createCheckLog } from "./runtime/regression-checks.mjs";
import { openProductRoute } from "./runtime/regression-fixture.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const log = createCheckLog("spaces");
await log.flush();
const only = process.argv.find((argument) => argument.startsWith("--only="))?.slice(7) ?? null;
const timeout = 90_000;
const apps = new Map();
let owner = null;
let exitCode = 0;

function wait(operation, message, timeoutMs = timeout) {
  return pollUntil(operation, { timeoutMs, intervalMs: 150, message });
}
function clean(value) {
  return String(value);
}
async function invoke(app, command, args = {}) {
  const result = await app.page.evaluate(
    async ({ command, args }) => {
      try {
        return { ok: true, value: await window.__TAURI_INTERNALS__.invoke(command, args) };
      } catch (error) {
        return { ok: false, error: JSON.parse(JSON.stringify(error)) };
      }
    },
    { command, args },
  );
  if (result.ok) return result.value;
  const failure = new Error(`${command}: ${JSON.stringify(result.error)}`);
  failure.code = result.error?.code ?? null;
  throw failure;
}
const snapshot = (app) => invoke(app, "get_app_snapshot");
function assertBackground(label) {
  const sample = readForegroundWindow();
  const holder = [...apps.values()].find((app) => app.appPid === sample?.pid);
  if (holder) {
    writeFileSync(`${log.file}.abort`, `${label}: ${holder.label} took the owner's foreground\n`);
  }
  assert.ok(!holder, `${label}: ${holder?.label ?? "a client"} took the owner's foreground`);
}
async function start(client) {
  const app = await launchDesktopClient({ client, executable, chromium, background: true });
  apps.set(client.clientId, app);
  assertBackground(`${app.label} start`);
  await app.page.setViewportSize({ width: 1440, height: 900 });
  app.page.setDefaultTimeout(20_000);
  return app;
}
async function preferences(app, locale = "en") {
  await app.page.evaluate((locale) => {
    localStorage.setItem("hub.locale.v1", locale);
    localStorage.setItem(
      "yappers.onboarding.progress.v1",
      JSON.stringify({
        experience: true,
        privacy: true,
        mode: "spaces",
        permissions: true,
        savedAtMs: Date.now(),
      }),
    );
  }, locale);
}
async function createAccount(app, name) {
  await preferences(app);
  const result = await invoke(app, "create_account");
  const words = result.backupWords.trim().split(/\s+/u);
  result.backupWords = "";
  try {
    for (let attempt = 0; ; attempt += 1) {
      try {
        await invoke(app, "confirm_account_backup", {
          verificationWords: result.verificationPositions.map((index) => words[index]),
        });
        break;
      } catch (error) {
        if (attempt >= 20 || !String(error).includes("backup_not_pending")) throw error;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
  } finally {
    words.fill("");
  }
  await invoke(app, "update_profile", { displayName: name, about: "", status: "" });
  await app.page.reload();
  await ready(app);
  return (await snapshot(app)).account;
}
async function ready(app) {
  await wait(
    async () => (await snapshot(app)).backend.network.state === "ready",
    "client network did not become ready",
  );
  await app.page.locator("[data-inbox-bell]").first().waitFor({ timeout });
}
async function openChannel(app, spaceId, channelId, voice = false) {
  const root = await app.page.evaluate(() => new URL("/", location.href).href);
  await app.page.goto(root);
  await app.page
    .locator(`[data-switcher-item="space:${spaceId}"]`)
    .first()
    .click();
  await app.page.locator('[data-scope="portal"][data-part="shield"]').waitFor({ state: "hidden" });
  const row = app.page.locator(`[data-channel-id="${channelId}"]`).first();
  const rowButton = row.locator("button").first();
  if ((await rowButton.count()) > 0) await rowButton.click();
  else await row.click();
  if (voice) {
    await app.page.locator('[data-scope="voice-stage"][data-part="header"]').waitFor();
  } else {
    await app.page
      .locator(`a[href="/spaces/${spaceId}/channels/${channelId}"][aria-current="page"]`)
      .first()
      .waitFor();
  }
}
async function createSpaceCode(app, spaceId) {
  return wait(async () => {
    try {
      return await invoke(app, "create_space_short_code", {
        spaceId,
        targetAccountId: null,
      });
    } catch (error) {
      if (error.code === "scoped_rejected") return null;
      throw error;
    }
  }, "the Space short code was not created", 20_000);
}
async function ensure(client) {
  const existing = apps.get(client.clientId);
  if (existing && !existing.page.isClosed()) return existing;
  return start(client);
}
async function ensureReady(client) {
  const app = await ensure(client);
  await ready(app);
  return app;
}
async function offlineSpace(owner, name) {
  const created = await invoke(owner, "scoped_create_space", { name });
  const channels = await wait(async () => {
    const value = await invoke(owner, "scoped_space_channels", { spaceId: created.spaceId });
    return value.channels.length > 0 ? value : null;
  }, "the Space has no default channel");
  // A freshly created Space settles its first operation before a join link can
  // be authored against it, especially right after a client restart.
  await owner.page.waitForTimeout(1_500);
  return { spaceId: created.spaceId, channelId: channels.channels[0].channelId };
}
async function inviteMember(owner, guest, spaceId) {
  const accountId = (await snapshot(guest)).account.accountId;
  const invite = await invoke(owner, "scoped_create_invite_link", {
    spaceId,
    targetAccountId: accountId,
  });
  await invoke(guest, "scoped_redeem_invite_link", { linkText: invite.linkText });
  await wait(async () => {
    const value = await invoke(guest, "scoped_list_spaces");
    return value.spaces.some((space) => space.spaceId === spaceId);
  }, "the guest did not join the Space");
  return accountId;
}
async function openSpacesPage(app) {
  await openProductRoute(app, "/spaces");
}
async function pendingJoins(app) {
  return (await invoke(app, "scoped_pending_joins")).joins;
}
async function createJoinLink(app, spaceId, requiresApproval = false) {
  return wait(async () => {
    try {
      return await invoke(app, "scoped_create_join_link", {
        spaceId,
        expiresInMs: null,
        maxUses: null,
        requiresApproval,
      });
    } catch (error) {
      if (error.code === "scoped_rejected") return null;
      throw error;
    }
  }, "the join link was not created", 60_000);
}
async function check(issue, step, operation) {
  if (only !== null && !issue.includes(only) && !step.includes(only)) return false;
  try {
    const detail = await operation();
    await log.pass(issue, step, detail ?? "");
    assertBackground(`after ${issue} ${step}`);
    return true;
  } catch (error) {
    if (typeof error?.expectedPending === "string") {
      await log.expectedPending(issue, step, error.expectedPending, clean(error.message));
      assertBackground(`after ${issue} ${step}`);
      return false;
    }
    exitCode = 1;
    await log.fail(issue, step, clean(error?.stack ?? error));
    assertBackground(`after ${issue} ${step}`);
    return false;
  }
}

let A;
let B;
let C;
let a;
let b;
let c;
let space;
let textChannel;
let voiceChannel;
let imageMessageOperationId = "";

try {
  owner = await createRuntimeRoot("hub-regression-spaces-");
  const clients = await prepareRuntimeClients(owner, ["a", "b", "c"]);
  A = await start(clients[0]);
  B = await start(clients[1]);
  a = await createAccount(A, "Alice");
  b = await createAccount(B, "Bob");

  const png = Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
    "base64",
  );
  const jpegBase64 = await A.page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 32;
    canvas.height = 24;
    const context = canvas.getContext("2d");
    context.fillStyle = "#2f8f6f";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.fillStyle = "#f4d35e";
    context.fillRect(4, 4, 24, 16);
    return canvas.toDataURL("image/jpeg", 0.9).split(",")[1];
  });

  await check("#23", "Space icon can be set right after creation", async () => {
    const created = await invoke(A, "scoped_create_space", {
      name: "Regression Space",
      joinPolicy: "open",
    });
    space = created.spaceId;
    await invoke(A, "scoped_set_join_policy", { spaceId: space, policy: "open" });
    await wait(async () => {
      const policy = await invoke(A, "scoped_join_policy", { spaceId: space });
      return policy.policy === "open";
    }, "the Space join policy did not become open");
    textChannel = (
      await invoke(A, "scoped_create_channel", {
        spaceId: space,
        name: "general",
        access: { kind: "open" },
        channelType: "text",
      })
    ).channelId;
    voiceChannel = (
      await invoke(A, "scoped_create_channel", {
        spaceId: space,
        name: "Lounge",
        access: { kind: "open" },
        channelType: "voice",
      })
    ).channelId;
    const result = await invoke(A, "scoped_set_space_avatar", {
      spaceId: space,
      avatarBase64: png.toString("base64"),
    });
    assert.ok(result?.operationId, "avatar command returned no operation");
    return "avatar set immediately after create";
  });

  await check("#94", "voice header has no invite or chat buttons", async () => {
    await openChannel(A, space, voiceChannel, true);
    const header = A.page.locator('[data-scope="voice-stage"][data-part="header"]');
    await header.waitFor();
    const actions = header.locator('[data-scope="voice-stage"][data-part="header-actions"]');
    const text = await actions.innerText();
    assert.doesNotMatch(text, /Invite|Chat|Davet|Sohbet/u, `header actions say ${text}`);
    const labels = await actions.locator("button").evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("aria-label") ?? node.textContent ?? ""),
    );
    assert.ok(
      labels.every((label) => /settings/i.test(label) || label.trim() === ""),
      `unexpected header buttons: ${labels.join(", ")}`,
    );
    return `header actions: ${labels.join(", ") || "(none)"}`;
  });

  await check("#137", "voice settings open without a long block", async () => {
    await invoke(A, "scoped_voice_join", {
      spaceId: space,
      channelId: voiceChannel,
      video: false,
    });
    await A.page.locator('[data-scope="voice-panel"][data-part="root"]').first().waitFor();
    const trigger = A.page.locator(
      '[data-scope="voice-panel"] button[aria-label="Voice settings"]',
    );
    await trigger.waitFor();
    const started = Date.now();
    await trigger.click();
    await A.page.locator('[data-scope="voice-settings"][data-part="root"]').first().waitFor({
      timeout: 5_000,
      state: "visible",
    });
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 3_000, `voice settings took ${elapsed}ms to open`);
    await A.page.keyboard.press("Escape");
    return `opened in ${elapsed}ms`;
  });

  await check("checklist 9", "revoked Space invite no longer works", async () => {
    const code = await createSpaceCode(A, space);
    await invoke(A, "revoke_space_short_code", { code: code.code });
    let refused = null;
    try {
      await invoke(B, "join_space_by_code", {
        code: code.code,
        displayName: null,
        note: null,
        expectedSpaceId: space,
      });
    } catch (error) {
      refused = error;
    }
    assert.ok(refused, "the revoked code still joined");
    assert.match(String(refused.code ?? refused.message), /not_found|revoked|expired|unavailable/u);
    return `revoked code refused with ${refused.code ?? "an error"}`;
  });

  await check("#164", "YAPPERS join code is not Invalid", async () => {
    const code = await createSpaceCode(A, space);
    await B.page
      .locator('[data-switcher-item="join"]')
      .first()
      .evaluate((node) => node.click());
    const dialog = B.page
      .getByRole("dialog")
      .filter({ has: B.page.locator('[data-scope="space-join"][data-part="fields"]') });
    await dialog.waitFor();
    await dialog.locator('[data-scope="space-join"] textarea').first().fill(code.code);
    const preview = dialog.locator('[data-scope="space-join"][data-part="preview"]');
    await preview.waitFor();
    await wait(
      async () => !/loading|checking/i.test(await preview.innerText()),
      "join preview never settled",
      30_000,
    );
    const previewText = await preview.innerText();
    // #164: batch 13 is merged, so an Invalid preview is a product failure. This
    // fails if the Space code preview stops accepting a live code.
    assert.doesNotMatch(previewText, /Invalid|working invitation link|isn't valid/u,
      `join preview says: ${previewText}`);
    await B.page.keyboard.press("Escape");
    await invoke(A, "revoke_space_short_code", { code: code.code });
    return `preview: ${previewText.replace(/\s+/gu, " ").slice(0, 120)}`;
  });

  await check("checklist 8", "Space short code and personal invite join", async () => {
    const code = await createSpaceCode(A, space);
    await invoke(B, "join_space_by_code", {
      code: code.code,
      displayName: "Bob",
      note: null,
      expectedSpaceId: space,
    });
    await wait(
      async () =>
        (await invoke(B, "scoped_list_spaces")).spaces.some(
          (item) => item.spaceId === space && item.isMember,
        ),
      "Bob did not list the Space he joined",
    );
    C = await ensure(clients[2]);
    c = await createAccount(C, "Carol");
    const invite = await invoke(A, "scoped_create_invite_link", {
      spaceId: space,
      targetAccountId: c.accountId,
    });
    await invoke(C, "scoped_redeem_invite_link", { linkText: invite.linkText });
    await wait(
      async () =>
        (await invoke(C, "scoped_list_spaces")).spaces.some(
          (item) => item.spaceId === space && item.isMember,
        ),
      "Carol did not list the Space from the personal invite",
    );
    return "Bob joined by code; Carol joined by personal invite";
  });

  await check("#8b", ".jfif image has a preview", async () => {
    await openChannel(A, space, textChannel);
    const picked = await A.page.evaluate(async ({ spaceId, channelId, base64 }) => {
      const bytes = Uint8Array.from(atob(base64), (character) => character.charCodeAt(0));
      const fileName = "layout-24deb4.jfif";
      const header = btoa(
        String.fromCharCode(
          ...new TextEncoder().encode(
            JSON.stringify({
              target: { kind: "space", spaceId, channelId },
              base: null,
              fileName,
              size: bytes.length,
              upload: null,
            }),
          ),
        ),
      );
      const answer = await window.__TAURI_INTERNALS__.invoke(
        "stage_pasted_attachment",
        bytes,
        { headers: { "x-yappers-paste": header } },
      );
      if (answer.kind !== "done") throw new Error(`paste ended ${answer.kind}`);
      return {
        selectionToken: answer.selection.selectionToken,
        generation: answer.selection.generation,
      };
    }, { spaceId: space, channelId: textChannel, base64: jpegBase64 });
    const sent = await invoke(A, "scoped_send_attachments", {
      spaceId: space,
      channelId: textChannel,
      text: null,
      replyTo: null,
      attachmentSelection: {
        selectionToken: picked.selectionToken,
        generation: picked.generation,
      },
    });
    imageMessageOperationId = sent.operationId;
    const image = A.page.locator('[data-scope="inline-attachment"][data-kind="image"] img').last();
    await image.waitFor({ timeout: 30_000 });
    assert.match(await image.getAttribute("src"), /^blob:/u);
    return "own .jfif message rendered an image preview";
  });

  await check("#201", "fetched image keeps its preview without re-entry", async () => {
    const page = await wait(async () => {
      const value = await invoke(B, "scoped_channel_messages", {
        spaceId: space,
        channelId: textChannel,
        before: null,
        limit: 50,
      });
      const message = value.messages.find(
        (item) =>
          item.createOperationId === imageMessageOperationId &&
          item.content.kind === "available" &&
          item.content.attachments.length > 0,
      );
      return message ?? null;
    }, "Bob never received the .jfif message");
    const attachment = page.content.attachments[0];
    await invoke(B, "scoped_fetch_attachment", {
      spaceId: space,
      channelId: textChannel,
      createOperationId: page.createOperationId,
      originOperationId: attachment.originOperationId,
      purpose: "manual",
      expectedMetadata: {
        fileName: attachment.fileName,
        mediaType: attachment.mediaType,
        plaintextBytes: attachment.plaintextBytes,
      },
    });
    await openChannel(B, space, textChannel);
    const image = B.page.locator('[data-scope="inline-attachment"][data-kind="image"] img').last();
    await image.waitFor({ timeout: 30_000 });
    assert.match(await image.getAttribute("src"), /^blob:/u);
    return "fetched .jfif preview appeared on first open";
  });

  await check("#11", "downloaded file stays on device after navigation", async () => {
    await B.page.locator('a[href="/home"]:visible').first().click();
    await openChannel(B, space, textChannel);
    const image = B.page.locator('[data-scope="inline-attachment"][data-kind="image"] img').last();
    await image.waitFor({ timeout: 30_000 });
    const page = await invoke(B, "scoped_channel_messages", {
      spaceId: space,
      channelId: textChannel,
      before: null,
      limit: 50,
    });
    const message = page.messages.find(
      (item) =>
        item.createOperationId === imageMessageOperationId &&
        item.content.kind === "available" &&
        item.content.attachments.length > 0,
    );
    assert.equal(
      message.content.attachments[0].state,
      "available",
      "attachment state reset after navigation",
    );
    return "preview and available state survived leaving and re-entering";
  });

  await check("#164b", "a message with a YAPPERS code is not Invalid", async () => {
    await openChannel(B, space, textChannel);
    const code = await createSpaceCode(A, space);
    await invoke(A, "scoped_send_message", {
      spaceId: space,
      channelId: textChannel,
      text: `Join us: ${code.code}`,
    });
    const row = await wait(async () => {
      const found = B.page
        .locator('[data-scope="message-row"]')
        .filter({ hasText: code.code })
        .first();
      return (await found.count()) > 0 ? found : null;
    }, "the code message never arrived");
    const text = await row.innerText();
    // #164b: batch 13 is merged, so an invalid-invite card on a live code is a
    // product failure. This fails if the message card stops accepting a live code.
    assert.doesNotMatch(text, /Invalid|working invitation link|isn't valid/u,
      `message shows an invalid invite card: ${text}`);
    await invoke(A, "revoke_space_short_code", { code: code.code });
    return "message rendered without the invalid-invite card";
  });

  // -- #150: an offline Space member as a friend ---------------------------

  // Fails if an offline member cannot be added from its card, or the request never arrives.
  await check("#150", "#150 an offline member is added through the code on its card", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    C = await ensureReady(clients[2]);
    const offline = await offlineSpace(A, "Offline member code");
    await inviteMember(A, B, offline.spaceId);
    const bId = await inviteMember(A, C, offline.spaceId);
    await invoke(B, "scoped_request_member_cards", {
      spaceId: offline.spaceId,
      accountIds: [bId],
    });
    await B.page.waitForTimeout(2_000);
    await stopDesktopClient(C);
    let refused = null;
    try {
      await invoke(B, "request_friend_from_space", {
        spaceId: offline.spaceId,
        accountId: bId,
        displayName: "Carol",
      });
    } catch (error) {
      refused = error;
    }
    if (refused && refused.code === "member_unreachable") {
      const error = new Error("the member code is not on the card yet");
      error.expectedPending = "wire3";
      throw error;
    }
    assert.equal(refused, null, `the request failed: ${refused?.code ?? refused}`);
    C = await ensureReady(clients[2]);
    await wait(async () => {
      const value = await snapshot(C);
      return value.account.contacts.some((item) => item.state === "pending" && item.requestId);
    }, "the offline member did not see the request after coming online", 120_000);
    const request = (await snapshot(C)).account.contacts.find(
      (item) => item.state === "pending" && item.requestId,
    );
    await invoke(C, "accept_contact", { requestId: request.requestId });
    await wait(async () => {
      const [b, c] = await Promise.all([snapshot(B), snapshot(C)]);
      return b.account.contacts.some((item) => item.state === "accepted") &&
        c.account.contacts.some((item) => item.state === "accepted");
    }, "the offline member friendship did not settle");
    const marker = `offline-friend-${Date.now()}`;
    await invoke(B, "send_direct_message", {
      peerAccountId: bId,
      text: marker,
      replyTo: null,
      requestId: null,
    });
    await wait(async () => {
      const page = await invoke(C, "get_conversation_page", {
        peerAccountId: (await snapshot(B)).account.accountId,
        beforeSeq: null,
      });
      return page.messages.some((message) => message.text === marker);
    }, "the new friendship cannot pass a DM", 60_000);
    return "offline member added through the card code; DM passed";
  });

  // Fails if a member with Space requests off still receives a request while offline.
  await check("#150", "#150 a member with Space friend requests off cannot be added while offline", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    C = await ensureReady(clients[2]);
    const space = await offlineSpace(A, "Friend requests off");
    await inviteMember(A, B, space.spaceId);
    const cId = await inviteMember(A, C, space.spaceId);
    await invoke(C, "set_friend_request_sources", {
      sources: { withCode: true, fromSpaces: false },
    });
    await invoke(B, "scoped_request_member_cards", {
      spaceId: space.spaceId,
      accountIds: [cId],
    });
    await B.page.waitForTimeout(2_000);
    await stopDesktopClient(C);
    const sent = await (async () => {
      try {
        return { ok: true, value: await invoke(B, "request_friend_from_space", {
          spaceId: space.spaceId,
          accountId: cId,
          displayName: "Carol",
        }) };
      } catch (error) {
        return { ok: false, code: error.code, message: String(error.message) };
      }
    })();
    C = await ensureReady(clients[2]);
    await C.page.waitForTimeout(3_000);
    const requests = (await snapshot(C)).account.contacts.filter(
      (item) => item.state === "pending" && item.requestId,
    );
    if (sent.ok) {
      assert.equal(requests.length, 0,
        "the member accepted a Space request while the switch was off");
      return "the request was queued but dropped on receipt, as the switch says";
    }
    assert.equal(sent.code, "member_unreachable",
      `unexpected refusal ${sent.code ?? sent.message}`);
    assert.match(await C.page.locator("body").innerText(), /offline|unreachable|not available/iu,
      "the copy does not explain the refusal");
    return "refused with member_unreachable; no request arrived";
  });

  // Fails if a member that left the Space can still be added from its old card code.
  await check("#150", "#150 leaving the Space retires the code", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    C = await ensureReady(clients[2]);
    const space = await offlineSpace(A, "Leaving retires");
    await inviteMember(A, B, space.spaceId);
    const cId = await inviteMember(A, C, space.spaceId);
    await invoke(B, "scoped_request_member_cards", {
      spaceId: space.spaceId,
      accountIds: [cId],
    });
    await B.page.waitForTimeout(2_000);
    await invoke(C, "scoped_leave_space", { spaceId: space.spaceId });
    await stopDesktopClient(C);
    const refused = await (async () => {
      try {
        return { ok: true, value: await invoke(B, "request_friend_from_space", {
          spaceId: space.spaceId,
          accountId: cId,
          displayName: "Carol",
        }) };
      } catch (error) {
        return { ok: false, code: error.code, message: String(error.message) };
      }
    })();
    assert.equal(refused.ok, false, "a member that left the Space was added");
    assert.match(String(refused.code ?? refused.message), /member_unreachable|not_found|retired/iu,
      `unexpected left-member refusal ${refused.code ?? refused.message}`);
    return `left member refused with ${refused.code}`;
  });

  // Fails if a rotated friend code still delivers a request to the retired code.
  await check("#150", "#150 resetting the friend code retires the old member code", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    const space = await offlineSpace(A, "Rotating friend code");
    const bId = await inviteMember(A, B, space.spaceId);
    await invoke(A, "scoped_request_member_cards", {
      spaceId: space.spaceId,
      accountIds: [bId],
    });
    await A.page.waitForTimeout(2_000);
    await stopDesktopClient(A);
    await invoke(B, "rotate_permanent_friend_code");
    A = await ensureReady(clients[0]);
    await A.page.waitForTimeout(3_000);
    await stopDesktopClient(B);
    const sent = await (async () => {
      try {
        return { ok: true, value: await invoke(A, "request_friend_from_space", {
          spaceId: space.spaceId,
          accountId: bId,
          displayName: "Bob",
        }) };
      } catch (error) {
        return { ok: false, code: error.code, message: String(error.message) };
      }
    })();
    // The request must never go to the retired code: it either used the new
    // card code or failed cleanly at the live ask.
    if (sent.ok) {
      B = await ensureReady(clients[1]);
      await wait(async () => (await snapshot(B)).account.contacts.some(
        (item) => item.state === "pending" && item.requestId),
      "the new member code did not deliver the request", 120_000);
      const request = (await snapshot(B)).account.contacts.find(
        (item) => item.state === "pending" && item.requestId);
      await invoke(B, "accept_contact", { requestId: request.requestId });
      return "the rotated member code delivered the request";
    }
    assert.match(String(sent.code ?? sent.message), /member_unreachable|not_found|retired/iu,
      `unexpected rotated-code refusal ${sent.code ?? sent.message}`);
    return `refused cleanly with ${sent.code}`;
  });

  // -- #165: a queued join -------------------------------------------------

  // Fails if a queued join is missing from the command or the Spaces DOM while the owner is offline.
  await check("#165", "#165 a join asked while the owner is offline waits in the list", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    const queued = await offlineSpace(A, "Queued join");
    await invoke(A, "scoped_set_join_policy", { spaceId: queued.spaceId, policy: "open" });
    await invoke(A, "scoped_send_message", {
      spaceId: queued.spaceId,
      channelId: queued.channelId,
      text: "queued history marker",
    });
    const link = await createJoinLink(A, queued.spaceId);
    await stopDesktopClient(A);
    await invoke(B, "scoped_choose_join_history", {
      spaceId: queued.spaceId,
      history: "last_30_days",
    });
    const redeemed = await invoke(B, "scoped_redeem_join_link", {
      linkText: link.linkText,
      displayName: null,
      note: null,
    });
    assert.equal(redeemed.outcome, "queued", `the offline join answered ${redeemed.outcome}`);
    const joins = await wait(async () => {
      const value = await pendingJoins(B);
      return value.some((join) => join.spaceId === queued.spaceId) ? value : null;
    }, "the queued join is not in the list");
    const row = joins.find((join) => join.spaceId === queued.spaceId);
    assert.equal(row.waitingForMember, true, "the row does not wait for a member");
    await openSpacesPage(B);
    let domError = null;
    for (let attempt = 0; attempt < 2; attempt += 1) {
      const domRow = B.page.locator(
        `[data-scope="pending-joins"][data-part="row"][data-status="waiting"]`,
      ).first();
      try {
        await domRow.waitFor({ timeout: 10_000 });
        assert.match(await domRow.innerText(), /Waiting for (a member|approval)/iu);
        domError = null;
        break;
      } catch (error) {
        domError = error;
        const body = (await B.page.locator("body").innerText()).replace(/\s+/gu, " ").slice(0, 1200);
        const rows = await pendingJoins(B).catch((failure) => String(failure));
        const counts = await Promise.race([
          invoke(B, "scoped_join_request_counts").then(
            () => "ok",
            (failure) => `error ${failure.code ?? failure.message}`,
          ),
          new Promise((resolve) => setTimeout(() => resolve("timed out"), 2_000)),
        ]);
        if (attempt === 1) {
          domError = new Error(
            `${error.message}; command rows: ${JSON.stringify(rows)}; counts: ${counts}; ` +
            `Spaces DOM: ${body}`,
          );
        }
        else {
          await B.page.reload();
          await B.page.waitForTimeout(1_500);
        }
      }
    }
    // Bring the owner back whether the UI row passed or not: later checks need it.
    A = await ensureReady(clients[0]);
    if (domError) throw domError;
    await wait(async () => (await pendingJoins(B))
      .every((join) => join.spaceId !== queued.spaceId),
    "the queued row never left after the owner came online", 180_000);
    const spaces = await wait(async () => {
      const value = await invoke(B, "scoped_list_spaces");
      return value.spaces.some((space) => space.spaceId === queued.spaceId) ? value : null;
    }, "the joined Space did not open", 120_000);
    const channels = await wait(async () => {
      const value = await invoke(B, "scoped_space_channels", { spaceId: queued.spaceId });
      return value.channels.some((channel) => channel.channelId === queued.channelId) ? value : null;
    }, "the joined Space has no channels", 120_000);
    assert.ok(channels.channels.some((channel) => channel.channelId === queued.channelId),
      "the joined Space has no channels");
    // Open the joined Space as its new member does, which starts its session and
    // brings the history the join policy granted.
    await openChannel(B, queued.spaceId, queued.channelId);
    const messages = await wait(async () => {
      const value = await invoke(B, "scoped_channel_messages", {
        spaceId: queued.spaceId,
        channelId: queued.channelId,
        before: null,
        after: null,
        limit: 100,
      });
      return value.messages.some((message) => message.text === "queued history marker")
        ? value
        : null;
    }, "the history the join policy grants is missing", 120_000);
    assert.ok(messages.messages.some((message) => message.text === "queued history marker"),
      "the history the join policy grants is missing");
    const bAccountId = (await snapshot(B)).account.accountId;
    const members = await invoke(A, "scoped_space_members_page", {
      spaceId: queued.spaceId,
      after: null,
      limit: 100,
    });
    assert.equal(members.members.filter(
      (member) => member.accountId === bAccountId).length, 1,
    "the owner lists the new member more than once");
    return `waiting row; joined with channels and history; owner lists the member once`;
  });

  // Fails if a restart drops the queued row before it can complete.
  await check("#165", "#165 the pending join survives a restart", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    const queued = await offlineSpace(A, "Queued restart");
    await invoke(A, "scoped_set_join_policy", { spaceId: queued.spaceId, policy: "open" });
    const link = await createJoinLink(A, queued.spaceId);
    await stopDesktopClient(A);
    await invoke(B, "scoped_redeem_join_link", {
      linkText: link.linkText,
      displayName: null,
      note: null,
    });
    await wait(async () => (await pendingJoins(B))
      .some((join) => join.spaceId === queued.spaceId),
    "the join was not queued before the restart");
    await stopDesktopClient(B);
    B = await ensureReady(clients[1]);
    const again = await wait(async () => {
      const value = await pendingJoins(B);
      return value.find((join) => join.spaceId === queued.spaceId) ?? null;
    }, "the queued join did not survive the restart");
    assert.equal(again.status, "waiting");
    A = await ensureReady(clients[0]);
    await wait(async () => (await pendingJoins(B))
      .every((join) => join.spaceId !== queued.spaceId),
    "the restarted row never completed", 180_000);
    return "row survived the restart and completed";
  });

  // Fails if only the owner can complete a queued join and a member's history is not served.
  await check("#165", "#165 the join completes when only a second member comes online", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    C = await ensureReady(clients[2]);
    const queued = await offlineSpace(A, "Queued via member");
    await invoke(A, "scoped_set_join_policy", { spaceId: queued.spaceId, policy: "open" });
    await inviteMember(A, C, queued.spaceId);
    // The second member must hold the Space's channel before a message can reach
    // it, or there is nothing for it to serve to the guest.
    await wait(async () => {
      const value = await invoke(C, "scoped_space_channels", { spaceId: queued.spaceId })
        .catch(() => ({ channels: [] }));
      return value.channels.some((channel) => channel.channelId === queued.channelId);
    }, "the second member did not get the Space channels", 120_000);
    // A member serves and receives the Space's messages with its session live,
    // which opening the Space starts.
    await openChannel(C, queued.spaceId, queued.channelId);
    await invoke(A, "scoped_send_message", {
      spaceId: queued.spaceId,
      channelId: queued.channelId,
      text: "member-served history",
    });
    // The second member must hold the message before it is stopped, or there is
    // nothing for it to serve to the guest.
    await wait(async () => (await invoke(C, "scoped_channel_messages", {
      spaceId: queued.spaceId,
      channelId: queued.channelId,
      before: null,
      after: null,
      limit: 100,
    })).messages.some((message) => message.text === "member-served history"),
    "the second member did not receive the history", 120_000);
    const link = await createJoinLink(A, queued.spaceId);
    await stopDesktopClient(C);
    await stopDesktopClient(A);
    await invoke(B, "scoped_redeem_join_link", {
      linkText: link.linkText,
      displayName: null,
      note: null,
    });
    await wait(async () => (await pendingJoins(B))
      .some((join) => join.spaceId === queued.spaceId),
    "the join was not queued");
    C = await ensureReady(clients[2]);
    await wait(async () => (await pendingJoins(B))
      .every((join) => join.spaceId !== queued.spaceId),
    "the second member did not complete the join", 180_000);
    const messages = await invoke(B, "scoped_channel_messages", {
      spaceId: queued.spaceId,
      channelId: queued.channelId,
      before: null,
      after: null,
      limit: 100,
    });
    assert.ok(messages.messages.some((message) => message.text === "member-served history"),
      "the second member served no history");
    A = await ensureReady(clients[0]);
    return "joined while the owner stayed offline; a member served the history";
  });

  // Fails if a cancelled join stays listed or the returning owner still adds the guest.
  await check("#165", "#165 cancelling a pending join removes it everywhere", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    const queued = await offlineSpace(A, "Queued cancel");
    await invoke(A, "scoped_set_join_policy", { spaceId: queued.spaceId, policy: "open" });
    const link = await createJoinLink(A, queued.spaceId);
    await stopDesktopClient(A);
    await invoke(B, "scoped_redeem_join_link", {
      linkText: link.linkText,
      displayName: null,
      note: null,
    });
    await wait(async () => (await pendingJoins(B))
      .some((join) => join.spaceId === queued.spaceId),
    "the join was not queued");
    const removed = await invoke(B, "scoped_cancel_pending_join", {
      spaceId: queued.spaceId,
    });
    assert.equal(removed, true, "cancel did not remove the row");
    assert.equal((await pendingJoins(B)).some((join) => join.spaceId === queued.spaceId), false,
      "the command still lists the cancelled join");
    await openSpacesPage(B);
    assert.equal(await B.page.locator('[data-scope="pending-joins"][data-part="row"]').count(), 0,
      "the DOM still shows the cancelled join");
    A = await ensureReady(clients[0]);
    await B.page.waitForTimeout(3_000);
    const spaces = await invoke(B, "scoped_list_spaces");
    assert.equal(spaces.spaces.some((space) => space.spaceId === queued.spaceId), false,
      "the owner's return added the cancelled member");
    return "row gone from command and DOM; owner's return added nothing";
  });

  // Fails if the owner sees no request (or more than one) or a denial leaves the guest waiting.
  await check("#165", "#165 an approval-policy Space shows the request to the owner once", async () => {
    A = await ensureReady(clients[0]);
    B = await ensureReady(clients[1]);
    const queued = await offlineSpace(A, "Queued approval");
    await invoke(A, "scoped_set_join_policy", {
      spaceId: queued.spaceId,
      policy: "approval",
    });
    const link = await createJoinLink(A, queued.spaceId, true);
    await stopDesktopClient(A);
    const redeemed = await invoke(B, "scoped_redeem_join_link", {
      linkText: link.linkText,
      displayName: null,
      note: null,
    });
    assert.equal(redeemed.outcome, "queued", `the approval join answered ${redeemed.outcome}`);
    A = await ensureReady(clients[0]);
    const request = await wait(async () => {
      const value = await invoke(A, "scoped_pending_join_requests", { spaceId: queued.spaceId });
      return value.requests.length === 1 ? value.requests[0] : null;
    }, "the owner did not see exactly one join request", 180_000);
    assert.equal(request.requesterAccountId, (await snapshot(B)).account.accountId);
    await invoke(A, "scoped_deny_join_request", {
      spaceId: queued.spaceId,
      requesterAccountId: request.requesterAccountId,
    });
    const declined = await wait(async () => {
      const value = await pendingJoins(B);
      const row = value.find((join) => join.spaceId === queued.spaceId);
      return row?.status === "declined" ? row : null;
    }, "the refused join waits forever instead of ending", 120_000);
    assert.equal(declined.status, "declined");
    return "one request row; deny ends the guest's wait";
  });
} catch (error) {
  exitCode = 1;
  await log.fail("setup", "spaces fixture", clean(error?.stack ?? error));
} finally {
  for (const app of apps.values()) {
    try {
      await stopDesktopClient(app);
    } catch (error) {
      exitCode = 1;
      await log.fail("cleanup", "close client", clean(error?.stack ?? error));
    }
  }
  try {
    if (owner) await removeRuntimeRoot(owner);
  } catch (error) {
    exitCode = 1;
    await log.fail("cleanup", "remove runtime root", clean(error?.stack ?? error));
  }
  const summary = await log.finish();
  console.log(`Spaces regression checks: ${summary.checks.length} recorded in ${summary.file}`);
  process.exitCode = exitCode;
}
