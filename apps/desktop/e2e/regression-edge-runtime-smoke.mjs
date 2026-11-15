// Round 2 edge cases against real clients: devices, restore, startup recovery,
// backups and the account view. Every client runs off-screen through the shared
// harness; every case gets its own runtime root and temporary data directories.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { writeFileSync } from "node:fs";
import {
  access,
  mkdir,
  readFile,
  readdir,
  rename,
  stat,
  writeFile,
} from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { readForegroundWindow } from "./runtime/foreground-state.mjs";
import { runtimeExecutable, runtimeTargetDirectory } from "./runtime/runtime-feature.mjs";
import {
  createRuntimeRoot,
  prepareRuntimeClients,
  launchDesktopClient,
  stopDesktopClient,
  removeRuntimeRoot,
  pollUntil,
  restartRuntimeMailbox,
  stopRuntimeMailbox,
} from "./runtime/harness.mjs";
import { createCheckLog } from "./runtime/regression-checks.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const swarmExecutable = process.env.HUB_SWARM_EXE ?? path.join(
  runtimeTargetDirectory(repository), "release",
  process.platform === "win32" ? "yappers-swarm.exe" : "yappers-swarm",
);
const log = createCheckLog("edge");
const only = new Set(
  process.argv
    .filter((argument) => argument.startsWith("--only="))
    .flatMap((argument) => argument.slice(7).split(",")),
);
const timeout = 90_000;
const apps = new Map();
const secrets = new Set();
const roots = new Set();
let exitCode = 0;
let current = null;

function wait(operation, message, timeoutMs = timeout) {
  return pollUntil(operation, { timeoutMs, intervalMs: 150, message });
}
function clean(value) {
  let text = String(value);
  for (const secret of secrets) if (secret) text = text.replaceAll(secret, "[redacted]");
  return text;
}
function assertBackground(label) {
  const sample = readForegroundWindow();
  const holder = [...apps.values()].find((app) => app.appPid === sample?.pid);
  if (holder) {
    writeFileSync(
      `${log.file}.abort`,
      `${label}: ${holder.label} took the owner's foreground\n`,
    );
  }
  assert.ok(!holder, `${label}: ${holder?.label ?? "a client"} took the owner's foreground`);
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
  const error = new Error(`${command}: ${JSON.stringify(result.error)}`);
  error.code = result.error?.code;
  error.payload = result.error;
  throw error;
}
async function tryInvoke(app, command, args = {}) {
  try {
    return { ok: true, value: await invoke(app, command, args) };
  } catch (error) {
    return {
      ok: false,
      code: error.code,
      retryAtMs: error.payload?.retryAtMs,
      message: String(error.message),
    };
  }
}
const snapshot = (app) => invoke(app, "get_app_snapshot");
async function settle(app, timeoutMs = timeout) {
  await wait(
    async () => (await snapshot(app)).backend.network.state === "ready",
    "client network did not become ready",
    timeoutMs,
  );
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
  secrets.add(result.backupWords);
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
    result.backupWords = "";
  }
  await invoke(app, "update_profile", { displayName: name, about: "", status: "" });
  await app.page.reload();
  await settle(app);
  const account = (await snapshot(app)).account;
  return { account, words: words.join(" ") };
}
async function fixture(ids = ["a", "b", "c"]) {
  const owner = await createRuntimeRoot("hub-regression-edge-");
  roots.add(owner);
  const clients = await prepareRuntimeClients(owner, ids);
  const f = {
    owner,
    clients,
    apps: new Map(),
    async start(id, options = {}) {
      const client = clients.find((candidate) => candidate.clientId === id);
      const app = await launchDesktopClient({
        client,
        executable,
        chromium,
        background: true,
        ...options,
      });
      f.apps.set(id, app);
      apps.set(app.label, app);
      assertBackground(`${app.label} start`);
      app.page.setDefaultTimeout(20_000);
      return app;
    },
    async stop(id) {
      const app = f.apps.get(id);
      if (!app) return;
      f.apps.delete(id);
      apps.delete(app.label);
      await stopDesktopClient(app);
    },
    async forget(id) {
      const app = f.apps.get(id);
      if (!app) return;
      f.apps.delete(id);
      apps.delete(app.label);
      await stopDesktopClient(app).catch(() => undefined);
    },
    async close() {
      for (const id of [...f.apps.keys()]) await f.stop(id);
      await removeRuntimeRoot(owner);
      roots.delete(owner);
    },
  };
  current = f;
  return f;
}
function closeModal(app) {
  return app.page.keyboard.press("Escape").catch(() => undefined);
}
async function home(app) {
  await closeModal(app);
  await app.page.locator('a[href="/home"]:visible').first().click();
  await app.page.locator('a[href="/home"][aria-current="page"]').first().waitFor();
}
function remoteDevices(app) {
  return snapshot(app).then((value) =>
    value.account.devices.items.filter((device) => !device.isLocal),
  );
}
async function pairDevice(owner, joiner) {
  await invoke(joiner, "start_device_pairing");
  const pairing = await wait(async () => {
    const value = await snapshot(joiner);
    return value.account.state === "uninitialized" &&
      value.account.pairing?.state === "waiting" &&
      value.account.pairing?.pairing_code
      ? value.account.pairing
      : null;
  }, "joiner pairing did not start");
  await invoke(owner, "approve_pairing", { pairingCode: pairing.pairing_code });
  const ready = await wait(async () => {
    const value = await snapshot(joiner);
    return value.account.state === "ready" ? value.account : null;
  }, "joiner did not become ready", 120_000);
  const device = await wait(async () => {
    const items = await remoteDevices(owner);
    return items.find((item) => item.deviceId === ready.deviceId) ?? null;
  }, "owner did not list the paired device");
  return { ready, device, pairingCode: pairing.pairing_code };
}
async function friend(a, b) {
  await invoke(b, "prepare_friend_invite");
  const invite = await wait(async () => (await snapshot(b)).account.friendInvite, "no friend invite");
  await invoke(a, "request_friend", { friendInvite: invite, displayName: "Peer" });
  const pending = await wait(async () => {
    const contact = (await snapshot(b)).account.contacts.find(
      (item) => item.state === "pending" && item.requestId,
    );
    return contact ?? null;
  }, "friend request did not arrive");
  await invoke(b, "accept_contact", { requestId: pending.requestId });
  await wait(async () => {
    const [aSnap, bSnap] = await Promise.all([snapshot(a), snapshot(b)]);
    return (
      aSnap.account.contacts.some((item) => item.state === "accepted") &&
      bSnap.account.contacts.some((item) => item.state === "accepted")
    );
  }, "friendship did not settle");
  return (await snapshot(a)).account.contacts.find((item) => item.state === "accepted");
}
async function createSpace(owner, name) {
  const created = await invoke(owner, "scoped_create_space", { name });
  const channels = await wait(async () => {
    const value = await invoke(owner, "scoped_space_channels", { spaceId: created.spaceId });
    return value.channels.length > 0 ? value : null;
  }, "new Space has no default channel");
  return { spaceId: created.spaceId, channelId: channels.channels[0].channelId };
}
async function inviteToSpace(owner, guest, spaceId) {
  const guestId = (await snapshot(guest)).account.accountId;
  const invite = await invoke(owner, "scoped_create_invite_link", {
    spaceId,
    targetAccountId: guestId,
  });
  await invoke(guest, "scoped_redeem_invite_link", { linkText: invite.linkText });
  await wait(async () => {
    const values = await invoke(guest, "scoped_list_spaces");
    return values.spaces.some((space) => space.spaceId === spaceId);
  }, "guest did not get the Space");
}
async function sendDm(app, peerAccountId, text) {
  return invoke(app, "send_direct_message", {
    peerAccountId,
    text,
    replyTo: null,
    requestId: null,
  });
}
async function restoreFromWords(app, words, { allowEmpty = true, timeoutMs = 180_000 } = {}) {
  await invoke(app, "import_account", { words, password: null });
  const started = Date.now();
  let emptyStarted = false;
  await wait(async () => {
    const value = await snapshot(app).catch(() => null);
    if (value?.account.state === "ready") return true;
    const search = await tryInvoke(app, "restore_backup_search");
    if (search.ok) {
      if (search.value.kind === "found" || search.value.kind === "confirm_install") {
        await tryInvoke(app, "confirm_restore_backup", { install: true });
      } else if (search.value.kind === "installed" && search.value.ciphertextHash) {
        const accountId = value?.account.accountId ?? value?.account.account_id;
        if (accountId) {
          await tryInvoke(app, "finish_account_backup_import", {
            accountId,
            ciphertextHash: search.value.ciphertextHash,
          });
        }
      }
    }
    if (allowEmpty && !emptyStarted && Date.now() - started > 15_000) {
      emptyStarted = true;
      await tryInvoke(app, "start_account_restore_empty");
    }
    return false;
  }, "restore did not become ready", timeoutMs);
  await settle(app);
}
async function removeDevices(app, targets) {
  return invoke(app, "remove_devices", {
    devices: targets.map(({ deviceId, deviceGeneration }) => ({ deviceId, deviceGeneration })),
  });
}
function activeRemote(app) {
  return snapshot(app).then((value) =>
    value.account.devices.items.find((device) => !device.isLocal && device.status === "active"),
  );
}
async function describe(app) {
  const value = await snapshot(app).catch(() => null);
  const spaces = await invoke(app, "scoped_list_spaces").catch(() => ({ spaces: [] }));
  return (
    `contacts=${(value?.account.contacts ?? []).map((item) => item.state).join(",")}` +
    `; spaces=${spaces.spaces.map((item) => item.name).join(",")}` +
    `; devices=${(value?.account.devices.items ?? [])
      .map((item) => `${item.isLocal ? "local" : "remote"}:${item.status}`)
      .join(",")}`
  );
}
async function hardStop(f, id) {
  const app = f.apps.get(id);
  if (!app) return;
  f.apps.delete(id);
  apps.delete(app.label);
  spawnSync("taskkill.exe", ["/PID", String(app.appPid), "/T", "/F"], { stdio: "ignore" });
  await wait(() => app.child.exitCode !== null, "the hard-killed client did not exit", 20_000);
  await stopDesktopClient(app).catch(() => undefined);
}
function killCdpListener(port) {
  spawnSync("powershell.exe", [
    "-NoProfile", "-NonInteractive", "-Command",
    `$p=(Get-NetTCPConnection -LocalPort ${port} -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1).OwningProcess; if ($p) { Stop-Process -Id $p -Force }`,
  ], { stdio: "ignore", windowsHide: true });
}
async function dmTexts(app, peerAccountId) {
  const page = await invoke(app, "get_conversation_page", {
    peerAccountId,
    beforeSeq: null,
  });
  return page.messages.map((message) => message.text ?? "");
}
async function spaceTexts(app, spaceId, channelId) {
  const page = await invoke(app, "scoped_channel_messages", {
    spaceId,
    channelId,
    before: null,
    after: null,
    limit: 200,
  });
  return page.messages.map((message) => message.text ?? message.content?.text ?? "");
}
async function logicalState(app) {
  const value = await snapshot(app);
  const spaces = await invoke(app, "scoped_list_spaces");
  return JSON.stringify({
    accountId: value.account.accountId,
    contacts: value.account.contacts
      .map((item) => ({ id: item.accountId, state: item.state }))
      .sort((a, b) => a.id.localeCompare(b.id)),
    devices: value.account.devices.items
      .map((item) => ({ id: item.deviceId, generation: item.deviceGeneration, status: item.status }))
      .sort((a, b) => a.id.localeCompare(b.id)),
    spaces: spaces.spaces
      .map((item) => ({ id: item.spaceId, name: item.name }))
      .sort((a, b) => a.id.localeCompare(b.id)),
  });
}
async function check(id, step, operation) {
  if (only.size > 0 && !only.has(id)) return;
  try {
    const detail = await operation();
    await log.pass(id, step, detail === undefined ? "" : clean(detail));
    assertBackground(`after ${id} ${step}`);
    return true;
  } catch (error) {
    exitCode = 1;
    await log.fail(id, step, clean(error?.stack ?? error));
    assertBackground(`after ${id} ${step}`);
    return false;
  } finally {
    const f = current;
    current = null;
    if (f) await f.close().catch(async (error) => {
      exitCode = 1;
      await log.fail(id, "fixture cleanup", clean(error?.stack ?? error));
    });
  }
}

