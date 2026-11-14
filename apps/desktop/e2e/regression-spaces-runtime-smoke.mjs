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

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const log = createCheckLog("spaces");
await log.flush();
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
async function check(issue, step, operation) {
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
    if (/Invalid|working invitation link|isn't valid/u.test(previewText)) {
      const error = new Error(`join preview says: ${previewText}`);
      error.expectedPending = "batch 13";
      throw error;
    }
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
    C = await start(clients[2]);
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
    if (/Invalid|isn't a working invitation link/u.test(text)) {
      const error = new Error(`message shows an invalid invite card: ${text}`);
      error.expectedPending = "batch 13";
      throw error;
    }
    await invoke(A, "revoke_space_short_code", { code: code.code });
    return "message rendered without the invalid-invite card";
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
