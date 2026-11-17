// 0.0.2 pairing checks (#T49 comparison words, #79 reverse pairing) against
// real clients. T49 is merged, so its checks run. #79 is still pending; each of
// its checks probes the lane's command and runs unchanged after that merge.
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { runtimeExecutable } from "./runtime/runtime-feature.mjs";
import { createCheckLog } from "./runtime/regression-checks.mjs";
import { createRegressionFixture, openProductRoute } from "./runtime/regression-fixture.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const log = createCheckLog("pairing");
await log.flush();
const harness = createRegressionFixture({
  prefix: "hub-regression-pairing-",
  executable,
  chromium,
  log,
});
const {
  wait, invoke, tryInvoke, snapshot, createAccount, fixture, friend, sendDm,
  dmTexts, pendingUnless, check,
} = harness;

const REVERSE_LANE = "trust-fix";

/** The approver's live comparison, whatever serde calls the ready-account field. */
function approval(snapshotValue) {
  return snapshotValue.account.pairingApproval ?? snapshotValue.account.pairing_approval ?? null;
}
/** The existing device's shown reverse code. */
function invitation(snapshotValue) {
  return snapshotValue.account.pairingInvitation ?? snapshotValue.account.pairing_invitation ?? null;
}
/** Both devices' four words while they compare. */
async function comparingWords(app, side, timeoutMs = 90_000) {
  return wait(async () => {
    const value = await snapshot(app);
    if (side === "joiner") {
      const pairing = value.account.pairing;
      return pairing?.state === "comparing" && Array.isArray(pairing.words) ? pairing.words : null;
    }
    const prompt = approval(value);
    return prompt && Array.isArray(prompt.words) ? prompt.words : null;
  }, `${side} did not show comparison words`, timeoutMs);
}
async function startJoinerPairing(joiner) {
  await wait(async () => {
    try {
      await invoke(joiner, "start_device_pairing");
      return true;
    } catch (error) {
      if (error.code === "pairing_in_progress") return false;
      throw error;
    }
  }, "the joiner could not start a pairing", 30_000);
}
async function startForwardPairing(owner, joiner) {
  await startJoinerPairing(joiner);
  return wait(async () => {
    const value = await snapshot(joiner);
    return value.account.state === "uninitialized" &&
      value.account.pairing?.state === "waiting" &&
      value.account.pairing?.pairing_code
      ? value.account.pairing
      : null;
  }, "the joiner did not show a forward code");
}
/**
 * Approves a forward code through the Devices page's own Pair device dialog:
 * pasting the whole code starts the same approval a person starts, and the
 * open dialog is what shows the four words in the approver's DOM.
 */
async function approvePairingFromUi(owner, code) {
  // A failed comparison leaves its dialog open; close it before using the shell.
  await owner.page.keyboard.press("Escape").catch(() => undefined);
  await owner.page.waitForTimeout(150);
  await openProductRoute(owner, "/devices");
  await owner.page.getByRole("button", { name: /^Pair device$/u }).first().click();
  const dialog = owner.page.getByRole("dialog");
  const field = dialog.locator("textarea").first();
  await field.waitFor();
  await field.fill(code);
  // A whole pasted code starts the approval on change; the explicit Pair
  // button covers a build that waits for the submit.
  const pair = dialog.getByRole("button", { name: /^Pair$/u });
  if (await pair.isVisible().catch(() => false)) await pair.click().catch(() => undefined);
}
function comparisonSession(value) {
  const prompt = approval(value);
  return prompt?.sessionId ?? prompt?.session_id ?? value.account.pairing?.session_id ?? null;
}
async function bodyText(app) {
  return app.page.locator("body").innerText();
}
async function showsWords(app, words) {
  const text = await bodyText(app);
  return words.every((word) => text.includes(word));
}
async function showReverseCode(owner) {
  await invoke(owner, "show_pairing_code");
  return wait(async () => {
    const value = await snapshot(owner);
    const shown = invitation(value);
    return shown?.state === "shown" && (shown.pairing_code ?? shown.pairingCode)
      ? shown
      : null;
  }, "the existing device did not show a reverse code");
}
async function startReversePairing(owner, joiner) {
  const shown = await showReverseCode(owner);
  const code = harness.secret(shown.pairing_code ?? shown.pairingCode);
  await invoke(joiner, "start_device_pairing_from_code", { pairingCode: code });
  return { shown, code };
}