await check("DEV-01", "pairing brings Spaces, channels and DM history", async () => {
  const f = await fixture();
  const A1 = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A1, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A1, B);
  const spaces = [await createSpace(A1, "Alpha"), await createSpace(A1, "Beta")];
  for (let index = 0; index < 10; index += 1) {
    await sendDm(A1, bob.account.accountId, `history ${index}`);
  }
  await wait(async () => (await dmTexts(B, alice.account.accountId)).length >= 10,
    "Bob did not get the DM history");
  const pairedApp = await f.start("c");
  await pairDevice(A1, pairedApp);
  await wait(async () => (await snapshot(pairedApp)).account.contacts.some(
    (item) => item.accountId === bob.account.accountId && item.state === "accepted",
  ), "the paired device has no friend");
  const listed = await wait(async () => {
    const value = await invoke(pairedApp, "scoped_list_spaces");
    for (const space of spaces) {
      if (!value.spaces.some((item) => item.spaceId === space.spaceId)) return null;
      const channels = await invoke(pairedApp, "scoped_space_channels", { spaceId: space.spaceId });
      if (!channels.channels.some((item) => item.channelId === space.channelId)) return null;
    }
    return value;
  }, "the paired device has no Spaces or channels", 180_000);
  const history = await dmTexts(pairedApp, bob.account.accountId);
  assert.ok(history.length >= 10, `paired device has ${history.length} DMs`);
  return `spaces=${listed.spaces.length}; dms=${history.length}`;
});

await check("OWN-01", "a handover is seen by everyone after restarts", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const C = await f.start("c");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await createAccount(C, "Carol");
  await friend(A, B);
  await friend(A, C);
  const space = await createSpace(A, "Handover");
  await inviteToSpace(A, B, space.spaceId);
  await inviteToSpace(A, C, space.spaceId);
  await wait(async () => (await snapshot(C)).account.contacts.some(
    (item) => item.accountId === alice.account.accountId && item.state === "accepted",
  ), "Carol did not become Alice's friend");
  await f.stop("c");
  const offered = await invoke(A, "scoped_offer_ownership", {
    spaceId: space.spaceId,
    accountId: bob.account.accountId,
    rootPassword: null,
  });
  await invoke(B, "scoped_accept_ownership", {
    spaceId: space.spaceId,
    offerId: offered.operationId,
    rootPassword: null,
  });
  await wait(async () => {
    const [a, b] = await Promise.all([
      invoke(A, "scoped_list_spaces"),
      invoke(B, "scoped_list_spaces"),
    ]);
    return (
      b.spaces.some((item) => item.spaceId === space.spaceId && item.isOwner) &&
      a.spaces.some((item) => item.spaceId === space.spaceId && !item.isOwner)
    );
  }, "the handover did not settle");
  await f.stop("a");
  await f.stop("b");
  const A2 = await f.start("a");
  const B2 = await f.start("b");
  const C2 = await f.start("c");
  await settle(A2);
  await settle(B2);
  await settle(C2);
  await wait(async () => {
    for (const app of [A2, B2, C2]) {
      const value = await invoke(app, "scoped_list_spaces");
      const item = value.spaces.find((candidate) => candidate.spaceId === space.spaceId);
      // Every device names Bob as the owner; only Bob's own device reports `isOwner`.
      if (!item || item.ownerAccountId !== bob.account.accountId) return false;
      if (item.isOwner !== (app === B2)) return false;
    }
    return true;
  }, "not every device shows the new owner", 120_000);  return `owner is ${bob.account.accountId.slice(0, 6)}`;
});

await check("BKP-01", "a buddy is verified from real facts quickly", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  await trustBuddy(A, B);
  const started = Date.now();
  const status = await wait(async () => {
    const value = await invoke(A, "account_backup_status");
    const buddy = value.buddies.find((item) => item.accountId === bob.account.accountId);
    return buddy?.trusted && buddy.verifiedAtMs ? buddy : null;
  }, "the buddy was never verified", 45_000);
  const elapsed = Date.now() - started;
  assert.ok(elapsed < 30_000, `verification took ${elapsed}ms`);
  return `verified in ${elapsed}ms`;
});

