// Recover data mode against real clients. The feature is merged, so these
// checks must run: a damaged store moves aside, the old folder is scanned and
// imported through the host's own salvage journal, and the recovered device is
// a new device of the same account. Every restart uses the H1 harness exit.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { access, stat } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { runtimeExecutable } from "./runtime/runtime-feature.mjs";
import { createCheckLog } from "./runtime/regression-checks.mjs";
import { createRegressionFixture } from "./runtime/regression-fixture.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const log = createCheckLog("recover");
await log.flush();
const harness = createRegressionFixture({
  prefix: "hub-regression-recover-",
  executable,
  chromium,
  log,
});
const {
  wait, invoke, tryInvoke, snapshot, createAccount, fixture, friend, createSpace, sendDm,
  dmTexts, spaceTexts, corruptStore, startupCode, screenText, relaunch,
} = harness;

let exitCode = 0;
/** A recover scenario keeps one fixture across several checks; failures do not stop the rest. */
async function check(issue, step, operation) {
  try {
    const detail = await operation();
    await log.pass(issue, step, detail === undefined ? "" : harness.clean(detail));
    harness.assertBackground(`after ${issue} ${step}`);
    return true;
  } catch (error) {
    if (typeof error?.expectedPending === "string") {
      await log.expectedPending(issue, step, error.expectedPending, harness.clean(error.message));
      harness.assertBackground(`after ${issue} ${step}`);
      return false;
    }
    exitCode = 1;
    await log.fail(issue, step, harness.clean(error?.stack ?? error));
    harness.assertBackground(`after ${issue} ${step}`);
    return false;
  }
}
function marker(prefix) {
  return `${prefix}-${randomUUID().slice(0, 8)}`;
}
async function openRoute(app, route) {
  const root = await app.page.evaluate(() => new URL("/", location.href).href);
  await app.page.goto(`${root}${route.replace(/^\//u, "")}`);
  await app.page.locator("body").waitFor();
  await app.page.waitForTimeout(250);
}
async function prepareBroken(f, { block = false, sibling = false } = {}) {
  const A = await f.start("a");
  const B = await f.start("b");
  const C = block ? await f.start("c") : null;
  const D = sibling ? await f.start("d") : null;
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  const carol = C ? await createAccount(C, "Carol") : null;
  await friend(A, B);
  if (C) {
    await friend(A, C);
    await invoke(A, "block_contact", { peerAccountId: carol.account.accountId });
    await wait(async () => (await snapshot(A)).account.contacts.some(
      (item) => item.accountId === carol.account.accountId && item.state === "blocked"),
    "the block did not settle");
  }
  const dmMarker = marker("DM");
  await sendDm(A, bob.account.accountId, dmMarker);
  await wait(async () => (await dmTexts(B, alice.account.accountId)).includes(dmMarker),
    "the DM marker did not arrive");
  const spaceName = marker("Space");
  const space = await createSpace(A, spaceName);
  const channelMarker = marker("Channel");
  await invoke(A, "scoped_send_message", {
    spaceId: space.spaceId,
    channelId: space.channelId,
    text: channelMarker,
    replyTo: null,
    mentions: null,
  });
  await invoke(A, "set_presence_settings", {
    shareStatus: false,
    typingIndicators: false,
  });
  if (D) {
    await harness.pairDevice(A, D);
    await harness.settle(D);
    // The restore reads a complete sibling: wait until D holds the friend and
    // the Space this fixture just made.
    await wait(async () => {
      const value = await snapshot(D);
      const spaces = await invoke(D, "scoped_list_spaces").catch(() => ({ spaces: [] }));
      return value.account.contacts.some(
        (item) => item.accountId === bob.account.accountId && item.state === "accepted") &&
        spaces.spaces.some((item) => item.spaceId === space.spaceId) ? value : null;
    }, "the sibling device did not receive the fixture's account state", 120_000);
  }
  const before = await snapshot(A);
  if (C) await f.stop("c");
  await f.stop("a");
  await corruptStore(f, "a", "half");
  const damaged = await f.start("a");
  const code = await wait(async () => await startupCode(damaged),
    "the damaged store did not report a startup code");
  return {
    f, A: damaged, B, C, D, alice, bob, carol, code,
    dmMarker, spaceName, channelMarker,
    spaceId: space.spaceId, channelId: space.channelId,
    accountId: before.account.accountId,
    oldDeviceId: before.account.deviceId,
  };
}
async function finishRecovery(f, setup) {
  // The real path: the startup screen's own button sets the offer flag before
  // it asks the host to move the data aside and restart.
  const clicked = setup.A.page.getByRole("button", { name: /^Recover data$/iu })
    .first()
    .click()
    .catch(() => undefined);
  const again = await relaunch(f, "a");
  await clicked;
  await wait(async () => (await tryInvoke(again, "get_app_snapshot")).ok,
    "the recovered client did not answer");
  return again;
}
// -- Start fresh (the other way out) ----------------------------------------

