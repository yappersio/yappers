import assert from "node:assert/strict";

export async function installBackupConfirmationObserver(page) {
  assert.equal(typeof page?.evaluate, "function", "observer page is required");
  await page.evaluate(() => {
    const internals = window.__TAURI_INTERNALS__;
    if (typeof internals?.invoke !== "function") {
      throw new Error("Tauri invoke bridge is unavailable");
    }
    if (window.__hubBackupConfirmationObserver !== undefined) {
      throw new Error("backup confirmation observer already installed");
    }
    const state = {
      resetCount: 1,
      started: false,
      terminal: "pending",
      sealed: false,
      submitEventCount: 0,
      invocationCount: 0,
      duplicateObserved: false,
      returnedRevision: null,
      returnedAccountState: null,
      returnedBackupPending: null,
      errorCode: null,
    };
    document.addEventListener(
      "submit",
      (event) => {
        if (
          !state.sealed &&
          event.target instanceof HTMLFormElement &&
          event.target.classList.contains("backup-flow")
        ) {
          state.submitEventCount = Math.min(2, state.submitEventCount + 1);
        }
      },
      true,
    );
    const originalInvoke = internals.invoke;
    const observedInvoke = async function (command, args, options) {
      const invokeArgs = arguments;
      if (command !== "confirm_account_backup") {
        return originalInvoke.apply(this, invokeArgs);
      }
      if (state.started) {
        if (!state.sealed) {
          state.invocationCount = 2;
          state.duplicateObserved = true;
        }
        return originalInvoke.apply(this, invokeArgs);
      }
      state.invocationCount = 1;
      state.started = true;
      try {
        const result = await originalInvoke.apply(this, invokeArgs);
        const account = result?.account;
        state.returnedRevision =
          Number.isSafeInteger(result?.revision) && result.revision >= 0
            ? result.revision
            : null;
        state.returnedAccountState = ["uninitialized", "ready", "recovery_required"].includes(
          account?.state,
        )
          ? account.state
          : null;
        state.returnedBackupPending =
          typeof account?.backupPending === "boolean" ? account.backupPending : null;
        state.terminal = "completed";
        state.sealed = true;
        return result;
      } catch (error) {
        const candidate =
          typeof error?.code === "string"
            ? error.code
            : typeof error === "string"
              ? error
              : "other";
        state.errorCode = [
          "backup_input_invalid",
          "backup_verification_failed",
          "backup_not_pending",
          "backup_resume_failed",
          "backup_response_invalid",
          "backend_unavailable",
        ].includes(candidate)
          ? candidate
          : "other";
        state.terminal = "typed_error";
        state.sealed = true;
        throw error;
      }
    };
    Object.defineProperty(observedInvoke, "length", {
      value: originalInvoke.length,
      configurable: true,
    });
    internals.invoke = observedInvoke;
    window.__hubBackupConfirmationObserver = state;
  });
}

export async function readBackupConfirmationObserver(page) {
  assert.equal(typeof page?.evaluate, "function", "observer page is required");
  const value = await page.evaluate(() => {
    const state = window.__hubBackupConfirmationObserver;
    return state === undefined ? null : { ...state };
  });
  assertObserverShape(value);
  return value;
}

export function assertObserverShape(value) {
  assert.ok(value !== null && typeof value === "object" && !Array.isArray(value));
  assert.deepEqual(Object.keys(value), [
    "resetCount",
    "started",
    "terminal",
    "sealed",
    "submitEventCount",
    "invocationCount",
    "duplicateObserved",
    "returnedRevision",
    "returnedAccountState",
    "returnedBackupPending",
    "errorCode",
  ]);
  assert.equal(value.resetCount, 1);
  assert.equal(typeof value.started, "boolean");
  assert.match(value.terminal, /^(pending|completed|typed_error)$/u);
  assert.equal(typeof value.sealed, "boolean");
  assert.ok(Number.isSafeInteger(value.submitEventCount));
  assert.ok(value.submitEventCount >= 0 && value.submitEventCount <= 2);
  assert.ok(Number.isSafeInteger(value.invocationCount));
  assert.ok(value.invocationCount >= 0 && value.invocationCount <= 2);
  assert.equal(typeof value.duplicateObserved, "boolean");
  assert.ok(
    value.returnedRevision === null ||
      (Number.isSafeInteger(value.returnedRevision) && value.returnedRevision >= 0),
  );
  assert.ok(
    value.returnedAccountState === null ||
      /^(uninitialized|ready|recovery_required)$/u.test(value.returnedAccountState),
  );
  assert.ok(value.returnedBackupPending === null || typeof value.returnedBackupPending === "boolean");
  assert.ok(
    value.errorCode === null ||
      /^(backup_input_invalid|backup_verification_failed|backup_not_pending|backup_resume_failed|backup_response_invalid|backend_unavailable|other)$/u.test(
        value.errorCode,
      ),
  );
  if (value.terminal === "pending") assert.equal(value.sealed, false);
  if (value.terminal !== "pending") assert.equal(value.sealed, true);
  if (!value.started) {
    assert.equal(value.terminal, "pending");
    assert.equal(value.invocationCount, 0);
    assert.equal(value.duplicateObserved, false);
    assert.equal(value.returnedRevision, null);
    assert.equal(value.returnedAccountState, null);
    assert.equal(value.returnedBackupPending, null);
    assert.equal(value.errorCode, null);
    return;
  }
  assert.ok(value.invocationCount === 1 || value.invocationCount === 2);
  assert.equal(value.duplicateObserved, value.invocationCount === 2);
  if (value.terminal === "pending") {
    assert.equal(value.returnedRevision, null);
    assert.equal(value.returnedAccountState, null);
    assert.equal(value.returnedBackupPending, null);
    assert.equal(value.errorCode, null);
  } else if (value.terminal === "completed") {
    assert.ok(value.returnedRevision !== null);
    assert.ok(value.returnedAccountState !== null);
    assert.ok(value.returnedBackupPending !== null);
    assert.equal(value.errorCode, null);
  } else {
    assert.equal(value.returnedRevision, null);
    assert.equal(value.returnedAccountState, null);
    assert.equal(value.returnedBackupPending, null);
    assert.ok(value.errorCode !== null);
  }
}