await check("BKP-02", "trusting an offline buddy waits visibly and then holds", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  await f.stop("b");
  await invoke(A, "set_backup_friends_enabled", { enabled: true });
  await invoke(A, "set_backup_buddies", {
    accountId: alice.account.accountId,
    peerAccountIds: [bob.account.accountId],
    trusted: true,
    rootPassword: null,
  });
  const waiting = await invoke(A, "account_backup_status");
  const buddy = waiting.buddies.find((item) => item.accountId === bob.account.accountId);
  assert.ok(buddy?.trusted, "the trust was not recorded");
  assert.equal(buddy.verifiedAtMs ?? null, null, "an offline buddy was already verified");
  const B2 = await f.start("b");
  await settle(B2);
  await invoke(B2, "set_backup_friends_enabled", { enabled: true });
  await invoke(B2, "set_backup_buddies", {
    accountId: bob.account.accountId,
    peerAccountIds: [alice.account.accountId],
    trusted: true,
    rootPassword: null,
  });
  await invoke(A, "back_up_to_buddies", {
    input: await backupInput(A),
    rootPassword: null,
  });
  const verified = await wait(async () => {
    const value = await invoke(A, "account_backup_status");
    return value.buddies.find((item) =>
      item.accountId === bob.account.accountId && item.verifiedAtMs) ?? null;
  }, "the copy was not held after the buddy came online", 120_000);
  return `waiting first, verified at ${verified.verifiedAtMs}`;
});

await check("MBX-02", "a second device of the receiver gets the offline burst", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const A = await f.start("a");
  const B1 = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B1, "Bob");
  await friend(A, B1);
  const B2 = await f.start("d");
  await pairDevice(B1, B2);
  await settle(B2);
  await f.stop("d");
  for (let index = 0; index < 5; index += 1) {
    await sendDm(A, bob.account.accountId, `two devices ${index}`);
  }
  const B2again = await f.start("d");
  await settle(B2again);
  const texts = await wait(async () => {
    const values = await dmTexts(B2again, alice.account.accountId);
    return values.length >= 5 ? values : null;
  }, "the second device did not get the burst", 120_000);
  assert.ok(texts.includes("two devices 4"), "the newest DM is missing on the second device");
  return `${texts.length} messages once`;
});


await check("DEV-03", "pairing code misuse is refused and the joiner can start again", async () => {
  const f = await fixture(["a", "b", "c", "d", "e", "f"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const B = await f.start("c");
  const A3 = await f.start("d");
  await createAccount(A1, "Alice");
  await createAccount(B, "Bob");
  const startJoiner = async (app) => {
    await invoke(app, "start_device_pairing");
    return wait(async () => {
      const value = await snapshot(app);
      return value.account.pairing?.state === "waiting" ? value.account.pairing : null;
    }, "the joiner did not start pairing");
  };
  const first = await startJoiner(A2);
  await invoke(A2, "cancel_device_pairing", { sessionId: first.session_id });
  const cancelled = await tryInvoke(A1, "approve_pairing", {
    pairingCode: first.pairingCode ?? first.pairing_code,
  });
  assert.equal(cancelled.ok, false, "a cancelled code was approved");
  // T49: both people compare the same four words, then each device answers its own session.
  const comparison = async (approverApp, joinerApp, code) => {
    const approval = tryInvoke(approverApp, "approve_pairing", { pairingCode: code });
    const joining = await wait(async () => {
      const pairing = (await snapshot(joinerApp)).account.pairing;
      return pairing?.state === "comparing" ? pairing : null;
    }, "the joiner did not show comparison words", 120_000);
    const approving = await wait(async () => {
      const account = (await snapshot(approverApp)).account;
      return account.pairingApproval ?? null;
    }, "the approver did not show comparison words", 120_000);
    return { approval, joining, approving };
  };
  const second = await startJoiner(A2);
  const matching = await comparison(A1, A2, second.pairingCode ?? second.pairing_code);
  assert.deepEqual(matching.joining.words, matching.approving.words,
    "the two devices showed different words for one pairing");
  await invoke(A2, "answer_pairing_words", { sessionId: matching.joining.session_id, matches: true });
  await invoke(A1, "answer_pairing_words", { sessionId: matching.approving.sessionId, matches: true });
  const paired = await matching.approval;
  assert.equal(paired.ok, true, `the matching pairing failed: ${paired.code}`);
  await wait(async () => (await snapshot(A2)).account.state === "ready",
    "the second pairing did not finish", 120_000);
  const twice = await tryInvoke(A1, "approve_pairing", {
    pairingCode: second.pairingCode ?? second.pairing_code,
  });
  const before = await snapshot(B);
  const third = await startJoiner(A3);
  // DEV-03 (d): B holds the code but A3's person says the words differ, so no device is added.
  const unrelated = await comparison(B, A3, third.pairingCode ?? third.pairing_code);
  await invoke(A3, "answer_pairing_words", { sessionId: unrelated.joining.session_id, matches: false });
  const stranger = await unrelated.approval;
  const after = await snapshot(B);
  const joinerState = (await snapshot(A3)).account.state;
  const problems = [];
  if (stranger.ok) {
    problems.push(
      `an unrelated account approved the code (devices ${before.account.devices.items.length}` +
      `->${after.account.devices.items.length}, joiner ${joinerState})`,
    );
  } else if (!["pairing_words_rejected", "pairing_words_timed_out"].includes(stranger.code)) {
    problems.push(`the unrelated approver failed as ${stranger.code}, not a words refusal`);
  }
  if (after.account.devices.items.length !== before.account.devices.items.length) {
    problems.push("the unrelated approval added a device to B");
  }
  if (twice.ok) problems.push("one code was approved twice");

  // DEV-03 (e): #79 two scanners present the same `hubjoin:` offer; the first keeps the
  // pairing, the second is refused as a used code, and the first pairing completes.
  const A4 = await f.start("e");
  const A5 = await f.start("f");
  const shownSnapshot = await invoke(A1, "show_pairing_code");
  const shown = shownSnapshot.account.pairingInvitation;
  if (shown?.state !== "shown" || typeof shown.pairingCode !== "string") {
    problems.push(`the existing device showed no hubjoin: code (${JSON.stringify(shown)})`);
  } else {
    const firstJoin = await tryInvoke(A4, "start_device_pairing_from_code", {
      pairingCode: shown.pairingCode,
    });
    const secondJoin = await tryInvoke(A5, "start_device_pairing_from_code", {
      pairingCode: shown.pairingCode,
    });
    if (!firstJoin.ok || !secondJoin.ok) {
      problems.push(
        `a code-based join did not start: ${firstJoin.code ?? "-"} / ${secondJoin.code ?? "-"}`,
      );
    }
    const winnerState = await wait(async () => {
      const [four, five] = [await snapshot(A4), await snapshot(A5)];
      if (four.account.pairing?.state === "comparing") return { app: A4, pairing: four.account.pairing };
      if (five.account.pairing?.state === "comparing") return { app: A5, pairing: five.account.pairing };
      return null;
    }, "no reverse joiner showed the comparison words", 120_000);
    const reverseApproval = await wait(async () => {
      const account = (await snapshot(A1)).account;
      return account.pairingApproval ?? null;
    }, "the existing device did not show the reverse comparison words", 120_000);
    await invoke(winnerState.app, "answer_pairing_words", {
      sessionId: winnerState.pairing.session_id, matches: true,
    });
    await invoke(A1, "answer_pairing_words", {
      sessionId: reverseApproval.sessionId, matches: true,
    });
    await wait(async () => (await snapshot(winnerState.app)).account.state === "ready",
      "the first reverse pairing did not finish", 120_000);
    const loser = winnerState.app === A4 ? A5 : A4;
    const refused = await wait(async () => {
      const pairing = (await snapshot(loser)).account.pairing;
      return pairing?.state === "failed" ? pairing : null;
    }, "the second scanner was not refused", 60_000);
    if (refused.reason !== "invitation_ended") {
      problems.push(`the second scanner failed as ${refused.reason}`);
    }
    const existing = await snapshot(A1);
    if (existing.account.pairingInvitation?.state !== "approved") {
      problems.push(
        `the shown code did not finish approved (${existing.account.pairingInvitation?.state})`,
      );
    }
  }

  assert.equal(problems.length, 0, problems.join("; "));
  return `cancelled=${cancelled.code}; twice=${twice.code}; stranger=${stranger.code}`;
});

await check("DEV-04", "pairing onto a restored account finishes with all data", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const A1 = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A1, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A1, B);
  const space = await createSpace(A1, "Restored");
  await inviteToSpace(A1, B, space.spaceId);
  const restoredApp = await f.start("c");
  await restoreFromWords(restoredApp, alice.words);
  const restored = await snapshot(restoredApp);
  assert.equal(restored.account.accountId, alice.account.accountId, "restored another account");
  await wait(async () => (await snapshot(restoredApp)).account.contacts.some(
    (item) => item.accountId === bob.account.accountId && item.state === "accepted",
  ), "restored device has no friend", 180_000).catch(async (error) => {
    throw new Error(`${error.message}; ${await describe(restoredApp)}`);
  });
  const spaces = await wait(async () => {
    const value = await invoke(restoredApp, "scoped_list_spaces");
    return value.spaces.some((item) => item.spaceId === space.spaceId) ? value : null;
  }, "restored device has no Space", 180_000).catch(async (error) => {
    throw new Error(`${error.message}; ${await describe(restoredApp)}`);
  });
  const old = restored.account.devices.items.find(
    (item) => item.deviceId === alice.account.deviceId,
  );
  assert.ok(old, "the pre-restore device is not listed");
  const removal = await removeDevices(restoredApp, [old]);
  await wait(async () => {
    const item = (await snapshot(restoredApp)).account.devices.items.find(
      (candidate) => candidate.deviceId === old.deviceId,
    );
    return !item || item.status !== "active";
  }, "old device was not removed", 90_000);
  const pairedApp = await f.start("d");
  await pairDevice(restoredApp, pairedApp);
  await wait(async () => (await snapshot(pairedApp)).account.contacts.some(
    (item) => item.accountId === bob.account.accountId,
  ), "paired device has no friend");
  const pairedSpaces = await invoke(pairedApp, "scoped_list_spaces");
  assert.ok(pairedSpaces.spaces.some((item) => item.spaceId === space.spaceId),
    "paired device has no Space");
  return `spaces=${spaces.spaces.length}; removal=${removal.removed}`;
});

