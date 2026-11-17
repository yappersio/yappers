// Recover data mode against real clients. The feature is merged, so these
// checks must run: a damaged store moves aside, the old folder is scanned and
// imported through the host's own salvage journal, and the recovered device is
// a new device of the same account. Every restart uses the H1 harness exit.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { access, readFile, stat, writeFile } from "node:fs/promises";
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
  wait, invoke, tryInvoke, snapshot, createAccount, fixture, friend, createSpace, inviteToSpace,
  sendDm, dmTexts, spaceTexts, corruptStore, startupCode, screenText, relaunch,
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
async function prepareBroken(f, { block = false, sibling = false, readableDatabase = false } = {}) {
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
  // A member is online when the recovery runs, so the Space can fill from it (REC-01).
  await inviteToSpace(A, B, space.spaceId);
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
  // Send the Space message now, so both the online member B and the paired sibling D hold
  // it before the damage: whichever of them the recovered device fills from can serve the
  // channel history (REC-01).
  const channelMarker = marker("Channel");
  await invoke(A, "scoped_send_message", {
    spaceId: space.spaceId,
    channelId: space.channelId,
    text: channelMarker,
    replyTo: null,
    mentions: null,
  });
  const holders = D ? [B, D] : [B];
  await wait(async () => {
    const held = await Promise.all(
      holders.map((app) => spaceTexts(app, space.spaceId, space.channelId)),
    );
    return held.every((values) => values.includes(channelMarker));
  }, "the channel marker did not reach every holder", 120_000);
  const before = await snapshot(A);
  if (C) await f.stop("c");
  await f.stop("a");
  // The import scenario needs a database the salvage can read. Keep the real
  // bytes, show the failure screen with the truncated file, then put the real
  // file back before Recover data moves the folder aside. The failure-screen
  // blocks keep the truncated database.
  const database = path.join(f.clients.find((client) => client.clientId === "a").dataDir,
    "hub.redb");
  const readableBytes = readableDatabase ? await readFile(database) : null;
  await corruptStore(f, "a", "half");
  const damaged = await f.start("a");
  const code = await wait(async () => await startupCode(damaged),
    "the damaged store did not report a startup code");
  if (readableBytes !== null) await writeFile(database, readableBytes);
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
    // Fails if a damaged start hides either way out or stops saying the data is kept.
    await check("REC", "REC the failure screen offers both ways out", async () => {
      assert.match(setup.code, /store_corrupt|store_open_failed|store_io_failed/u,
        `unexpected startup code ${setup.code}`);
      const body = await screenText(setup.A);
      assert.match(body, /Recover data/iu, "the screen has no Recover data");
      assert.match(body, /Start fresh/iu, "the screen has no Start fresh");
      assert.match(body, /kept|deleted/iu, "the copy does not say the old data is kept");
      return `code=${setup.code}; both actions shown`;
    });
    // Fails if Start fresh deletes the old folder or drops its row or database flag.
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
    const setup = await prepareBroken(f, { block: true, sibling: true, readableDatabase: true });
    let recovered = null;
    let scan = null;
    // Fails if Recover data does not restart into the offer with a named source.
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
    // Fails if a category has no contract state or an unreadable one claims read rows.
    await check("REC", "REC the scan lists each category with a state and counts", async () => {
      // Run the UI's own Scan first, so the DOM and the host journal agree.
      await recovered.page.getByRole("button", { name: /^Recover data$/iu }).last().click();
      await wait(async () => /What we found|Choose what to bring back/iu.test(await screenText(recovered)),
        "the scan did not show its result in the DOM");
      scan = await invoke(recovered, "salvage_scan");
      assert.ok(Array.isArray(scan.categories) && scan.categories.length > 0,
        "the scan listed no categories");
      const keys = new Set(scan.categories.map((category) => category.key));
      for (const required of ["keys", "profile", "friends", "blocks", "spaces", "dm_history", "settings"]) {
        assert.equal(keys.has(required), true, `the scan has no ${required} category`);
      }
      const outcomes = new Set([
        "imported", "noted", "skipped", "failed", "not_found", "another_version", "unreadable",
      ]);
      for (const category of scan.categories) {
        assert.ok(outcomes.has(category.outcome),
          `${category.key} has outcome ${category.outcome}`);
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
    // Fails if an imported category is not reported imported, an unreadable one is,
    // or a non-imported DOM row says Recovered.
    await check("REC", "REC importing the chosen categories brings them back", async () => {
      const available = scan.categories
        .filter((category) => category.available && !category.done)
        .map((category) => category.key);
      assert.ok(available.length > 0, "the scan offered no category to import");
      // The fixture never set an app password, so the old root reads without one.
      assert.equal(scan.root_needs_password, false,
        "the fixture's old root unexpectedly needs a password");
      // The UI chooses every importable category and keeps the DOM in step with
      // the journal while the import runs.
      const importButton = recovered.page.getByRole("button", { name: /^Recover selected$/iu })
        .first();
      await importButton.waitFor();
      await importButton.click();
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
      const completedByKey = new Map(completed.categories.map((category) => [category.key, category]));
      const requireImported = (key) => {
        const category = completedByKey.get(key);
        assert.ok(category, `the summary has no ${key} category`);
        assert.equal(category.outcome, "imported", `${key} ended ${category.outcome}, not imported`);
      };
      const unreadable = new Set(scan.categories
        .filter((category) => category.unreadable)
        .map((category) => category.key));
      for (const category of completed.categories) {
        if (unreadable.has(category.key)) {
          assert.ok(category.outcome === "unreadable" || category.outcome === "failed",
            `${category.key} was unreadable at the scan but ended ${category.outcome}`);
        }
      }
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
      let lastSpaces = null;
      const spaces = await wait(async () => {
        const value = await invoke(recovered, "scoped_list_spaces")
          .catch((error) => ({ error: String(error) }));
        lastSpaces = value;
        return value.spaces?.some((space) => space.spaceId === setup.spaceId) ? value : null;
      }, "the recovered Space is missing", 120_000).catch((error) => {
        throw new Error(
          `${error.message}; spaces category=` +
          `${JSON.stringify(completedByKey.get("spaces") ?? null)}; listed=${JSON.stringify(lastSpaces)}`,
        );
      });
      assert.ok(spaces.spaces.some((space) => space.spaceId === setup.spaceId));
      // REC-01: Spaces fill from members. B is an online member holding the
      // message, so the recovered device must read the channel history from it.
      const channel = await wait(async () => {
        const values = await spaceTexts(recovered, setup.spaceId, setup.channelId);
        return values.includes(setup.channelMarker) ? values : null;
      }, "the recovered channel history is missing", 120_000);
      assert.ok(channel.includes(setup.channelMarker), "the channel marker is unreadable");
      const presence = await invoke(recovered, "get_presence_settings");
      assert.equal(presence.shareStatus, false, "the recovered settings did not come back");
      assert.equal(presence.typingIndicators, false, "the recovered settings did not come back");
      // Every category whose content this check just verified must say imported.
      requireImported("friends");
      requireImported("blocks");
      requireImported("spaces");
      requireImported("dm_history");
      requireImported("settings");
      const mailbox = completedByKey.get("mailbox");
      assert.ok(mailbox, "the summary has no mailbox category");
      assert.equal(mailbox.outcome, "noted", `the mailbox ended ${mailbox.outcome}`);
      assert.equal(mailbox.note_code, "reissued_after_device_change",
        `the mailbox note is ${mailbox.note_code}`);
      // The DOM row must agree: only an imported row says Recovered.
      const categoryRows = recovered.page.locator('[data-scope="salvage"][data-part="category"]');
      await categoryRows.first().waitFor();
      await wait(async () =>
        (await recovered.page
          .locator('[data-scope="salvage"][data-part="category"][data-outcome="imported"]')
          .count()) > 0,
      "the completed import did not show an imported row", 30_000);
      const rows = await categoryRows.evaluateAll((nodes) => nodes.map((node) => ({
        outcome: node.getAttribute("data-outcome"),
        text: node.textContent ?? "",
      })));
      assert.ok(rows.some((row) => row.outcome === "imported" && /Recovered/u.test(row.text)),
        "no imported category row shows Recovered");
      for (const row of rows.filter((candidate) => candidate.outcome !== "imported")) {
        assert.doesNotMatch(row.text, /Recovered/u,
          `a ${row.outcome} row shows Recovered: ${row.text}`);
      }
      return `friend, DM, Space, block and settings imported; mailbox=${mailbox.outcome}/${mailbox.note_code}`;
    });
    // Fails if the recovered device reuses the old key or a DM reaches Bob twice.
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
    // Fails if an outcome is outside the seven codes or note_code breaks the noted pairing.
    await check("REC", "REC a category that ends with a note has a stable outcome", async () => {
      const status = await invoke(recovered, "salvage_status");
      assert.ok(Array.isArray(status.categories) && status.categories.length > 0,
        "salvage_status listed no categories");
      // The recover-outcome contract replaces the free-text note. Until that
      // lane is in the build the first probe keeps this check pending.
      if (status.categories[0].outcome === undefined) {
        return harness.expectedPending("recover-outcome",
          "SalvageCategoryDto has no outcome code yet");
      }
      const outcomes = new Set([
        "imported", "noted", "skipped", "failed", "not_found", "another_version", "unreadable",
      ]);
      const noteCodes = new Set([
        null, "account_already_restored", "database_unreadable", "file_index_unreadable",
        "file_store_missing", "reissued_after_device_change",
      ]);
      for (const category of status.categories) {
        assert.ok(Object.hasOwn(category, "outcome"),
          `${category.key} has no outcome field`);
        assert.ok(Object.hasOwn(category, "note_code"),
          `${category.key} has no note_code field`);
        assert.equal(Object.hasOwn(category, "note"), false,
          `${category.key} still carries a free-text note field`);
        assert.ok(outcomes.has(category.outcome),
          `${category.key} has outcome ${category.outcome}`);
        assert.ok(noteCodes.has(category.note_code ?? null),
          `${category.key} has note_code ${category.note_code}`);
        assert.equal(category.outcome === "noted", (category.note_code ?? null) !== null,
          `${category.key} is ${category.outcome} with note_code ${category.note_code}`);
      }
      const mailbox = status.categories.find((category) => category.key === "mailbox");
      assert.ok(mailbox, "the summary has no mailbox category");
      assert.equal(mailbox.outcome, "noted", `the mailbox ended ${mailbox.outcome}`);
      assert.equal(mailbox.note_code, "reissued_after_device_change",
        `the mailbox note is ${mailbox.note_code}`);
      return `${status.categories.length} categories follow the outcome contract; ` +
        `mailbox=${mailbox.outcome}/${mailbox.note_code}`;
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
    // Fails if Skip imports an account or removes the old folder from the list.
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
    // Fails if deleting the old folder removes the live data or accepts an outside path.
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
