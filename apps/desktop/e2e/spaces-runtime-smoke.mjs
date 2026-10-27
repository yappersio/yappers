// Scoped Space runtime smoke (owner + member, ADR 0055 scoped protocol):
// two real yappers.exe processes, each on its own data directory and
// both on the local-only network mode e2e/messages-runtime-smoke.mjs uses,
// driven entirely through the `scoped_*` Tauri commands
// (`src-tauri/src/scoped_commands.rs`/`scoped_moderation_commands.rs`, whose
// own state methods live in `src-tauri/src/state/scoped_spaces.rs`/
// `scoped_moderation.rs`) via `window.__TAURI_INTERNALS__.invoke`, matching
// the frontend bridge's own argument/response shapes
// (`src/bridge/scoped*Bridge.ts`).
//
// Alice (owner) creates a Space and a channel, then a targeted invite link
// for Bob's (member's) account id. Bob redeems it -- the redeem command
// dials Alice directly using the endpoint hint the link itself carries, no
// prior contact relationship needed -- and the smoke polls until the Space
// reaches his own Space list. Alice and Bob then exchange a message and a
// reply through the channel, Alice reads the member list, kicks Bob, and
// the smoke checks Bob stops receiving: a message Alice sends after the
// kick must not show up on Bob's side within a bounded wait.
//
// The startup/CDP/account helpers below are copied from
// messages-runtime-smoke.mjs per this repo's own "smokes copy rather than
// share" convention, dropping what this smoke does not need: the hosted
// mailbox (this flow dials directly between two always-online clients, no
// offline relay -- and `HUB_DEFAULT_MAILBOX_CONFIG`, which the other
// runtime smokes set, is not read anywhere in `src-tauri` today), Canvas,
// and message-body redaction assertions.

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { access, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import { assertBackgroundCapableExecutable } from "./runtime/background-guard.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const desktopExecutable =
  process.env.HUB_DESKTOP_EXE ??
  path.join(repoRoot, "target", "release", "yappers.exe");
const artifacts = path.join(repoRoot, "target", "desktop-spaces-runtime-smoke");

const startupTimeoutMs = 60_000;
const workflowTimeoutMs = 120_000;
const joinTimeoutMs = 120_000;
const deliveryTimeoutMs = 120_000;
const memberTimeoutMs = 60_000;
const postKickWaitMs = 20_000;

const spaceName = "Runtime Smoke Space";
const channelName = "general";
const messageBody = "Scoped space runtime smoke message";
const replyBody = "Scoped space runtime smoke reply";
const postKickBody = "Scoped space runtime smoke post-kick message";

const SCOPED_INVITE_LINK_PREFIX = "yapinvite1:";
const ACCEPTABLE_POST_KICK_CODES = new Set([
  "scoped_not_member",
  "scoped_no_channel_access",
]);

const tempRoot = await mkdtemp(path.join(os.tmpdir(), "hub-spaces-runtime-"));
const aliceDataDir = path.join(tempRoot, "alice-data");
const bobDataDir = path.join(tempRoot, "bob-data");
const running = new Set();
const trace = {
  dataDirectories: { alice: "explicit-alice", bob: "explicit-bob", distinct: true },
  accounts: null,
  space: null,
  invite: null,
  join: null,
  messageDelivery: null,
  reply: null,
  members: null,
  kick: null,
  postKick: null,
  runtimeFailure: null,
};
let alice = null;
let bob = null;
let failure = null;

assert.notEqual(path.resolve(aliceDataDir), path.resolve(bobDataDir));
await access(desktopExecutable);
if (process.env.HUB_E2E_BACKGROUND === "1")
  await assertBackgroundCapableExecutable(desktopExecutable);
await rm(artifacts, { recursive: true, force: true });
await mkdir(artifacts, { recursive: true });

try {
  alice = await startApp(aliceDataDir, "alice");
  const aliceAccount = await createReadyAccount(alice.page, "Alice");
  await waitForNetworkReady(alice.page, "alice");

  bob = await startApp(bobDataDir, "bob");
  const bobAccount = await createReadyAccount(bob.page, "Bob");
  await waitForNetworkReady(bob.page, "bob");

  trace.accounts = {
    aliceAccountId: aliceAccount.accountId,
    bobAccountId: bobAccount.accountId,
  };

  // Step 2: Alice creates a Space, a channel, and a targeted invite link for
  // Bob's account id.
  const createdSpace = await scopedCreateSpace(alice.page, spaceName);
  const createdChannel = await scopedCreateChannel(
    alice.page,
    createdSpace.spaceId,
    channelName,
  );
  trace.space = {
    spaceId: createdSpace.spaceId,
    genesisOperationId: createdSpace.genesisOperationId,
    channelId: createdChannel.channelId,
  };

  const invite = await scopedCreateInviteLink(
    alice.page,
    createdSpace.spaceId,
    bobAccount.accountId,
  );
  assert.ok(
    invite.linkText.startsWith(SCOPED_INVITE_LINK_PREFIX),
    "invite link missing the scoped invite prefix",
  );
  trace.invite = {
    inviteOperationId: invite.inviteOperationId,
    linkTextLength: invite.linkText.length,
  };

  // Step 3: Bob redeems the link (a direct dial to Alice using the ticket's
  // own endpoint hint) and the smoke polls his Space list until it shows up.
  const joinStartedAt = Date.now();
  const redeemed = await scopedRedeemInviteLink(bob.page, invite.linkText);
  assert.equal(
    redeemed.spaceId,
    createdSpace.spaceId,
    "redeeming the invite joined a different space",
  );
  await waitFor(
    async () => {
      const listed = await scopedListSpaces(bob.page);
      return listed.spaces.some(
        (space) => space.spaceId === createdSpace.spaceId && space.isMember,
      );
    },
    joinTimeoutMs,
    "bob's space list did not show the space he redeemed an invite for",
  );
  const joinDurationMs = Date.now() - joinStartedAt;
  trace.join = { spaceId: redeemed.spaceId, durationMs: joinDurationMs };

  // Step 4: Alice sends a message, Bob polls until it is available content,
  // then Bob replies and Alice polls until she sees it.
  const messageSentAt = Date.now();
  const sent = await scopedSendMessage(
    alice.page,
    createdSpace.spaceId,
    createdChannel.channelId,
    messageBody,
  );
  await waitFor(
    async () => hasAvailableText(await scopedChannelMessages(
      bob.page,
      createdSpace.spaceId,
      createdChannel.channelId,
    ), messageBody),
    deliveryTimeoutMs,
    "bob did not see alice's message as available content",
  );
  const deliveryDurationMs = Date.now() - messageSentAt;
  trace.messageDelivery = {
    messageId: sent.messageId,
    operationId: sent.operationId,
    text: messageBody,
    durationMs: deliveryDurationMs,
  };

  const replySentAt = Date.now();
  const reply = await scopedSendMessage(
    bob.page,
    createdSpace.spaceId,
    createdChannel.channelId,
    replyBody,
  );
  await waitFor(
    async () => hasAvailableText(await scopedChannelMessages(
      alice.page,
      createdSpace.spaceId,
      createdChannel.channelId,
    ), replyBody),
    deliveryTimeoutMs,
    "alice did not see bob's reply as available content",
  );
  const replyDurationMs = Date.now() - replySentAt;
  trace.reply = {
    messageId: reply.messageId,
    operationId: reply.operationId,
    text: replyBody,
    durationMs: replyDurationMs,
  };

  await alice.page.screenshot({
    path: path.join(artifacts, "alice-after-message-roundtrip.png"),
    fullPage: true,
  });
  await bob.page.screenshot({
    path: path.join(artifacts, "bob-after-message-roundtrip.png"),
    fullPage: true,
  });

  // Step 5: Alice reads the member list, kicks Bob, and polls until he is
  // gone from it; a message she sends after that must not reach Bob.
  const membersBeforeKick = await scopedSpaceMembers(alice.page, createdSpace.spaceId);
  assert.equal(
    membersBeforeKick.members.length,
    2,
    "space should list exactly alice and bob as members",
  );
  const aliceMember = membersBeforeKick.members.find(
    (member) => member.accountId === aliceAccount.accountId,
  );
  const bobMember = membersBeforeKick.members.find(
    (member) => member.accountId === bobAccount.accountId,
  );
  assert.ok(aliceMember, "member list missing alice");
  assert.ok(bobMember, "member list missing bob");
  assert.equal(aliceMember.isOwner, true, "alice should be the space owner");
  assert.equal(bobMember.isOwner, false, "bob should not be the space owner");

  const kicked = await scopedKickMember(
    alice.page,
    createdSpace.spaceId,
    bobAccount.accountId,
  );
  await waitFor(
    async () => {
      const members = await scopedSpaceMembers(alice.page, createdSpace.spaceId);
      return !members.members.some((member) => member.accountId === bobAccount.accountId);
    },
    memberTimeoutMs,
    "alice's member list still listed bob after the kick",
  );
  trace.members = {
    beforeKick: membersBeforeKick.members.map((member) => member.accountId),
    afterKick: [aliceAccount.accountId],
  };
  trace.kick = { operationId: kicked.operationId };

  await scopedSendMessage(
    alice.page,
    createdSpace.spaceId,
    createdChannel.channelId,
    postKickBody,
  );
  const postKickWaitStartedAt = Date.now();
  const postKickResult = await assertMessageStaysHidden(
    bob.page,
    createdSpace.spaceId,
    createdChannel.channelId,
    postKickBody,
    postKickWaitMs,
    "bob",
  );
  trace.postKick = {
    text: postKickBody,
    outcome: postKickResult.outcome,
    code: postKickResult.code,
    waitedMs: Date.now() - postKickWaitStartedAt,
  };

  await alice.page.screenshot({
    path: path.join(artifacts, "alice-after-kick.png"),
    fullPage: true,
  });
  await bob.page.screenshot({
    path: path.join(artifacts, "bob-after-kick.png"),
    fullPage: true,
  });

  await assertNoPageErrors(alice, "alice final");
  await assertNoPageErrors(bob, "bob final");
  await writeTrace();
  process.stdout.write(`Spaces runtime smoke passed; evidence: ${artifacts}\n`);
} catch (error) {
  failure = error;
  trace.runtimeFailure = exactError(error);
  await writeTrace().catch(() => undefined);
  throw error;
} finally {
  for (const child of running) {
    if (child.exitCode === null && child.pid !== undefined) {
      killTree(child.pid);
    }
  }
  await new Promise((resolve) => setTimeout(resolve, 500));
  try {
    await rm(tempRoot, {
      recursive: true,
      force: true,
      maxRetries: 20,
      retryDelay: 100,
    });
  } catch (error) {
    if (failure === null) throw error;
  }
}

function hasAvailableText(messagePage, text) {
  return messagePage.messages.some(
    (message) => message.content.kind === "available" && message.content.text === text,
  );
}

// Polls `channelId` on `page` for `timeoutMs`, failing immediately if
// `text` ever shows up as available content. Unlike `waitFor`, running out
// the clock here with the text still absent is the success case (Bob is
// expected to have lost access), so it returns a result instead of
// throwing; the two accepted outcomes are "the text stayed absent the
// whole time" and "a read failed with a code that itself proves the loss
// of access" (`scoped_not_member`/`scoped_no_channel_access`). Any other
// error, or the text appearing, is a genuine failure and propagates.
async function assertMessageStaysHidden(page, spaceId, channelId, text, timeoutMs, label) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    let messagePage;
    try {
      messagePage = await scopedChannelMessages(page, spaceId, channelId);
    } catch (error) {
      const code = scopedErrorCode(error);
      if (code !== null && ACCEPTABLE_POST_KICK_CODES.has(code)) {
        return { outcome: "error", code };
      }
      throw error;
    }
    assert.equal(
      hasAvailableText(messagePage, text),
      false,
      `${label} saw the post-kick message that should have been withheld`,
    );
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  return { outcome: "absent", code: null };
}