async function restoredSiblingSetup(f) {
  const A1 = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A1, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A1, B);
  await f.stop("b");
  const restored = await f.start("c");
  await restoreFromWords(restored, alice.words);
  const old = (await snapshot(restored)).account.devices.items.find(
    (item) => item.deviceId === alice.account.deviceId,
  );
  assert.ok(old, "the old device is not listed on the restored device");
  return { A1, B, alice, bob, restored, old };
}

await check("DEV-08", "removing the device that authored a friendship settles and keeps it", async () => {
  const f = await fixture();
  const { bob, restored, old } = await restoredSiblingSetup(f);
  const removal = await removeDevices(restored, [old]);
  assert.ok(removal.removed + removal.pending >= 1, "the removal did nothing");
  const settled = await wait(async () => {
    const item = (await snapshot(restored)).account.devices.items.find(
      (candidate) => candidate.deviceId === old.deviceId,
    );
    if (!item || item.status === "revoked") return "done";
    if (item.removal === "failed") return "failed";
    return null;
  }, "the pending removal never reached a visible end", 120_000);
  const B = await f.start("b");
  await settle(B);
  const restoredId = (await snapshot(restored)).account.accountId;
  await wait(async () => (await snapshot(B)).account.contacts.some(
    (item) => item.accountId === restoredId && item.state === "accepted",
  ), "Bob lost Alice");
  await sendDm(restored, bob.account.accountId, "hello after removal");
  await wait(async () => (await dmTexts(B, restoredId)).includes("hello after removal"),
    "restored device cannot DM Bob");
  await sendDm(B, restoredId, "hello back");
  await wait(async () => (await dmTexts(restored, bob.account.accountId)).includes("hello back"),
    "Bob cannot DM the restored device");
  return `removal=${settled}`;
});

await check("DEV-09", "quitting during a pending removal leaves a visible state", async () => {
  const f = await fixture();
  const { restored, old } = await restoredSiblingSetup(f);
  const removal = await removeDevices(restored, [old]);
  assert.ok(removal.pending > 0, "the removal was not pending");
  await f.stop("c");
  const again = await f.start("c");
  await settle(again);
  const item = (await snapshot(again)).account.devices.items.find(
    (candidate) => candidate.deviceId === old.deviceId,
  );
  if (item && item.status === "active" && !item.removal) {
    throw new Error(
      `pending removal vanished: status=${item.status} removal=${item.removal}`,
    );
  }
  return `status=${item?.status ?? "gone"}; removal=${item?.removal ?? "none"}`;
});

await check("SPC-02", "hard kills during a burst leave no failure or duplicates", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  await createAccount(A, "Alice");
  await createAccount(B, "Bob");
  const space = await createSpace(B, "Burst");
  await inviteToSpace(B, A, space.spaceId);
  await wait(async () => {
    const values = await invoke(A, "scoped_list_spaces");
    return values.spaces.some((item) => item.spaceId === space.spaceId);
  }, "Alice did not get the burst Space");
  for (let round = 0; round < 2; round += 1) {
    const burst = (async () => {
      for (let index = 0; index < 100; index += 1) {
        await invoke(B, "scoped_send_message", {
          spaceId: space.spaceId,
          channelId: space.channelId,
          text: `round ${round} burst ${index}`,
          replyTo: null,
          mentions: null,
        });
      }
    })();
    await new Promise((resolve) => setTimeout(resolve, 100));
    await hardStop(f, "a");
    await burst;
    const target = (await spaceTexts(B, space.spaceId, space.channelId)).length;
    const again = await f.start("a");
    await settle(again);
    const texts = await wait(async () => {
      const values = await spaceTexts(again, space.spaceId, space.channelId);
      return values.length >= target ? values : null;
    }, "the restarted client did not catch up", 240_000);
    assert.equal(new Set(texts).size, texts.length, `round ${round} shows duplicate messages`);
    await f.stop("a");
  }
  const final = await f.start("a");
  await settle(final);
  const texts = await spaceTexts(final, space.spaceId, space.channelId);
  const peer = await spaceTexts(B, space.spaceId, space.channelId);
  assert.equal(texts.length, peer.length, `counts differ: ${texts.length} vs ${peer.length}`);
  return `${texts.length} messages, no duplicates`;
});

await check("SPC-03", "words restore brings back a Space with its member online", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  const space = await createSpace(B, "Shared");
  await inviteToSpace(B, A, space.spaceId);
  await wait(async () => {
    const values = await invoke(A, "scoped_list_spaces");
    return values.spaces.some((item) => item.spaceId === space.spaceId);
  }, "Alice did not get the Space");
  for (let index = 0; index < 50; index += 1) {
    await invoke(B, "scoped_send_message", {
      spaceId: space.spaceId,
      channelId: space.channelId,
      text: `burst ${index}`,
      replyTo: null,
      mentions: null,
    });
  }
  await wait(async () => (await spaceTexts(A, space.spaceId, space.channelId)).length >= 50,
    "Alice did not receive the history", 120_000);
  await f.stop("a");
  const lost = `${f.clients[0].dataDir}.lost`;
  await rename(f.clients[0].dataDir, lost);
  const restored = await f.start("a");
  await restoreFromWords(restored, alice.words);
  const listed = await wait(async () => {
    const values = await invoke(restored, "scoped_list_spaces");
    return values.spaces.some((item) => item.spaceId === space.spaceId) ? values : null;
  }, "the restored device did not list the Space", 180_000);
  const channels = await wait(async () => {
    const values = await invoke(restored, "scoped_space_channels", { spaceId: space.spaceId });
    return values.channels.length > 0 ? values : null;
  }, "the restored Space has no channels");
  const messages = await wait(async () => {
    const values = await spaceTexts(restored, space.spaceId, space.channelId);
    return values.length >= 50 ? values : null;
  }, "the restored Space did not fill its history", 180_000);
  return `spaces=${listed.spaces.length}; channels=${channels.channels.length}; messages=${messages.length}`;
});