{
  const f = await fixture(["a", "b"]);
  try {
    const setup = await prepareBroken(f);
    await check("REC", "REC the failure screen offers both ways out", async () => {
      assert.match(setup.code, /store_corrupt|store_open_failed|store_io_failed/u,
        `unexpected startup code ${setup.code}`);
      const body = await screenText(setup.A);
      assert.match(body, /Recover data/iu, "the screen has no Recover data");
      assert.match(body, /Start fresh/iu, "the screen has no Start fresh");
      assert.match(body, /kept|deleted/iu, "the copy does not say the old data is kept");
      return `code=${setup.code}; both actions shown`;
    });
    await check("REC", "REC Start fresh keeps the old folder and lists it", async () => {
      const restarting = tryInvoke(setup.A, "move_data_aside_and_restart");
      const restarted = await relaunch(f, "a");
      await restarting;
      await wait(async () => {
        const value = await tryInvoke(restarted, "get_app_snapshot");
        return value.ok && value.value.account.state === "uninitialized";
      }, "Start fresh did not land in onboarding");
      const rows = await invoke(restarted, "list_old_data");
      assert.equal(rows.length, 1, `list_old_data has ${rows.length} rows`);
      const row = rows[0];
      assert.ok(row.bytes > 0, "the old folder reports no size");
      assert.equal(typeof row.modified_ms, "number", "the old folder has no date");
      assert.equal(row.has_database, true, "the old folder has no database flag");
      assert.ok((await stat(path.join(row.path, "hub.redb"))).size > 0,
        "the moved folder lost hub.redb");
      return `1 row, ${row.bytes} bytes, database=${row.has_database}`;
    });
  } finally {
    await f.close();
  }
}

// -- Recover, scan and import ------------------------------------------------