// Fails if the two sides derive different comparison words from one transcript.
await check("T49", "T49 both devices show the same words", async () => {
  const f = await fixture(["a", "b"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  await createAccount(A1, "Alice");
  const devicesBefore = (await snapshot(A1)).account.devices.items.length;
  const pairing = await startForwardPairing(A1, A2);
  await approvePairingFromUi(A1, pairing.pairing_code);
  const [approverWords, joinerWords] = await Promise.all([
    comparingWords(A1, "approver"),
    comparingWords(A2, "joiner"),
  ]);
  assert.equal(approverWords.length, 4, "the approver did not show four words");
  assert.deepEqual(joinerWords, approverWords, "the two devices show different words");
  assert.ok(wordsArePresent(approverWords), "the words are empty");
  assert.equal((await snapshot(A1)).account.devices.items.length, devicesBefore,
    "a device was added before anyone confirmed");
  assert.equal(await showsWords(A1, approverWords), true, "the words are not in the approver DOM");
  assert.equal(await showsWords(A2, joinerWords), true, "the words are not in the joiner DOM");
  // Finish the comparison so the in-flight approval settles before cleanup.
  await invoke(A1, "answer_pairing_words", {
    sessionId: comparisonSession(await snapshot(A1)),
    matches: true,
  });
  await invoke(A2, "answer_pairing_words", {
    sessionId: (await snapshot(A2)).account.pairing.session_id,
    matches: true,
  });
  await wait(async () => (await snapshot(A2)).account.state === "ready",
    "the joiner did not become ready after the first comparison", 120_000);
  return `words=${approverWords.join(" ")}; devices unchanged`;
});

function wordsArePresent(words) {
  return words.every((word) => typeof word === "string" && word.trim().length > 0);
}

// Fails if matches:false still completes pairing or leaves account data on the joiner.
await check("T49", "T49 a word mismatch is refused", async () => {
  const f = await fixture(["a", "b"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  await createAccount(A1, "Alice");
  const devicesBefore = (await snapshot(A1)).account.devices.items.length;

  const pairing = await startForwardPairing(A1, A2);
  await approvePairingFromUi(A1, pairing.pairing_code);
  const [approverWords, joinerWords] = await Promise.all([
    comparingWords(A1, "approver"),
    comparingWords(A2, "joiner"),
  ]);
  assert.deepEqual(joinerWords, approverWords);
  await invoke(A1, "answer_pairing_words", {
    sessionId: comparisonSession(await snapshot(A1)),
    matches: false,
  });
  const failed = await wait(async () => {
    const value = await snapshot(A2);
    return value.account.pairing?.state === "failed" ? value.account.pairing : null;
  }, "the joiner did not end in the refused state");
  assert.match(String(failed.reason ?? failed.errorCode ?? ""),
    /words_mismatch|words_rejected|mismatch|rejected/i,
    `unexpected joiner failure ${JSON.stringify(failed)}`);
  assert.equal((await snapshot(A2)).account.state, "uninitialized",
    "a refused joiner holds account data");
  assert.match(await bodyText(A2), /Pairing stopped|Start again|Try again/i,
    "the refused joiner has no way to start again");
  assert.equal((await snapshot(A1)).account.devices.items.length, devicesBefore,
    "a mismatch added a device on the approver");

  await startJoinerPairing(A2);
  await wait(async () => (await snapshot(A2)).account.pairing?.state === "waiting",
    "the joiner could not start again");
  await invoke(A2, "cancel_device_pairing", {
    sessionId: (await snapshot(A2)).account.pairing.session_id,
  });

  const secondPairing = await startForwardPairing(A1, A2);
  await approvePairingFromUi(A1, secondPairing.pairing_code);
  const [secondApproverWords, secondJoinerWords] = await Promise.all([
    comparingWords(A1, "approver"),
    comparingWords(A2, "joiner"),
  ]);
  assert.deepEqual(secondJoinerWords, secondApproverWords);
  await invoke(A2, "answer_pairing_words", {
    sessionId: (await snapshot(A2)).account.pairing.session_id,
    matches: false,
  });
  const refusedOnJoiner = await wait(async () => {
    const value = await snapshot(A2);
    return value.account.pairing?.state === "failed" ? value.account.pairing : null;
  }, "the joiner did not refuse its own mismatch");
  assert.match(String(refusedOnJoiner.reason ?? refusedOnJoiner.errorCode ?? ""),
    /words_mismatch|words_rejected|mismatch|rejected/i,
    `unexpected joiner failure ${JSON.stringify(refusedOnJoiner)}`);
  assert.equal((await snapshot(A2)).account.state, "uninitialized",
    "the joiner holds account data after its own refusal");
  assert.equal((await snapshot(A1)).account.devices.items.length, devicesBefore,
    "a refusal on the joiner added a device on the approver");
  return `approver refusal=${failed.reason}; joiner refusal=${refusedOnJoiner.reason}`;
});

// Fails if matching words stop delivering the account or its pre-pairing DM history.
await check("T49", "T49 matching words complete the pairing", async () => {
  const f = await fixture(["a", "b", "c"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const B = await f.start("c");
  await createAccount(A1, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A1, B);
  await sendDm(A1, bob.account.accountId, "before pairing marker");
  await wait(async () => (await dmTexts(B, (await snapshot(A1)).account.accountId))
    .includes("before pairing marker"), "the pre-pairing DM did not arrive");
  const pairing = await startForwardPairing(A1, A2);
  await approvePairingFromUi(A1, pairing.pairing_code);
  const [approverWords, joinerWords] = await Promise.all([
    comparingWords(A1, "approver"),
    comparingWords(A2, "joiner"),
  ]);
  assert.deepEqual(joinerWords, approverWords);
  await invoke(A1, "answer_pairing_words", {
    sessionId: comparisonSession(await snapshot(A1)),
    matches: true,
  });
  await invoke(A2, "answer_pairing_words", {
    sessionId: (await snapshot(A2)).account.pairing.session_id,
    matches: true,
  });
  const ready = await wait(async () => {
    const value = await snapshot(A2);
    return value.account.state === "ready" ? value.account : null;
  }, "the joiner did not receive the account", 180_000);
  assert.equal(ready.accountId, (await snapshot(A1)).account.accountId,
    "the joiner received another account");
  const texts = await wait(async () => {
    const values = await dmTexts(A2, bob.account.accountId);
    return values.includes("before pairing marker") ? values : null;
  }, "the DM sent before pairing is missing on the new device", 120_000);
  return `joined ${ready.accountId.slice(0, 6)}; dm=${texts.length}`;
});

// Fails if a second account can claim a code the first approver already owns.
await check("T49/DEV-03", "T49/DEV-03 an unrelated approver is refused", async () => {
  const f = await fixture(["a", "b", "c"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const B = await f.start("c");
  await createAccount(A1, "Alice");
  const bob = await createAccount(B, "Bob");
  const bDevicesBefore = (await snapshot(B)).account.devices.items.length;
  const { pairing_code: code } = await startForwardPairing(A1, A2);
  assert.ok(code, "the joiner never showed a code");
  await approvePairingFromUi(A1, code);
  const [approverWords, joinerWords] = await Promise.all([
    comparingWords(A1, "approver"),
    comparingWords(A2, "joiner"),
  ]);
  assert.deepEqual(joinerWords, approverWords);
  const unrelated = await tryInvoke(B, "approve_pairing", { pairingCode: code });
  assert.equal(unrelated.ok, false, "an unrelated account approved the code");
  assert.match(String(unrelated.code ?? unrelated.message), /pairing_not_active|used|terminal|replay/i,
    `unexpected unrelated-approver refusal ${unrelated.code ?? unrelated.message}`);
  assert.equal((await snapshot(B)).account.devices.items.length, bDevicesBefore,
    "the unrelated account gained a device");
  const pairing = await snapshot(A2);
  const shownApprover = pairing.account.pairing?.approver_account_id ?? "";
  assert.equal(shownApprover, (await snapshot(A1)).account.accountId,
    "the joiner's comparison moved to the unrelated account");
  await invoke(A1, "answer_pairing_words", {
    sessionId: comparisonSession(await snapshot(A1)),
    matches: true,
  });
  await invoke(A2, "answer_pairing_words", {
    sessionId: pairing.account.pairing.session_id,
    matches: true,
  });
  await wait(async () => (await snapshot(A2)).account.state === "ready",
    "the joiner did not finish with the first approver", 180_000);
  assert.equal((await snapshot(B)).account.devices.items.length, bDevicesBefore,
    "the unrelated account gained a device after the pairing finished");
  return `refused=${unrelated.code ?? "refused"}; joined Alice once`;
});

// Fails if a shown reverse code cannot reach matching words and deliver the account.
await check("#79", "#79 the existing device shows the code and the new device joins", async () => {
  const f = await fixture(["a", "b"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  // Probe is refused at arguments: cancel_pairing_code needs the session id, so {} cannot touch a live code.
  await pendingUnless(A1, "cancel_pairing_code", "#79", "the existing device shows the code and the new device joins", REVERSE_LANE);
  await createAccount(A1, "Alice");
  const { code } = await startReversePairing(A1, A2);
  const [approverWords, joinerWords] = await Promise.all([
    comparingWords(A1, "approver"),
    comparingWords(A2, "joiner"),
  ]);
  assert.deepEqual(joinerWords, approverWords, "reverse pairing shows different words");
  assert.equal(await showsWords(A1, approverWords), true, "the words are not in the approver DOM");
  assert.equal(await showsWords(A2, joinerWords), true, "the words are not in the joiner DOM");
  await invoke(A1, "answer_pairing_words", {
    sessionId: comparisonSession(await snapshot(A1)),
    matches: true,
  });
  await invoke(A2, "answer_pairing_words", {
    sessionId: (await snapshot(A2)).account.pairing.session_id,
    matches: true,
  });
  const ready = await wait(async () => {
    const value = await snapshot(A2);
    return value.account.state === "ready" ? value.account : null;
  }, "the reverse joiner did not receive the account", 180_000);
  assert.equal(ready.accountId, (await snapshot(A1)).account.accountId,
    "the reverse joiner received another account");
  return "reverse code shown; words matched; account delivered";
});

// Fails if a reverse-mode mismatch still adds a device or gives the joiner the account.
await check("#79", "#79 a mismatch in reverse mode adds nothing", async () => {
  const f = await fixture(["a", "b"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  // Probe is refused at arguments: cancel_pairing_code needs the session id, so {} cannot touch a live code.
  await pendingUnless(A1, "cancel_pairing_code", "#79", "a mismatch in reverse mode adds nothing", REVERSE_LANE);
  await createAccount(A1, "Alice");
  const devicesBefore = (await snapshot(A1)).account.devices.items.length;
  await startReversePairing(A1, A2);
  await Promise.all([comparingWords(A1, "approver"), comparingWords(A2, "joiner")]);
  await invoke(A1, "answer_pairing_words", {
    sessionId: comparisonSession(await snapshot(A1)),
    matches: false,
  });
  const failed = await wait(async () => {
    const value = await snapshot(A2);
    return value.account.pairing?.state === "failed" ? value.account.pairing : null;
  }, "the reverse joiner did not refuse the mismatch");
  assert.match(String(failed.reason ?? failed.errorCode ?? ""), /mismatch|rejected/i,
    `unexpected reverse failure ${JSON.stringify(failed)}`);
  assert.equal((await snapshot(A2)).account.state, "uninitialized",
    "the reverse joiner holds account data after a mismatch");
  assert.equal((await snapshot(A1)).account.devices.items.length, devicesBefore,
    "a reverse mismatch added a device");
  return `state=${failed.reason ?? "failed"}; nothing added`;
});

// Fails if a second scanner is accepted or the first joiner is not told pairing stopped.
await check("#79", "#79 a second scanner stops the session", async () => {
  const f = await fixture(["a", "b", "c"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const X = await f.start("c");
  // Probe is refused at arguments: cancel_pairing_code needs the session id, so {} cannot touch a live code.
  await pendingUnless(A1, "cancel_pairing_code", "#79", "a second scanner stops the session", REVERSE_LANE);
  await createAccount(A1, "Alice");
  const devicesBefore = (await snapshot(A1)).account.devices.items.length;
  const { code } = await startReversePairing(A1, A2);
  await Promise.all([comparingWords(A1, "approver"), comparingWords(A2, "joiner")]);
  await tryInvoke(X, "start_device_pairing_from_code", { pairingCode: code });
  const ended = await wait(async () => {
    const value = await snapshot(A1);
    const shown = invitation(value);
    return shown?.state === "failed" ? shown : null;
  }, "the existing device did not report the second scanner");
  assert.match(String(ended.error_code ?? ended.errorCode ?? ""), /pairing_second_scanner|second_scanner/i,
    `unexpected invitation failure ${JSON.stringify(ended)}`);
  const joiner = await wait(async () => {
    const value = await snapshot(A2);
    return value.account.pairing?.state === "failed" ? value.account.pairing : null;
  }, "the first joiner did not learn that pairing stopped");
  assert.match(String(joiner.reason ?? joiner.errorCode ?? ""), /invitation_ended|ended|rejected|second/i,
    `unexpected first-joiner failure ${JSON.stringify(joiner)}`);
  assert.equal((await snapshot(A1)).account.devices.items.length, devicesBefore,
    "the second scanner added a device");
  assert.equal((await snapshot(A2)).account.state, "uninitialized",
    "the first joiner gained an account");
  assert.match(await bodyText(A2), /Pairing stopped|Try again|Start again/i,
    "the first joiner has no way to start again");
  return `approver=${ended.error_code ?? ended.errorCode}; joiner=${joiner.reason}`;
});

// Fails if a cancelled code still starts a pairing or installs an account.
await check("#79", "#79 a cancelled code no longer works", async () => {
  const f = await fixture(["a", "b"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  // Probe is refused at arguments: cancel_pairing_code needs the session id, so {} cannot touch a live code.
  await pendingUnless(A1, "cancel_pairing_code", "#79", "a cancelled code no longer works", REVERSE_LANE);
  await createAccount(A1, "Alice");
  const shown = await showReverseCode(A1);
  await invoke(A1, "cancel_pairing_code", {
    sessionId: shown.session_id ?? shown.sessionId,
  });
  const refused = await tryInvoke(A2, "start_device_pairing_from_code", {
    pairingCode: shown.pairing_code ?? shown.pairingCode,
  });
  if (refused.ok) {
    const failed = await wait(async () => {
      const value = await snapshot(A2);
      return value.account.pairing?.state === "failed" ? value.account.pairing : null;
    }, "a cancelled code was not refused");
    assert.match(String(failed.reason ?? failed.errorCode ?? ""), /invitation_ended|ended/i,
      `unexpected cancelled-code failure ${JSON.stringify(failed)}`);
  } else {
    assert.match(String(refused.code ?? refused.message), /pairing_invitation_ended|ended/i,
      `unexpected cancelled-code refusal ${refused.code ?? refused.message}`);
  }
  assert.equal((await snapshot(A2)).account.state, "uninitialized",
    "a cancelled code installed an account");
  return "cancelled code refused";
});

// Fails if a code that finished one pairing can pair a second device.
await check("#79", "#79 a code is single use", async () => {
  const f = await fixture(["a", "b", "c"]);
  const A1 = await f.start("a");
  const A2 = await f.start("b");
  const X = await f.start("c");
  // Probe is refused at arguments: cancel_pairing_code needs the session id, so {} cannot touch a live code.
  await pendingUnless(A1, "cancel_pairing_code", "#79", "a code is single use", REVERSE_LANE);
  await createAccount(A1, "Alice");
  const { code } = await startReversePairing(A1, A2);
  await Promise.all([comparingWords(A1, "approver"), comparingWords(A2, "joiner")]);
  await invoke(A1, "answer_pairing_words", {
    sessionId: comparisonSession(await snapshot(A1)),
    matches: true,
  });
  await invoke(A2, "answer_pairing_words", {
    sessionId: (await snapshot(A2)).account.pairing.session_id,
    matches: true,
  });
  await wait(async () => (await snapshot(A2)).account.state === "ready",
    "the first reverse pairing did not finish", 180_000);
  const reused = await tryInvoke(X, "start_device_pairing_from_code", { pairingCode: code });
  if (reused.ok) {
    const failed = await wait(async () => {
      const value = await snapshot(X);
      return value.account.pairing?.state === "failed" ? value.account.pairing : null;
    }, "a used code was not refused");
    assert.match(String(failed.reason ?? failed.errorCode ?? ""), /invitation_ended|ended|used/i,
      `unexpected used-code failure ${JSON.stringify(failed)}`);
  } else {
    assert.match(String(reused.code ?? reused.message), /pairing_invitation_ended|ended|used/i,
      `unexpected used-code refusal ${reused.code ?? reused.message}`);
  }
  assert.equal((await snapshot(X)).account.state, "uninitialized",
    "a used code installed an account");
  return "used code refused";
});

const summary = await log.finish();
console.log(`Pairing regression checks: ${summary.checks.length} recorded in ${summary.file}`);
process.exitCode = harness.exitCode;