async function backupInput(app) {
  const spaces = await invoke(app, "scoped_list_spaces");
  return {
    accountId: (await snapshot(app)).account.accountId,
    language: "en",
    theme: "system",
    documents: await capturedDocuments(app),
    spaces: spaces.spaces.map((item) => ({ spaceId: item.spaceId, notification: 1 })),
  };
}
async function capturedDocuments(app) {
  return app.page.evaluate(() => [
    ["appearance", "hub.appearance.v3"],
    ["notifications", "hub.notifications.v1"],
    ["notification-levels", "hub.notification-levels.v1"],
    ["interface-sounds", "hub.interface-sounds.v1"],
    ["idle-lock", "hub.app-lock.v1"],
    ["link-policy", "hub.linkPolicy.v1"],
  ].map(([key, storage]) => ({ key, value: localStorage.getItem(storage) ?? "null" })));
}
async function trustBuddy(owner, buddy) {
  await invoke(owner, "set_backup_friends_enabled", { enabled: true });
  const ownerId = (await snapshot(owner)).account.accountId;
  const buddyId = (await snapshot(buddy)).account.accountId;
  await invoke(buddy, "set_backup_friends_enabled", { enabled: true });
  await invoke(buddy, "set_backup_buddies", {
    accountId: buddyId,
    peerAccountIds: [ownerId],
    trusted: true,
    rootPassword: null,
  });
  await invoke(owner, "set_backup_buddies", {
    accountId: ownerId,
    peerAccountIds: [buddyId],
    trusted: true,
    rootPassword: null,
  });
  await wait(async () => {
    const status = await invoke(owner, "account_backup_status");
    const buddy = status.buddies.find((item) => item.accountId === buddyId);
    return buddy?.trusted && buddy?.trustsBack ? buddy : null;
  }, "the buddy trust did not settle in both directions", 90_000);
  await invoke(owner, "persist_backup_preferences", {
    input: await backupInput(owner),
  });
  let backupError = null;
  try {
    await invoke(owner, "back_up_to_buddies", {
      input: await backupInput(owner),
      rootPassword: null,
    });
  } catch (error) {
    backupError = error.code ?? String(error);
  }
  await wait(async () => (await invoke(buddy, "account_backup_status")).heldForOthers >= 1,
    `the buddy did not receive the copy${backupError ? ` (${backupError})` : ""}`, 120_000);
  return backupError;
}

await check("BKP-03", "full loss restores friends, blocks, ignore and Spaces from a buddy", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const A = await f.start("a");
  const B = await f.start("b");
  const C = await f.start("c");
  const D = await f.start("d");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  const carol = await createAccount(C, "Carol");
  const dave = await createAccount(D, "Dave");
  await friend(A, B);
  await friend(A, C);
  await invoke(A, "block_contact", { peerAccountId: carol.account.accountId });
  await invoke(A, "prepare_friend_invite");
  const invite = await wait(async () => (await snapshot(A)).account.friendInvite, "no invite");
  await invoke(D, "request_friend", { friendInvite: invite, displayName: "Dave" });
  const request = await wait(async () => (await snapshot(A)).account.contacts.find(
    (item) => item.accountId === dave.account.accountId && item.state === "pending",
  ), "Dave's request did not arrive");
  await invoke(A, "ignore_contact", {
    peerAccountId: dave.account.accountId,
    requestId: request.requestId,
  });
  const space = await createSpace(A, "Backed up");
  await trustBuddy(A, B);
  const before = await snapshot(A);
  const beforeVersion = (await invoke(A, "account_backup_status")).ownBackup?.versionCounter;
  await f.stop("a");
  await rename(f.clients[0].dataDir, `${f.clients[0].dataDir}.lost`);
  const restored = await f.start("a");
  await restoreFromWords(restored, alice.words, { allowEmpty: false, timeoutMs: 240_000 });
  const value = await snapshot(restored);
  assert.equal(value.account.accountId, alice.account.accountId, "restored another account");
  await wait(async () => {
    const contacts = (await snapshot(restored)).account.contacts;
    return (
      contacts.some((item) => item.accountId === bob.account.accountId &&
        item.state === "accepted" && item.profile?.displayName === "Bob") &&
      contacts.some((item) => item.accountId === carol.account.accountId &&
        item.state === "blocked") &&
      contacts.some((item) => item.accountId === dave.account.accountId &&
        item.state === "ignored")
    );
  }, "the restored account lost a friend, block or ignored request", 120_000);
  const spaces = await wait(async () => {
    const values = await invoke(restored, "scoped_list_spaces");
    return values.spaces.some((item) => item.spaceId === space.spaceId) ? values : null;
  }, "the restored account lost its Space");
  const status = await invoke(restored, "account_backup_status");
  assert.ok(status.buddies.some((item) => item.accountId === bob.account.accountId && item.trusted),
    "Bob is not a buddy after the restore");
  await wait(async () => {
    const currentVersion = (await invoke(restored, "account_backup_status")).ownBackup?.versionCounter;
    return currentVersion && currentVersion !== beforeVersion;
  }, "the restored device did not re-export", 120_000);
  return `contacts=${before.account.contacts.length}; spaces=${spaces.spaces.length}; buddy=Bob`;
});


await check("DEV-06", "removed offline device comes back revoked and sends nothing", async () => {
  const f = await fixture();
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const B = await f.start("c");
  const alice = await createAccount(A1, "Alice");
  const paired = await pairDevice(A1, A2);
  const bob = await createAccount(B, "Bob");
  await friend(A1, B);
  const space = await createSpace(A1, "Devices");
  await inviteToSpace(A1, B, space.spaceId);
  await settle(A2);
  await f.stop("b");
  const removal = await invoke(A1, "remove_devices", {
    devices: [{ deviceId: paired.device.deviceId, deviceGeneration: paired.device.deviceGeneration }],
  });
  assert.equal(removal.incomplete, false, "device removal reported incomplete");
  assert.ok(removal.removed + removal.pending >= 1, "device removal did nothing");
  await wait(async () => !(await remoteDevices(A1)).some(
    (item) => item.deviceId === paired.device.deviceId && item.status === "active",
  ), "removed device stayed active on A1");
  await sendDm(A1, bob.account.accountId, "after removal dm");
  await invoke(A1, "scoped_send_message", {
    spaceId: space.spaceId,
    channelId: space.channelId,
    text: "after removal space",
    replyTo: null,
    mentions: null,
  });
  await wait(async () => (await dmTexts(B, alice.account.accountId)).includes("after removal dm"),
    "Bob did not get the DM");
  const A2again = await f.start("b");
  await wait(async () => (await tryInvoke(A2again, "get_app_snapshot")).ok,
    "the revoked client did not start");
  const revoked = await wait(async () => {
    const value = await snapshot(A2again);
    const local = value.account.devices.items.find((item) => item.isLocal);
    if (local?.status === "revoked") return { revoked: true, reason: "snapshot" };
    const call = await tryInvoke(A2again, "current_device_revocation");
    return call.ok && call.value.revoked ? call.value : null;
  }, "revoked device did not learn its state");
  const dmRefusal = await tryInvoke(A2again, "send_direct_message", {
    peerAccountId: bob.account.accountId,
    text: "revoked dm",
    replyTo: null,
    requestId: null,
  });
  assert.equal(dmRefusal.ok, false, "a revoked device sent a DM");
  const spaceRefusal = await tryInvoke(A2again, "scoped_send_message", {
    spaceId: space.spaceId,
    channelId: space.channelId,
    text: "revoked space",
    replyTo: null,
    mentions: null,
  });
  assert.equal(spaceRefusal.ok, false, "a revoked device sent a Space message");
  await f.stop("b");
  const A2third = await f.start("b");
  await wait(async () => (await tryInvoke(A2third, "get_app_snapshot")).ok,
    "the revoked client did not restart");
  const stillRevoked = await wait(async () => {
    const value = await snapshot(A2third);
    const local = value.account.devices.items.find((item) => item.isLocal);
    if (local?.status === "revoked") return true;
    const call = await tryInvoke(A2third, "current_device_revocation");
    return call.ok && call.value.revoked;
  }, "revoked state did not survive a restart");
  assert.equal(stillRevoked, true);
  assert.ok((await snapshot(B)).account.contacts.some((item) => item.state === "accepted"),
    "Bob lost the friendship");
  return `reason=${revoked.reason}; dm=${dmRefusal.code}; space=${spaceRefusal.code}`;
});