{
  const f = await fixture(["a", "b", "c", "d"]);
  try {
    const setup = await prepareBroken(f, { block: true, sibling: true });
    let recovered = null;
    let scan = null;
    await check("REC", "REC Recover data restarts and offers the recovery", async () => {
      const again = await finishRecovery(f, setup);
      recovered = again;
      const status = await invoke(again, "salvage_status");
      assert.ok(status.source, "salvage_status reports no source");
      await wait(async () => /Recover your old data/iu.test(await screenText(again)),
        "the recovery offer is not in the DOM");
      const body = await screenText(again);
      assert.match(body, /Recover your old data/iu, "the offer title is missing");
      assert.match(body, /kept aside|Nothing was deleted/iu, "the offer does not say the data is kept");
      return `source=${String(status.source).split(/[\\/]/u).at(-1)}`;
    });
    await check("REC", "REC the scan lists each category with a state and counts", async () => {
      scan = await invoke(recovered, "salvage_scan");
      assert.ok(Array.isArray(scan.categories) && scan.categories.length > 0,
        "the scan listed no categories");
      const keys = new Set(scan.categories.map((category) => category.key));
      for (const required of ["keys", "profile", "friends", "blocks", "spaces", "dm_history", "settings"]) {
        assert.equal(keys.has(required), true, `the scan has no ${required} category`);
      }
      for (const category of scan.categories) {
        const states = [
          category.available,
          category.done,
          category.unreadable,
          category.not_found,
          category.another_version,
        ].filter(Boolean);
        assert.equal(states.length >= 1, true,
          `${category.key} has no contract state`);
        for (const field of ["read", "damaged", "skipped", "bytes"]) {
          assert.equal(typeof category[field], "number", `${category.key}.${field} is not a number`);
        }
        if (category.unreadable || category.not_found || category.another_version) {
          assert.equal(category.read, 0,
            `${category.key} claims ${category.read} rows while unreadable`);
        }
      }
      return `${scan.categories.length} categories, states and counts present`;
    });
    await check("REC", "REC importing the chosen categories brings them back", async () => {
      const available = scan.categories
        .filter((category) => category.available && !category.done)
        .map((category) => category.key);
      assert.ok(available.length > 0, "the scan offered no category to import");
      // The fixture never set an app password, so the old root reads without one.
      assert.equal(scan.root_needs_password, false,
        "the fixture's old root unexpectedly needs a password");
      await invoke(recovered, "salvage_import", { categories: available, password: null });
      const completed = await wait(async () => {
        const value = await invoke(recovered, "salvage_status");
        if (value.state === "failed") {
          const snap = await snapshot(recovered).catch(() => null);
          throw new Error(
            `salvage failed: ${value.error ?? "no error code"}; account=` +
            `${snap?.account.state ?? "unreadable"}; restore=` +
            `${JSON.stringify(snap?.account.restoreStatus ?? snap?.account.restore_status ?? null)}`,
          );
        }
        return value.state === "completed" ? value : null;
      }, "salvage did not finish", 240_000);
      const account = await wait(async () => {
        const value = await snapshot(recovered).catch(() => null);
        return value?.account.state === "ready" ? value.account : null;
      }, "the recovered account did not open", 120_000);
      assert.equal(account.accountId, setup.accountId, "the recovery installed another account");
      const contacts = await wait(async () => {
        const value = await snapshot(recovered);
        const bob = value.account.contacts.find(
          (item) => item.accountId === setup.bob.account.accountId && item.state === "accepted");
        const carol = value.account.contacts.find(
          (item) => item.accountId === setup.carol.account.accountId && item.state === "blocked");
        return bob && carol ? value.account : null;
      }, "the recovered friends or block are missing", 120_000);
      assert.ok(contacts.contacts.some(
        (item) => item.accountId === setup.bob.account.accountId && item.state === "accepted"),
      "the friend is not listed");
      assert.ok(contacts.contacts.some(
        (item) => item.accountId === setup.carol.account.accountId && item.state === "blocked"),
      "the block did not survive");
      const texts = await wait(async () => {
        const values = await dmTexts(recovered, setup.bob.account.accountId);
        return values.includes(setup.dmMarker) ? values : null;
      }, "the recovered DM history is missing", 120_000);
      assert.ok(texts.includes(setup.dmMarker), "the DM marker is unreadable");
      const spaces = await wait(async () => {
        const value = await invoke(recovered, "scoped_list_spaces");
        return value.spaces.some((space) => space.spaceId === setup.spaceId) ? value : null;
      }, "the recovered Space is missing", 120_000);
      assert.ok(spaces.spaces.some((space) => space.spaceId === setup.spaceId));
      const channel = await wait(async () => {
        const values = await spaceTexts(recovered, setup.spaceId, setup.channelId);
        return values.includes(setup.channelMarker) ? values : null;
      }, "the recovered channel history is missing", 120_000);
      assert.ok(channel.includes(setup.channelMarker), "the channel marker is unreadable");
      const presence = await invoke(recovered, "get_presence_settings");
      assert.equal(presence.shareStatus, false, "the recovered settings did not come back");
      assert.equal(presence.typingIndicators, false, "the recovered settings did not come back");
      for (const category of completed.categories) {
        if (category.unreadable || category.not_found || category.another_version) {
          assert.equal(category.done, false,
            `${category.key} was called recovered although the scan could not read it`);
        }
      }
      return `friend, DM, Space, block and settings back; ${available.length} categories imported`;
    });
    await check("REC", "REC the recovered device is a new device of the same account", async () => {
      const value = await snapshot(recovered);
      assert.equal(value.account.state, "ready",
        `the import left the account ${value.account.state}`);
      assert.equal(value.account.accountId, setup.accountId, "the account id changed");
      assert.notEqual(value.account.deviceId, setup.oldDeviceId, "the old device key was reused");
      const seen = await wait(async () => (await snapshot(setup.B)).account.contacts.find(
        (item) => item.accountId === setup.accountId && item.state === "accepted") ?? null,
      "Bob no longer sees the account");
      assert.ok(seen, "Bob lost the recovered account");
      const text = marker("recovered-live");
      await sendDm(recovered, setup.bob.account.accountId, text);
      const received = await wait(async () => {
        const values = await dmTexts(setup.B, setup.accountId);
        return values.includes(text) ? values : null;
      }, "the recovered device cannot DM Bob", 120_000);
      assert.equal(received.filter((item) => item === text).length, 1,
        "the recovered DM arrived more than once");
      return `same account, new device ${value.account.deviceId.slice(0, 6)}; DM once`;
    });
    await check("REC", "REC a category that ends with a note has a stable outcome", async () => {
      const status = await invoke(recovered, "salvage_status");
      const noted = status.categories.find((category) => category.note);
      if (!noted) return harness.expectedPending("recover-data",
        "no category carries a note in this fixture");
      if (noted.outcome === undefined) {
        return harness.expectedPending("recover-data",
          "SalvageCategoryDto has no outcome code yet (pending-next-rounds host gap)");
      }
      assert.ok(["imported", "noted", "skipped"].includes(noted.outcome),
        `unexpected category outcome ${noted.outcome}`);
      if (noted.outcome === "noted" || noted.outcome === "skipped") {
        assert.equal(noted.done, false, "a noted category claims to be recovered");
      }
      return `${noted.key}=${noted.outcome}`;
    });
  } finally {
    await f.close();
  }
}

