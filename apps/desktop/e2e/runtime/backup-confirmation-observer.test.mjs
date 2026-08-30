import assert from "node:assert/strict";

import {
  assertObserverShape,
  installBackupConfirmationObserver,
  readBackupConfirmationObserver,
} from "./backup-confirmation-observer.mjs";

try {
  await provesTransparentCompletion();
  await provesTypedErrorRedaction();
  await provesPendingAndSingleReset();
  provesShapeRejection();
} finally {
  delete globalThis.window;
  delete globalThis.document;
  delete globalThis.HTMLFormElement;
}

process.stdout.write("Backup confirmation observer tests passed.\n");

async function provesTransparentCompletion() {
  const submit = installFakeDom();
  const calls = [];
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async function (command, args, options) {
        calls.push({ command, args, options, receiver: this });
        if (command === "confirm_account_backup") {
          return {
            revision: 9,
            account: { state: "ready", backupPending: false, accountId: "raw-account" },
          };
        }
        return "passthrough";
      },
    },
  };
  const page = fakePage();
  const originalLength = window.__TAURI_INTERNALS__.invoke.length;
  await installBackupConfirmationObserver(page);
  assert.equal(window.__TAURI_INTERNALS__.invoke.length, originalLength);
  const passthroughOptions = { headers: { test: "value" } };
  assert.equal(
    await window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {}, passthroughOptions),
    "passthrough",
  );
  const confirmOptions = { headers: { confirmation: "value" } };
  submit();
  const result = await window.__TAURI_INTERNALS__.invoke("confirm_account_backup", {
    verificationWords: ["secret-one", "secret-two", "secret-three"],
  }, confirmOptions);
  assert.equal(result.revision, 9);
  const state = await readBackupConfirmationObserver(page);
  assert.deepEqual(state, {
    resetCount: 1,
    started: true,
    terminal: "completed",
    sealed: true,
    submitEventCount: 1,
    invocationCount: 1,
    duplicateObserved: false,
    returnedRevision: 9,
    returnedAccountState: "ready",
    returnedBackupPending: false,
    errorCode: null,
  });
  const serialized = JSON.stringify(state);
  assert.doesNotMatch(serialized, /secret|raw-account/u);
  assert.equal(calls.length, 2);
  assert.equal(calls[0].receiver, window.__TAURI_INTERNALS__);
  assert.equal(calls[1].receiver, window.__TAURI_INTERNALS__);
  assert.equal(calls[0].options, passthroughOptions);
  assert.equal(calls[1].options, confirmOptions);
  await window.__TAURI_INTERNALS__.invoke("confirm_account_backup", {});
  assert.deepEqual(await readBackupConfirmationObserver(page), state);
}

async function provesTypedErrorRedaction() {
  const submit = installFakeDom();
  const failure = { code: "vault-path-and-secret-must-not-survive" };
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async () => {
        throw failure;
      },
    },
  };
  const page = fakePage();
  await installBackupConfirmationObserver(page);
  submit();
  await assert.rejects(
    window.__TAURI_INTERNALS__.invoke("confirm_account_backup", {}),
    (error) => error === failure,
  );
  const state = await readBackupConfirmationObserver(page);
  assert.equal(state.terminal, "typed_error");
  assert.equal(state.errorCode, "other");
  assert.doesNotMatch(JSON.stringify(state), /vault|path|secret/u);
}

async function provesPendingAndSingleReset() {
  const submit = installFakeDom();
  let resolve;
  const pending = new Promise((accept) => {
    resolve = accept;
  });
  globalThis.window = {
    __TAURI_INTERNALS__: { invoke: async () => pending },
  };
  const page = fakePage();
  await installBackupConfirmationObserver(page);
  submit();
  const first = window.__TAURI_INTERNALS__.invoke("confirm_account_backup", {});
  const second = window.__TAURI_INTERNALS__.invoke("confirm_account_backup", {});
  const third = window.__TAURI_INTERNALS__.invoke("confirm_account_backup", {});
  await Promise.resolve();
  const state = await readBackupConfirmationObserver(page);
  assert.equal(state.started, true);
  assert.equal(state.terminal, "pending");
  assert.equal(state.sealed, false);
  assert.equal(state.submitEventCount, 1);
  assert.equal(state.invocationCount, 2);
  assert.equal(state.duplicateObserved, true);
  await assert.rejects(installBackupConfirmationObserver(page), /already installed/u);
  resolve({ revision: 10, account: { state: "ready", backupPending: false } });
  await Promise.all([first, second, third]);
  const terminal = await readBackupConfirmationObserver(page);
  assert.equal(terminal.terminal, "completed");
  assert.equal(terminal.sealed, true);
  assert.equal(terminal.invocationCount, 2);
  assert.equal(terminal.duplicateObserved, true);
}

function provesShapeRejection() {
  const valid = {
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
  assert.doesNotThrow(() => assertObserverShape(valid));
  assert.doesNotThrow(() => assertObserverShape({ ...valid, submitEventCount: 1 }));
  assert.throws(() => assertObserverShape({ ...valid, rawAccountId: "forbidden" }));
  assert.throws(() => assertObserverShape({ ...valid, terminal: "invented" }));
  assert.throws(() => assertObserverShape({ ...valid, submitEventCount: 3 }));
  assert.throws(() =>
    assertObserverShape({
      ...valid,
      terminal: "completed",
      sealed: true,
    }),
  );
  const completed = {
    ...valid,
    started: true,
    terminal: "completed",
    sealed: true,
    invocationCount: 1,
    returnedRevision: 1,
    returnedAccountState: "ready",
    returnedBackupPending: false,
  };
  assert.doesNotThrow(() => assertObserverShape(completed));
  assert.throws(() => assertObserverShape({ ...completed, errorCode: "other" }));
  assert.throws(() =>
    assertObserverShape({
      ...valid,
      started: true,
      invocationCount: 2,
      duplicateObserved: false,
    }),
  );
}

function fakePage() {
  return { evaluate: async (operation) => operation() };
}

function installFakeDom() {
  let listener = null;
  globalThis.HTMLFormElement = class FakeForm {
    classList = { contains: (value) => value === "backup-flow" };
  };
  globalThis.document = {
    addEventListener: (name, callback, capture) => {
      assert.equal(name, "submit");
      assert.equal(capture, true);
      listener = callback;
    },
  };
  return () => {
    assert.ok(listener !== null);
    listener({ target: new HTMLFormElement() });
  };
}