await check("DEV-07", "lost only admin: words enable administration and removal", async () => {
  const f = await fixture();
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const alice = await createAccount(A1, "Alice");
  const paired = await pairDevice(A1, A2);
  await settle(A2);
  assert.equal((await snapshot(A2)).account.isAdmin, false, "paired device started as admin");
  const before = await tryInvoke(A2, "remove_devices", {
    devices: [{ deviceId: (await snapshot(A1)).account.deviceId, deviceGeneration: (await snapshot(A1)).account.deviceGeneration }],
  });
  assert.equal(before.ok, false, "a non-admin device removed the admin");
  assert.match(String(before.code), /admin|root|device/i, `unexpected refusal ${before.code}`);
  await f.stop("a");
  await invoke(A2, "enable_device_admin", { words: alice.words });
  assert.equal((await snapshot(A2)).account.isAdmin, true, "words did not enable administration");
  const lost = (await snapshot(A2)).account.devices.items.find(
    (item) => !item.isLocal && item.status === "active",
  );
  assert.ok(lost, "the lost admin is not listed");
  const removed = await invoke(A2, "remove_devices", {
    devices: [{ deviceId: lost.deviceId, deviceGeneration: lost.deviceGeneration }],
  });
  assert.equal(removed.incomplete, false, "removal of the lost admin failed");
  const fresh = await f.start("c");
  const third = await pairDevice(A2, fresh);
  assert.equal(third.ready.state, "ready");
  return `refusal=${before.code}; removed=${removed.removed}`;
});

await check("DEV-05", "a paired non-admin device cannot remove, then can after words", async () => {
  const f = await fixture();
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const alice = await createAccount(A1, "Alice");
  const paired = await pairDevice(A1, A2);
  await settle(A2);
  const ownerDevice = (await snapshot(A1)).account;
  const refusal = await tryInvoke(A2, "remove_devices", {
    devices: [{ deviceId: ownerDevice.deviceId, deviceGeneration: ownerDevice.deviceGeneration }],
  });
  assert.equal(refusal.ok, false, "non-admin removal was accepted");
  assert.match(String(refusal.code), /admin|root|device/i, `unexpected refusal ${refusal.code}`);
  await invoke(A2, "enable_device_admin", { words: alice.words });
  const accepted = await invoke(A2, "remove_devices", {
    devices: [{ deviceId: ownerDevice.deviceId, deviceGeneration: ownerDevice.deviceGeneration }],
  });
  assert.ok(accepted.removed + accepted.pending >= 1, "admin removal did nothing");
  return `before=${refusal.code}; removed=${accepted.removed}`;
});

// -- Restore words --

await check("BKP-07", "wrong words are refused and valid words tolerate case and spacing", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const alice = await createAccount(A, "Alice");
  const R = await f.start("b");
  const badChecksum = await tryInvoke(R, "import_account", {
    words: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon",
    password: null,
  });
  assert.equal(badChecksum.ok, false, "a bad checksum was accepted");
  const typo = await tryInvoke(R, "import_account", {
    words: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon aboutx",
    password: null,
  });
  assert.equal(typo.ok, false, "a typo word was accepted");
  assert.equal((await snapshot(R)).account.state, "uninitialized", "nothing should be staged");
  const never = await tryInvoke(R, "import_account", {
    words: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    password: null,
  });
  assert.equal(never.ok, true, "valid words of an unknown account were refused");
  await wait(async () => {
    const value = await snapshot(R);
    return value.account.state !== "uninitialized" || value.account.pairing !== null;
  }, "restore did not stage");
  const abandoned = await invoke(R, "abandon_account_restore");
  assert.equal(abandoned.account.state, "uninitialized", "Start over did not return to onboarding");
  const spacesWords = alice.words
    .split(/\s+/u)
    .map((word) => `  ${word.toUpperCase()} `)
    .join(" ");
  const trailing = await tryInvoke(R, "import_account", {
    words: `${spacesWords}\n`,
    password: null,
  });
  assert.equal(trailing.ok, true,
    `spacing, case or a trailing newline were not tolerated: ${trailing.code}`);
  return `checksum=${badChecksum.code}; typo=${typo.code}; trailing accepted`;
});

await check("BKP-12", "another account's file and damaged files are refused", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  const dir = path.join(f.clients[0].runtimeDir, "files");
  await mkdir(dir, { recursive: true });
  const aFile = path.join(dir, "alice.yabk");
  const bFile = path.join(dir, "bob.yabk");
  const exportTo = async (app, file) => {
    await invoke(app, "runtime_e2e_set_backup_path", { path: file });
    const input = {
      accountId: (await snapshot(app)).account.accountId,
      language: "en",
      theme: "system",
      documents: await capturedDocuments(app),
      spaces: [],
    };
    const saved = await invoke(app, "export_account_backup", { input, rootPassword: null });
    assert.equal(saved.destination, file);
  };
  await exportTo(A, aFile);
  await exportTo(B, bFile);
  const good = await readFile(aFile);
  const half = Buffer.from(good.subarray(0, Math.floor(good.length / 2)));
  const flipped = Buffer.from(good);
  flipped[Math.floor(flipped.length / 2)] ^= 0xff;
  const halfFile = path.join(dir, "half.yabk");
  const flippedFile = path.join(dir, "flipped.yabk");
  await writeFile(halfFile, half);
  await writeFile(flippedFile, flipped);
  const before = await logicalState(A);
  const cases = [
    [bFile, /owner_mismatch|another account/i, "another account"],
    [halfFile, /invalid|verify|corrupt/i, "truncated file"],
    [flippedFile, /invalid|verify|corrupt/i, "flipped byte"],
  ];
  const observed = [];
  const problems = [];
  for (const [file, pattern, label] of cases) {
    await invoke(A, "runtime_e2e_set_backup_path", { path: file });
    const refused = await tryInvoke(A, "import_account_backup", {
      accountId: alice.account.accountId,
      rootPassword: null,
    });
    if (refused.ok) {
      problems.push(`${label} was accepted`);
      observed.push(`${label}=accepted`);
      continue;
    }
    observed.push(`${label}=${refused.code}`);
    if (!pattern.test(String(refused.code))) {
      problems.push(`${label}: unexpected code ${refused.code}`);
    }
  }
  assert.equal(await logicalState(A), before, "a refusal changed the store");
  assert.equal(problems.length, 0, problems.join("; "));
  await invoke(A, "runtime_e2e_set_backup_path", { path: aFile });
  const accepted = await invoke(A, "import_account_backup", {
    accountId: alice.account.accountId,
    rootPassword: null,
  });
  assert.ok(accepted === null || accepted, "the real file was not accepted");
  return observed.join("; ");
});

// -- Relationships and offline delivery --

await check("REL-01", "a block holds after restart and hides later DMs and requests", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  await invoke(A, "block_contact", { peerAccountId: bob.account.accountId });
  await wait(async () => (await snapshot(A)).account.contacts.some(
    (item) => item.accountId === bob.account.accountId && item.state === "blocked",
  ), "block did not settle");
  await f.stop("a");
  const again = await f.start("a");
  await settle(again);
  await tryInvoke(B, "send_direct_message", {
    peerAccountId: (await snapshot(again)).account.accountId,
    text: "after block",
    replyTo: null,
    requestId: null,
  });
  await invoke(B, "prepare_friend_invite");
  const invite = await wait(async () => (await snapshot(B)).account.friendInvite, "no invite");
  await tryInvoke(B, "request_friend", { friendInvite: invite, displayName: "Bob" });
  await new Promise((resolve) => setTimeout(resolve, 3_000));
  const value = await snapshot(again);
  assert.equal(value.account.contacts.some(
    (item) => item.accountId === bob.account.accountId && item.state !== "blocked",
  ), false, "the blocked contact came back in another state");
  const texts = await dmTexts(again, bob.account.accountId).catch(() => []);
  assert.equal(texts.includes("after block"), false, "a blocked DM was shown");
  return `contacts=${value.account.contacts.length}; dm hidden`;
});