// -- Skip and delete ---------------------------------------------------------

{
  const f = await fixture(["a", "b"]);
  try {
    const setup = await prepareBroken(f);
    let skippedFolder = null;
    await check("REC", "REC skip leaves a clean fresh account", async () => {
      const again = await finishRecovery(f, setup);
      // Opening the offer scans before Skip exists; the host has no journal
      // until then, so scan first and then skip.
      await invoke(again, "salvage_scan");
      const skipped = await invoke(again, "salvage_skip");
      assert.equal(skipped.state, "skipped", `skip left the job ${skipped.state}`);
      const account = await snapshot(again);
      assert.equal(account.account.state, "uninitialized",
        "skip imported an account");
      const rows = await invoke(again, "list_old_data");
      assert.equal(rows.length, 1, "skip removed the old folder from the list");
      skippedFolder = rows[0];
      return `state=skipped; old folder still listed`;
    });
    await check("REC", "REC deleting old data removes only that folder", async () => {
      assert.ok(skippedFolder, "no old folder to delete");
      const again = f.apps.get("a");
      const liveDir = again.client.dataDir;
      const outside = path.join(path.dirname(liveDir), "not-a-moved-folder");
      const refused = await tryInvoke(again, "delete_old_data", { path: outside });
      assert.equal(refused.ok, false, "a path outside the listed rows was accepted");
      assert.match(String(refused.code ?? refused.message), /salvage_path_refused|refused/u,
        `unexpected outside-path answer ${refused.code ?? refused.message}`);
      await invoke(again, "delete_old_data", { path: skippedFolder.path });
      const rows = await invoke(again, "list_old_data");
      assert.equal(rows.length, 0, "the deleted folder is still listed");
      await assert.rejects(access(skippedFolder.path), (error) => error?.code === "ENOENT",
        "the old folder still exists");
      assert.ok((await stat(path.join(liveDir, "hub.redb"))).size > 0,
        "deleting the old folder touched the live data");
      return "row and folder gone; live data untouched; outside path refused";
    });
  } finally {
    await f.close();
  }
}

const summary = await log.finish();
console.log(`Recover regression checks: ${summary.checks.length} recorded in ${summary.file}`);
process.exitCode = exitCode;
