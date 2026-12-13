// The real-client fixture every regression smoke builds on: one runtime root per
// check, at most four off-screen clients, and the small helpers the checks share.
// A check owns its clients; `check` closes the current fixture even when it throws.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { access, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { readForegroundWindow } from "./foreground-state.mjs";
import {
  createRuntimeRoot,
  isUnknownCommand,
  launchDesktopClient,
  pollUntil,
  prepareRuntimeClients,
  removeRuntimeRoot,
  stopDesktopClient,
} from "./harness.mjs";

/** The harness's own exit code for a restart (H1). */
export const RESTART_EXIT_CODE = 75;

/**
 * Builds the helper set for one regression area. `chromium` is the Playwright
 * module; `executable` is the runtime-e2e binary and `log` the area's check log.
 */
export function createRegressionFixture({ prefix, executable, chromium, log }) {
  const apps = new Map();
  const secrets = new Set();
  const roots = new Set();
  let current = null;
  let exitCode = 0;

  function wait(operation, message, timeoutMs = 90_000) {
    return pollUntil(operation, { timeoutMs, intervalMs: 150, message });
  }
  function clean(value) {
    let text = String(value);
    for (const secret of secrets) if (secret) text = text.replaceAll(secret, "[redacted]");
    return text;
  }
  function secret(value) {
    if (value) secrets.add(String(value));
    return value;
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
        answer: typeof error.payload === "string"
          ? error.payload
          : error.payload?.message ?? null,
      };
    }
  }
  const snapshot = (app) => invoke(app, "get_app_snapshot");

  /** One invoke; a known command's own refusal still proves that it exists. */
  async function commandExists(app, name) {
    const result = await tryInvoke(app, name, {});
    return result.ok || !isUnknownCommand(result, name);
  }
  /**
   * The first line of a pending check: throws the expected-pending result when
   * the lane's command is not in this build. The day the lane merges the same
   * check continues without an edit.
   */
  async function pendingUnless(app, command, issue, step, lane) {
    if (await commandExists(app, command)) return false;
    const error = new Error(`${command} is not in this build`);
    error.expectedPending = lane;
    error.pendingIssue = issue;
    error.pendingStep = step;
    throw error;
  }
  /** Behaviour-based pending result for a feature whose command already exists. */
  function expectedPending(lane, detail = "") {
    const error = new Error(detail || "the feature is not in this build");
    error.expectedPending = lane;
    throw error;
  }

  async function settle(app, timeoutMs = 90_000) {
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
    assert.ok(ids.length <= 5, "the harness prepares at most five client directories");
    assert.ok(ids.length >= 1, "a regression check needs a client");
    // The harness prepares at least three client directories; a check starts
    // only the ones it names, so the spare slots cost nothing.
    const prepared = [...ids];
    for (const spare of ["spare1", "spare2"]) {
      if (prepared.length >= 3) break;
      if (!prepared.includes(spare)) prepared.push(spare);
    }
    const owner = await createRuntimeRoot(prefix);
    roots.add(owner);
    const clients = await prepareRuntimeClients(owner, prepared);
    const f = {
      owner,
      clients,
      apps: new Map(),
      async start(id, options = {}) {
        const client = clients.find((candidate) => candidate.clientId === id);
        assert.ok(client, `unknown client ${id}`);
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
  /**
   * H1: waits for a restart that the harness owns (exit code 75), then starts
   * the same client again on the same data dir. The caller starts the restart
   * command itself; it never answers because the process exits.
   */
  async function relaunch(f, id, timeoutMs = 120_000) {
    const app = f.apps.get(id);
    assert.ok(app, `client ${id} is not running`);
    await wait(
      () => app.child.exitCode !== null,
      `${app.label} did not exit for the restart`,
      timeoutMs,
    );
    assert.equal(
      app.child.exitCode,
      RESTART_EXIT_CODE,
      `${app.label} exited ${app.child.exitCode}, not the harness restart code`,
    );
    await f.forget(id);
    return f.start(id);
  }
  function closeModal(app) {
    return app.page.keyboard.press("Escape").catch(() => undefined);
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
    // T49 adds four comparison words to every pairing. The approval call waits
    // for them, so answer them while it is in flight.
    const wordsSupported = await commandExists(owner, "answer_pairing_words");
    const approving = invoke(owner, "approve_pairing", { pairingCode: pairing.pairing_code });
    if (wordsSupported) {
      const comparison = await wait(async () => {
        const [ownerValue, joinerValue] = await Promise.all([snapshot(owner), snapshot(joiner)]);
        const prompt = ownerValue.account.pairingApproval ??
          ownerValue.account.pairing_approval ?? null;
        const joining = joinerValue.account.pairing;
        return prompt && joining?.state === "comparing"
          ? { ownerSession: prompt.sessionId ?? prompt.session_id, joinerSession: joining.session_id }
          : null;
      }, "the pairing comparison did not show", 30_000);
      await invoke(owner, "answer_pairing_words", {
        sessionId: comparison.ownerSession,
        matches: true,
      });
      await invoke(joiner, "answer_pairing_words", {
        sessionId: comparison.joinerSession,
        matches: true,
      });
    }
    await approving;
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
    const created = await invoke(owner, "scoped_create_space", { name, joinPolicy: "approval" });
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
  async function check(issue, step, operation) {
    try {
      const detail = await operation();
      await log.pass(issue, step, detail === undefined ? "" : clean(detail));
      assertBackground(`after ${issue} ${step}`);
      return true;
    } catch (error) {
      if (typeof error?.expectedPending === "string") {
        await log.expectedPending(
          issue,
          step,
          error.expectedPending,
          clean(error.message),
        );
        assertBackground(`after ${issue} ${step}`);
        return false;
      }
      exitCode = 1;
      await log.fail(issue, step, clean(error?.stack ?? error));
      assertBackground(`after ${issue} ${step}`);
      return false;
    } finally {
      const f = current;
      current = null;
      if (f) await f.close().catch(async (error) => {
        exitCode = 1;
        await log.fail(issue, "fixture cleanup", clean(error?.stack ?? error));
      });
    }
  }
  async function finish() {
    return { exitCode, summary: await log.finish() };
  }

  return {
    apps,
    secrets,
    roots,
    get exitCode() {
      return exitCode;
    },
    wait,
    clean,
    secret,
    assertBackground,
    invoke,
    tryInvoke,
    snapshot,
    commandExists,
    pendingUnless,
    expectedPending,
    settle,
    preferences,
    createAccount,
    fixture,
    relaunch,
    closeModal,
    remoteDevices,
    pairDevice,
    friend,
    createSpace,
    inviteToSpace,
    sendDm,
    restoreFromWords,
    removeDevices,
    describe,
    hardStop,
    dmTexts,
    spaceTexts,
    logicalState,
    corruptStore,
    startupCode,
    screenText,
    check,
    finish,
  };
}

/** Reads a client's localStorage and sessionStorage values as one searchable text. */
export async function webStorageText(app) {
  return app.page.evaluate(() => {
    const values = [];
    for (const storage of [localStorage, sessionStorage]) {
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index) ?? "";
        values.push(key, storage.getItem(key) ?? "");
      }
    }
    return values.join("\n");
  });
}

/** The document's visible text with the account switcher removed. */
export async function pageTextWithoutSwitcher(app) {
  return app.page.evaluate(() => {
    const clone = document.body.cloneNode(true);
    for (const node of clone.querySelectorAll('[data-scope="identity-strip"][data-part="root"]')) {
      node.remove();
    }
    return clone.innerText;
  });
}

/** Every line the runtime notification sink captured for this run. */
export async function noticeLines(file) {
  try {
    return (await readFile(file, "utf8")).split("\n").filter(Boolean).map((line) => JSON.parse(line));
  } catch (error) {
    if (error?.code === "ENOENT") return [];
    throw error;
  }
}

const ROUTES = {
  "/home": { label: "Home", marker: 'section[data-scope="home"][data-part="root"]' },
  "/messages": { label: "Messages", marker: '[data-scope="messages-nav"][data-part="root"]' },
  "/people": { label: "People", marker: '[data-scope="people-stage"][data-part="body"]' },
  "/spaces": { label: "Spaces", marker: 'section[data-scope="spaces-dashboard"][data-part="root"]' },
  "/devices": { label: "Devices", marker: '[data-scope="devices-header"][data-part="root"]' },
};

/**
 * Opens a product route through the shell's own navigation. The app uses a
 * memory router, so `page.goto("/messages")` reloads the app on Home; a nav
 * click before the shell mounts also stays on Home. Wait for the link (the
 * shell is up), click it, and wait for the route's own marker.
 */
export async function openProductRoute(app, route) {
  const destination = ROUTES[route];
  if (destination === undefined) throw new Error(`unknown product route ${route}`);
  const link = app.page.locator(
    'a[data-scope="sysnav"][data-part="item"][data-kind="destination"]' +
    `[href="${route}"]`,
  ).first();
  if (await link.isVisible().catch(() => false)) {
    await link.click();
  } else {
    const more = app.page.locator('[data-scope="sysnav"] button[aria-haspopup="menu"]').last();
    await more.click();
    await app.page.getByRole("menuitem", { name: new RegExp(`^${destination.label}$`, "u") }).click();
  }
  await app.page.locator(destination.marker).first().waitFor({ state: "visible" });
}