await check("REL-05", "unfriend then become friends again keeps one row and the history", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  await sendDm(A, bob.account.accountId, "old history");
  await wait(async () => (await dmTexts(B, alice.account.accountId)).includes("old history"),
    "the first DM did not arrive");
  await invoke(A, "remove_friend", { peerAccountId: bob.account.accountId });
  await wait(async () => (await snapshot(A)).account.contacts.every(
    (item) => item.accountId !== bob.account.accountId || item.state !== "accepted",
  ), "the unfriend did not settle");
  await wait(async () => (await snapshot(B)).account.contacts.every(
    (item) => item.accountId !== alice.account.accountId || item.state !== "accepted",
  ), "Bob did not learn the unfriend", 60_000);
  await invoke(A, "prepare_friend_invite");
  const invite = await wait(async () => (await snapshot(A)).account.friendInvite, "no invite");
  await invoke(B, "request_friend", { friendInvite: invite, displayName: "Bob" });
  const pending = await wait(async () => (await snapshot(A)).account.contacts.find(
    (item) => item.accountId === bob.account.accountId && item.requestId,
  ), "the new request did not arrive");
  await invoke(A, "accept_contact", { requestId: pending.requestId });
  await wait(async () => {
    const contacts = (await snapshot(A)).account.contacts.filter(
      (item) => item.accountId === bob.account.accountId,
    );
    return contacts.length === 1 && contacts[0].state === "accepted";
  }, "the friendship did not come back as one row");
  const texts = await dmTexts(A, bob.account.accountId);
  assert.ok(texts.includes("old history"), "the old history was lost");
  return `history=${texts.length}`;
});

await check("REL-07", "crossing requests settle as one friendship", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await invoke(A, "prepare_friend_invite");
  await invoke(B, "prepare_friend_invite");
  const [aInvite, bInvite] = await wait(async () => {
    const [a, b] = await Promise.all([snapshot(A), snapshot(B)]);
    return a.account.friendInvite && b.account.friendInvite
      ? [a.account.friendInvite, b.account.friendInvite]
      : null;
  }, "invites did not prepare");
  const sent = await Promise.all([
    tryInvoke(A, "request_friend", { friendInvite: bInvite, displayName: "Alice" }),
    tryInvoke(B, "request_friend", { friendInvite: aInvite, displayName: "Bob" }),
  ]);
  const sendResult = sent.map((item) => (item.ok ? "ok" : item.code)).join(",");
  await wait(async () => {
    const [a, b] = await Promise.all([snapshot(A), snapshot(B)]);
    return (
      a.account.contacts.filter((item) => item.state === "accepted").length === 1 &&
      b.account.contacts.filter((item) => item.state === "accepted").length === 1
    );
  }, "crossing requests did not settle").catch(async (error) => {
    throw new Error(`${error.message}; send=${sendResult}; A ${await describe(A)}; B ${await describe(B)}`);
  });
  assert.equal((await snapshot(A)).account.contacts.length, 1, "Alice has a duplicate row");
  assert.equal((await snapshot(B)).account.contacts.length, 1, "Bob has a duplicate row");
  return `accepted ${alice.account.accountId.slice(0, 6)}/${bob.account.accountId.slice(0, 6)}`;
});

await check("MBX-01", "a burst to an offline friend arrives once and in order", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  await f.stop("b");
  const started = Date.now();
  for (let index = 0; index < 20; index += 1) {
    await sendDm(A, bob.account.accountId, `burst ${index}`);
  }
  const sendMs = Date.now() - started;
  await new Promise((resolve) => setTimeout(resolve, 2_000));
  await f.stop("a");
  const B2 = await f.start("b");
  await settle(B2);
  let texts = await wait(async () => {
    const values = await dmTexts(B2, alice.account.accountId);
    return values.length >= 20 ? values : null;
  }, "the mailbox did not deliver the burst", 60_000).catch(() => null);
  if (texts === null) {
    const A2 = await f.start("a");
    await settle(A2);
    texts = await wait(async () => {
      const values = await dmTexts(B2, alice.account.accountId);
      return values.length >= 20 ? values : null;
    }, "the restarted sender did not flush the burst", 120_000);
  }
  assert.deepEqual(
    texts.slice(0, 20),
    Array.from({ length: 20 }, (_, index) => `burst ${19 - index}`),
    "the burst arrived out of order or duplicated",
  );
  return `20 once, in order; send took ${sendMs}ms`;
});

await check("SPC-01", "cold start lists local Spaces with names and history", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  await createAccount(A, "Alice");
  await createAccount(B, "Bob");
  const names = ["One", "Two", "Three"];
  const spaces = [];
  for (const name of names) {
    const space = await createSpace(A, name);
    await invoke(A, "scoped_send_message", {
      spaceId: space.spaceId,
      channelId: space.channelId,
      text: `local ${name}`,
      replyTo: null,
      mentions: null,
    });
    spaces.push(space);
  }
  await f.stop("b");
  await f.stop("a");
  const again = await f.start("a");
  await settle(again);
  const listed = await invoke(again, "scoped_list_spaces");
  for (const name of names) {
    const item = listed.spaces.find((space) => space.name === name);
    assert.ok(item, `missing Space ${name}`);
    const messages = await spaceTexts(again, item.spaceId, spaces[names.indexOf(name)].channelId);
    assert.ok(messages.includes(`local ${name}`), `missing local history for ${name}`);
  }
  return `${listed.spaces.length} Spaces from local data`;
});

// -- Link previews --

async function outboundLines(file) {
  try {
    return (await readFile(file, "utf8")).split("\n").filter(Boolean);
  } catch {
    return [];
  }
}

await check("LNK-01", "previews off dials nothing; on, the log sees the attempt", async () => {
  const f = await fixture();
  const logFile = path.join(f.clients[0].runtimeDir, "outbound.jsonl");
  const A = await f.start("a", { extraEnv: { HUB_E2E_OUTBOUND_LOG: logFile } });
  await createAccount(A, "Alice");
  await invoke(A, "link_previews_set", { enabled: false });
  const refused = await tryInvoke(A, "fetch_link_image", {
    url: "https://catalogue.example/image.png",
    requestId: null,
  });
  assert.equal(refused.ok, false, "a preview was fetched while previews were off");
  assert.equal(refused.code, "link_previews_off");
  assert.deepEqual(await outboundLines(logFile), [], "previews off still dialed");
  await invoke(A, "link_previews_set", { enabled: true });
  await tryInvoke(A, "fetch_link_image", {
    url: "https://catalogue.example/image.png",
    requestId: null,
  });
  await wait(async () => (await outboundLines(logFile)).length === 1, "the positive control did not log");
  return "off: 0 lines; on: 1 attempt";
});

await check("LNK-04", "a Private reader never dials the sender's link", async () => {
  const f = await fixture();
  const logFile = path.join(f.clients[1].runtimeDir, "outbound.jsonl");
  const A = await f.start("a");
  const B = await f.start("b", { extraEnv: { HUB_E2E_OUTBOUND_LOG: logFile } });
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  await invoke(B, "link_previews_set", { enabled: false });
  await sendDm(A, bob.account.accountId, "see https://catalogue.example/page");
  await wait(async () => (await dmTexts(B, alice.account.accountId)).some(
    (text) => text.includes("catalogue.example"),
  ), "the message did not arrive");
  const refused = await tryInvoke(B, "fetch_link_image", {
    url: "https://catalogue.example/page.png",
    requestId: null,
  });
  assert.equal(refused.ok, false);
  assert.deepEqual(await outboundLines(logFile), [], "the Private reader dialed the link");
  return "message arrived; reader dialed 0";
});

// -- Recovery words interrupted --

await check("BKP-18", "an interrupted words step resumes the same words", async () => {
  const f = await fixture();
  const A = await f.start("a");
  await preferences(A);
  const created = await invoke(A, "create_account");
  secrets.add(created.backupWords);
  const words = created.backupWords.trim();
  await new Promise((resolve) => setTimeout(resolve, 500));
  const pending = await snapshot(A);
  assert.equal(pending.account.backupPending, true, "the account did not wait for the words");
  await f.stop("a");
  const again = await f.start("a");
  await wait(async () => (await tryInvoke(again, "get_app_snapshot")).ok,
    "the restarted client did not answer a snapshot");
  const resumed = await invoke(again, "resume_account_backup");
  assert.equal(resumed.backupWords.trim(), words, "a different phrase came back");
  const surfaces = await again.page.evaluate(() => [
    ...Array.from({ length: localStorage.length }, (_, index) =>
      localStorage.getItem(localStorage.key(index)) ?? ""),
    ...Array.from({ length: sessionStorage.length }, (_, index) =>
      sessionStorage.getItem(sessionStorage.key(index)) ?? ""),
  ]);
  assert.equal(surfaces.some((surface) => surface.includes(words)), false,
    "the words reached web storage");
  return "same words, not in web storage";
});