// -- Scoped-command call wrappers --
//
// Thin wrappers over `invoke`, one per `scoped_*` Tauri command this smoke
// calls, using the same command name and camelCase argument keys as their
// `src/bridge/scoped*Bridge.ts` counterparts.

async function scopedCreateSpace(page, name) {
  return invoke(page, "scoped_create_space", { name });
}

async function scopedCreateChannel(page, spaceId, name) {
  return invoke(page, "scoped_create_channel", {
    spaceId,
    name,
    access: { kind: "open" },
    channelType: "text",
  });
}

async function scopedCreateInviteLink(page, spaceId, targetAccountId) {
  return invoke(page, "scoped_create_invite_link", { spaceId, targetAccountId });
}

async function scopedRedeemInviteLink(page, linkText) {
  return invoke(page, "scoped_redeem_invite_link", { linkText });
}

async function scopedListSpaces(page) {
  return invoke(page, "scoped_list_spaces");
}

async function scopedSpaceMembers(page, spaceId) {
  return invoke(page, "scoped_space_members_page", { spaceId, after: null, limit: 500 });
}

async function scopedSendMessage(page, spaceId, channelId, text) {
  return invoke(page, "scoped_send_message", { spaceId, channelId, text });
}

async function scopedChannelMessages(page, spaceId, channelId, before = null, limit = 50) {
  return invoke(page, "scoped_channel_messages", { spaceId, channelId, before, limit });
}

async function scopedKickMember(page, spaceId, accountId) {
  return invoke(page, "scoped_kick_member", { spaceId, accountId });
}

// -- Shared runtime helpers --
//
// Copied from messages-runtime-smoke.mjs (this repo copies rather than
// shares smoke helpers): account onboarding, network readiness, the
// `invoke`/`snapshot` plumbing, process lifecycle and polling.

async function createReadyAccount(page, displayName) {
  // Current onboarding has experience/privacy and optional-password steps.
  // Use the existing anatomy rather than obsolete headings and .seed-grid.
  const card = (step) =>
    page.locator(`[data-scope="onboarding-card"][data-step="${step}"]:not([inert])`);
  const primary = (step) =>
    card(step).locator('[data-part="actions"] button[data-variant="primary"]');
  for (const step of ["experience", "connection-privacy"]) {
    await card(step).waitFor();
    await primary(step).click();
  }
  await card("account").locator('[data-scope="onboarding"][data-kind="create"] button').click();
  await card("password").locator('[data-part="actions"] button:not([type="submit"])').click();
  const wordNodes = card("backup").locator('[data-scope="onboarding"][data-part="word"]');
  await wordNodes.first().waitFor();
  const words = await wordNodes.allTextContents();
  assert.ok(words.length >= 12, "backend omitted account mnemonic");
  const backup = await invoke(page, "resume_account_backup");
  backup.backupWords = "";
  await primary("backup").click();
  const inputs = card("backup").locator('[data-part="verify-grid"] input');
  await inputs.first().waitFor();
  assert.equal(await inputs.count(), 3);
  for (let index = 0; index < 3; index++)
    await inputs.nth(index).fill(words[backup.verificationPositions[index]]);
  await primary("backup").click();
  words.fill("");
  await card("profile").locator('input[autocomplete="name"]').fill(displayName);
  await primary("profile").click();
  await primary("ready").click({ timeout: workflowTimeoutMs });
  await page.locator("[data-inbox-bell]").first().waitFor();
  await waitFor(
    async () => readyAccount(await snapshot(page)).profile?.displayName === displayName,
    workflowTimeoutMs,
    `${displayName} profile did not commit`,
  );
  return readyAccount(await snapshot(page));
}