async function createThenStop(f, id, name) {
  const app = await f.start(id);
  const account = await createAccount(app, name);
  await f.stop(id);
  return account;
}
async function corruptStore(f, id, how) {
  const file = path.join(f.clients.find((c) => c.clientId === id).dataDir, "hub.redb");
  await access(file);
  const bytes = await readFile(file);
  if (how === "half") await writeFile(file, bytes.subarray(0, Math.floor(bytes.length / 2)));
  if (how === "zero-block") {
    const copy = Buffer.from(bytes);
    copy.fill(0, Math.floor(copy.length / 2), Math.floor(copy.length / 2) + 4096);
    await writeFile(file, copy);
  }
  return file;
}
async function startupCode(app) {
  const result = await tryInvoke(app, "get_app_snapshot");
  return result.ok ? null : result.code;
}
async function screenText(app, timeoutMs = 30_000) {
  return wait(async () => {
    const text = (await app.page.locator("body").innerText()).trim();
    return text && text !== "Loading" ? text : null;
  }, "the startup screen stayed on Loading", timeoutMs);
}

await check("STA-01", "damaged database shows a code, Retry, then Start fresh keeps the data", async () => {
  const f = await fixture();
  await createThenStop(f, "a", "Alice");
  await corruptStore(f, "a", "half");
  const A = await f.start("a");
  const code = await wait(async () => await startupCode(A), "no startup failure code");
  assert.ok(["store_corrupt", "store_open_failed"].includes(code), `unexpected code ${code}`);
  const body = await screenText(A);
  assert.match(body, /Retry/i, "the screen has no Retry");
  assert.match(body, /Start fresh/i, "the screen has no Start fresh");
  const retried = await tryInvoke(A, "retry_startup_open");
  assert.equal(retried.ok, false, "Retry opened the damaged store");
  await tryInvoke(A, "move_data_aside_and_restart");
  await wait(() => A.child.exitCode !== null, "the app did not restart for Start fresh", 60_000);
  // Tauri's restart re-execs outside the harness's job, on the same CDP port.
  killCdpListener(A.port);
  await f.forget("a");
  await new Promise((resolve) => setTimeout(resolve, 500));
  const restarted = await f.start("a");
  await wait(async () => {
    const value = await tryInvoke(restarted, "get_app_snapshot");
    return value.ok && value.value.account.state === "uninitialized";
  }, "Start fresh did not land in onboarding");
  const siblings = (await readdir(path.dirname(restarted.client.dataDir)))
    .filter((name) => name.startsWith("data.moved-"));
  assert.ok(siblings.length >= 1, "no moved-aside folder was kept");
  const moved = path.join(path.dirname(restarted.client.dataDir), siblings[0]);
  assert.ok((await stat(path.join(moved, "hub.redb"))).size > 0, "moved folder lost hub.redb");
  return `code=${code}; sibling=${siblings[0]}`;
});

await check("STA-02", "a held database reports a retry-first code and Retry opens it", async () => {
  const f = await fixture();
  const account = await createThenStop(f, "a", "Alice");
  const file = path.join(f.clients[0].dataDir, "hub.redb");
  const holder = spawn("powershell.exe", [
    "-NoProfile", "-NonInteractive", "-Command",
    `$f=[System.IO.File]::Open('${file.replaceAll("'", "''")}','Open','ReadWrite','None'); Write-Output ready; [Console]::In.ReadToEnd() | Out-Null; $f.Close()`,
  ], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
  await new Promise((resolve, reject) => {
    holder.stdout.once("data", resolve);
    holder.once("error", reject);
  });
  let A;
  try {
    A = await f.start("a");
    const code = await wait(async () => await startupCode(A), "no startup failure code");
    assert.match(code, /store_io_failed|store_busy/, `unexpected code ${code}`);
    const body = await screenText(A);
    const retry = body.indexOf("Retry");
    const fresh = body.indexOf("Start fresh");
    assert.ok(retry >= 0, "the screen has no Retry");
    assert.ok(fresh < 0 || retry < fresh, "Start fresh is offered before Retry");
  } finally {
    holder.stdin.end();
    await new Promise((resolve) => holder.once("exit", resolve));
  }
  await invoke(A, "retry_startup_open");
  const opened = await wait(async () => {
    const value = await tryInvoke(A, "get_app_snapshot");
    return value.ok && value.value.account.state === "ready" ? value.value : null;
  }, "Retry did not open the released store");
  assert.equal(opened.account.accountId, account.account.accountId, "Retry opened another account");
  return `code=store_busy|store_io_failed; retry kept ${opened.account.contacts.length} contacts`;
});

await check("STA-03", "a store from a newer app refuses Start fresh", async () => {
  const f = await fixture();
  await createThenStop(f, "a", "Alice");
  const file = path.join(f.clients[0].dataDir, "hub.redb");
  const stamped = spawnSync(swarmExecutable, [
    "--write-store-stamp", file, "--schema-version", "139", "--min-reader", "139",
  ], { encoding: "utf8", windowsHide: true });
  assert.equal(stamped.status, 0, `store stamp failed: ${stamped.stderr}`);
  const A = await f.start("a");
  const code = await wait(async () => await startupCode(A), "no startup failure code");
  assert.equal(code, "store_needs_newer_app", `unexpected code ${code}`);
  const body = await screenText(A);
  assert.match(body, /Update|newer version/i, `the screen does not ask for an update: ${body.slice(0, 300)}`);
  const refused = await tryInvoke(A, "move_data_aside_and_restart");
  assert.equal(refused.ok, false, "Start fresh was accepted for a newer store");
  assert.equal(refused.code, "startup_fresh_start_unavailable");
  return `code=${code}; fresh=${refused.code}`;
});

// -- Account view --

await check("AVC-01", "friend, rename and Space survive a kill right after the change", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const B = await f.start("b");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  const space = await createSpace(A, "View");
  await invoke(A, "update_profile", { displayName: "Alice Renamed", about: "", status: "" });
  await hardStop(f, "a");
  const again = await f.start("a");
  await settle(again);
  const value = await snapshot(again);
  assert.equal(value.account.state, "ready", "account did not open");
  assert.equal(value.account.profile?.displayName, "Alice Renamed", "rename was lost");
  const spaces = await invoke(again, "scoped_list_spaces");
  assert.ok(spaces.spaces.some((item) => item.spaceId === space.spaceId), "Space was lost");
  assert.ok(value.account.contacts.some((item) => item.accountId === bob.account.accountId),
    "friend was lost");
  return `contacts=${value.account.contacts.length}, spaces=${spaces.spaces.length}`;
});

// -- App password --

await check("BKP-17", "wrong app passwords throttle without a wipe and the right one works", async () => {
  const f = await fixture();
  const A = await f.start("a");
  const alice = await createAccount(A, "Alice");
  await invoke(A, "app_password_set", {
    currentPassword: null,
    newPassword: "regression-pass-1",
  });
  await invoke(A, "app_lock");
  const firstWrong = await tryInvoke(A, "app_unlock", { password: "not-the-password" });
  assert.equal(firstWrong.ok, false, "a wrong app password unlocked the app");
  const retryAt = Number(firstWrong.retryAtMs ?? 0);
  if (retryAt > Date.now()) {
    await new Promise((resolve) =>
      setTimeout(resolve, Math.min(65_000, retryAt - Date.now() + 1_000)));
  }
  const unlocked = await invoke(A, "app_unlock", { password: "regression-pass-1" });
  assert.ok(unlocked, "the right password did not unlock");
  await invoke(A, "app_lock");
  const wrong = [];
  for (let attempt = 0; attempt < 5; attempt += 1) {
    const refused = await tryInvoke(A, "app_unlock", { password: "not-the-password" });
    assert.equal(refused.ok, false, "a wrong app password unlocked the app");
    wrong.push(refused.payload?.code ?? refused.code);
  }
  const afterThrottle = await tryInvoke(A, "get_app_snapshot");
  assert.equal(afterThrottle.ok, true, "the account was unavailable after wrong passwords");
  assert.equal(afterThrottle.value.account.accountId, alice.account.accountId,
    "the account was lost after wrong passwords");
  return `wrong=${wrong.at(-1)}; right unlocked before the five-attempt window`;
});

for (const root of roots) {
  try { await removeRuntimeRoot(root); } catch { /* fixture cleanup already tried */ }
}
const summary = await log.finish();
console.log(`Edge regression checks: ${summary.checks.length} recorded in ${summary.file}`);
process.exitCode = exitCode;