async function waitForNetworkReady(page, label) {
  await waitFor(
    async () => (await snapshot(page)).backend.network.state === "ready",
    workflowTimeoutMs,
    `${label} network did not become ready`,
  );
}

function readyAccount(current) {
  assert.equal(current.account.state, "ready", "account is not ready");
  return current.account;
}

async function snapshot(page) {
  return invoke(page, "get_app_snapshot");
}

// A Tauri command rejects with a plain `{ code, diagnostic }` object, which
// Playwright cannot carry out of `page.evaluate` (it arrives as "Object"), so
// the page catches it and hands back a JSON copy.
async function invoke(page, command, args = {}) {
  const result = await page.evaluate(
    async ({ command, args }) => {
      try {
        return { ok: true, value: await window.__TAURI_INTERNALS__.invoke(command, args) };
      } catch (error) {
        return {
          ok: false,
          error:
            error !== null && typeof error === "object"
              ? JSON.parse(JSON.stringify(error))
              : { message: String(error) },
        };
      }
    },
    { command, args },
  );
  if (result.ok) return result.value;
  const failure = new Error(
    `${command} failed with exact backend error ${JSON.stringify(result.error)}`,
    { cause: result.error },
  );
  failure.code = typeof result.error?.code === "string" ? result.error.code : null;
  throw failure;
}

async function startApp(dataDir, label) {
  const port = reservePortSync();
  const env = { ...process.env };
  delete env.HUB_NETWORK_DISABLED;
  Object.assign(env, {
    HUB_DATA_DIR: dataDir,
    HUB_NETWORK_LOCAL_ONLY: "1",
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US`,
    WEBVIEW2_USER_DATA_FOLDER: path.join(tempRoot, `webview-${label}`),
  });
  const child = spawn(desktopExecutable, [], {
    env,
    stdio: "ignore",
    windowsHide: true,
  });
  running.add(child);
  const endpoint = `http://127.0.0.1:${port}`;
  await waitFor(async () => {
    if (child.exitCode !== null) {
      throw new Error(`${label} exited before WebView2 initialized`);
    }
    try {
      return (await fetch(`${endpoint}/json/version`)).ok;
    } catch {
      return false;
    }
  }, startupTimeoutMs, `${label} WebView2 CDP endpoint did not start`);
  const browser = await chromium.connectOverCDP(endpoint);
  const context = browser.contexts()[0];
  assert.ok(context, `${label} did not expose WebView2 context`);
  await waitFor(
    () => context.pages().length > 0,
    5_000,
    `${label} did not expose a page`,
  );
  const page = context.pages()[0];
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    const location = message.location();
    if (
      message.text().includes("404 (Not Found)") &&
      location.url.endsWith("/favicon.ico")
    ) {
      return;
    }
    pageErrors.push(`console: ${message.text()}`);
  });
  await page.waitForLoadState("domcontentloaded");
  return { process: child, browser, page, pageErrors };
}

async function assertNoPageErrors(app, label) {
  await app.page.waitForTimeout(250);
  assert.deepEqual(app.pageErrors, [], `${label} emitted page error`);
}

function reservePortSync() {
  const script = [
    "$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)",
    "$listener.Start()",
    "$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port",
    "$listener.Stop()",
    "Write-Output $port",
  ].join("; ");
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-Command", script],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 0, "failed to reserve CDP port");
  const port = Number.parseInt(result.stdout.trim(), 10);
  assert.ok(Number.isInteger(port) && port > 0);
  return port;
}

function killTree(pid) {
  spawnSync("taskkill.exe", ["/PID", String(pid), "/T", "/F"], {
    stdio: "ignore",
  });
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return;
      lastError = null;
    } catch (error) {
      lastError = exactError(error);
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(
    lastError === null
      ? message
      : `${message}; last exact error: ${JSON.stringify(lastError)}`,
  );
}

function exactError(error) {
  if (error && typeof error === "object") {
    return {
      name: error.name ?? null,
      message: error.message ?? String(error),
      code: error.code ?? error.cause?.code ?? null,
    };
  }
  return { name: null, message: String(error), code: null };
}

function scopedErrorCode(error) {
  if (error && typeof error === "object") {
    if (typeof error.code === "string") return error.code;
    const cause = error.cause;
    if (cause && typeof cause === "object" && typeof cause.code === "string") {
      return cause.code;
    }
  }
  return null;
}

async function writeTrace() {
  await writeFile(
    path.join(artifacts, "spaces-runtime-trace.json"),
    `${JSON.stringify(trace, null, 2)}\n`,
    "utf8",
  );
}
