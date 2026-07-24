import assert from "node:assert/strict";
import path from "node:path";

import { installTauriMock, mockState } from "./product-shell-mock.mjs";

export async function navigateProductRouter(page, to, options) {
  await page.evaluate(
    async ({ destination, navigationOptions }) => {
      const { productRouter } = await import("/src/app/router/router.tsx");
      await productRouter.navigate(destination, navigationOptions);
    },
    { destination: to, navigationOptions: options },
  );
}

export async function productRouterState(page) {
  return page.evaluate(async () => {
    const { productRouter } = await import("/src/app/router/router.tsx");
    return {
      pathname: productRouter.state.location.pathname,
      accountId: productRouter.state.location.state?.accountId ?? null,
    };
  });
}

export async function captureRouteGateEvidence({ browser, url, artifacts }) {
  await captureOnboardingGate(browser, url, artifacts);
  await exerciseSecretSafeCreate(browser, url, artifacts);
  await exerciseSecretSafeImport(browser, url, artifacts);
  await captureBackupGate(browser, url, artifacts);
  await captureRecoveryGate(browser, url, artifacts);
  await capturePairingStages(browser, url, artifacts);
  await assertOnboardingRevisionRace(browser, url);
}

async function exerciseSecretSafeImport(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account = { state: "uninitialized", pairing: null };
  state.snapshot.backend.network.state = "waiting_for_account";
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  const consoleMessages = [];
  page.on("console", (message) => consoleMessages.push(message.text()));
  await page.goto(url);
  await page.getByRole("button", { name: "Import with seed" }).click();
  const seedInput = page.getByLabel("Seed words", { exact: true });
  await seedInput.fill("restore-abandon");
  await page.getByRole("button", { name: "Back" }).click();
  await page.getByRole("button", { name: "Import with seed" }).click();
  assert.equal(await seedInput.inputValue(), "");

  const elevenWords = Array.from(
    { length: 11 },
    (_, index) => `restore-${String(index + 1).padStart(2, "0")}`,
  ).join(" ");
  const twelveWords = `${elevenWords} restore-12`;
  await seedInput.fill(elevenWords);
  await page
    .getByText("Enter exactly 12 or 24 English BIP39 words.", {
      exact: true,
    })
    .waitFor();
  assert.equal(
    await page.getByRole("button", { name: "Import", exact: true }).isDisabled(),
    true,
  );
  await page.screenshot({
    path: path.join(artifacts, "onboarding-import-invalid-length.png"),
  });

  await seedInput.fill(twelveWords);
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext("import_account", "invalid_seed_phrase"),
  );
  await page.getByRole("button", { name: "Import", exact: true }).click();
  await page.getByText("Seed words are invalid.", { exact: true }).waitFor();
  assert.equal(await seedInput.inputValue(), twelveWords);

  await page.getByRole("button", { name: "Import", exact: true }).click();
  await page.getByRole("heading", { name: "Friends", exact: true }).waitFor();
  await page.getByText("Imported identity", { exact: true }).waitFor();
  const secretLeak = await page.evaluate(() => ({
    body: document.body.textContent?.includes("restore-") ?? false,
    localStorage: Object.values(localStorage).some((value) =>
      value.includes("restore-"),
    ),
    sessionStorage: Object.values(sessionStorage).some((value) =>
      value.includes("restore-"),
    ),
  }));
  assert.deepEqual(secretLeak, {
    body: false,
    localStorage: false,
    sessionStorage: false,
  });
  assert.equal(
    consoleMessages.some((message) => message.includes("restore-")),
    false,
    "import words entered the console",
  );
  await page.screenshot({
    path: path.join(artifacts, "onboarding-import-secret-cleared.png"),
  });
  await context.close();
}

async function exerciseSecretSafeCreate(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account = { state: "uninitialized", pairing: null };
  state.snapshot.backend.network.state = "waiting_for_account";
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  const consoleMessages = [];
  page.on("console", (message) => consoleMessages.push(message.text()));
  await page.goto(url);
  await page.getByRole("button", { name: "Create new account" }).click();
  await page
    .getByRole("heading", { name: "Back up your seed words" })
    .waitFor();
  await page.getByRole("button", { name: "I backed them up" }).click();

  const word2 = page.getByLabel("Word 2");
  const word6 = page.getByLabel("Word 6");
  const word10 = page.getByLabel("Word 10");
  await word2.fill("wrong");
  await word6.fill("sample-06");
  await word10.fill("sample-10");
  await page.getByRole("button", { name: "Verify and continue" }).click();
  await page
    .getByText("The requested words did not match.", { exact: true })
    .waitFor();
  assert.equal(await word6.inputValue(), "sample-06");
  assert.equal(await word10.inputValue(), "sample-10");

  await word2.fill("sample-02");
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext(
      "confirm_account_backup",
      "backup_verification_failed",
    ),
  );
  await page.getByRole("button", { name: "Verify and continue" }).click();
  await page
    .getByText("The requested words did not match.", { exact: true })
    .waitFor();
  assert.equal(await word2.inputValue(), "sample-02");
  assert.equal(await word6.inputValue(), "sample-06");
  assert.equal(await word10.inputValue(), "sample-10");

  await page.getByRole("button", { name: "Verify and continue" }).click();
  await page.getByRole("heading", { name: "Friends", exact: true }).waitFor();

  const secretLeak = await page.evaluate(() => ({
    body: document.body.textContent?.includes("sample-") ?? false,
    localStorage: Object.values(localStorage).some((value) =>
      value.includes("sample-"),
    ),
    sessionStorage: Object.values(sessionStorage).some((value) =>
      value.includes("sample-"),
    ),
  }));
  assert.deepEqual(secretLeak, {
    body: false,
    localStorage: false,
    sessionStorage: false,
  });
  assert.equal(
    consoleMessages.some((message) => message.includes("sample-")),
    false,
    "backup words entered the console",
  );
  await page.screenshot({
    path: path.join(artifacts, "onboarding-create-secret-cleared.png"),
  });
  await context.close();
}

async function captureOnboardingGate(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account = { state: "uninitialized", pairing: null };
  state.snapshot.backend.network.state = "waiting_for_account";
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Your Hub account" }).waitFor();
  await assertGateCannotNavigate(page, "Your Hub account");
  await page.screenshot({
    path: path.join(artifacts, "shell-onboarding-desktop.png"),
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.screenshot({
    path: path.join(artifacts, "shell-onboarding-compact.png"),
    fullPage: true,
  });
  await context.close();
}

async function captureBackupGate(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account.backupPending = true;
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page
    .getByRole("heading", { name: "Back up your seed words" })
    .waitFor();
  await assertGateCannotNavigate(page, "Back up your seed words");
  await page.screenshot({
    path: path.join(artifacts, "shell-backup-desktop.png"),
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.screenshot({
    path: path.join(artifacts, "shell-backup-compact.png"),
    fullPage: true,
  });
  await context.close();
}

async function captureRecoveryGate(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account = {
    state: "recovery_required",
    accountId: state.snapshot.account.accountId,
    deviceId: state.snapshot.account.deviceId,
    deviceGeneration: state.snapshot.account.deviceGeneration,
    backupPending: false,
  };
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page
    .getByRole("heading", { name: "Account recovery required" })
    .waitFor();
  await assertGateCannotNavigate(page, "Account recovery required");
  await page.screenshot({
    path: path.join(artifacts, "shell-recovery-desktop.png"),
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.screenshot({
    path: path.join(artifacts, "shell-recovery-compact.png"),
    fullPage: true,
  });
  await context.close();
}

async function capturePairingStages(browser, url, artifacts) {
  const cases = [
    {
      name: "waiting",
      pairing: {
        state: "waiting",
        pairing_code: "mock-pairing-code",
        expires_at_ms: Date.now() + 300_000,
      },
      heading: "Pair this device",
    },
    {
      name: "catching-up",
      pairing: { state: "catching_up" },
      heading: "Syncing account",
    },
    {
      name: "installing",
      pairing: { state: "installing" },
      heading: "Preparing device",
    },
    {
      name: "cancelling",
      pairing: { state: "cancelling" },
      heading: "Cancelling pairing",
    },
    {
      name: "recovery",
      pairing: {
        state: "recovery",
        history_unavailable: true,
        reason: "source_unavailable",
      },
      heading: "Resume sync",
    },
    {
      name: "failed",
      pairing: { state: "failed", reason: "interrupted" },
      heading: "Pairing was interrupted",
    },
  ];

  for (const pairingCase of cases) {
    const state = mockState();
    state.snapshot.account = {
      state: "uninitialized",
      pairing: pairingCase.pairing,
    };
    state.snapshot.backend.network.state = "waiting_for_account";
    const context = await browser.newContext({
      viewport: { width: 1280, height: 800 },
    });
    await context.addInitScript(installTauriMock, state);
    const page = await context.newPage();
    await page.goto(url);
    await page
      .getByRole("heading", { name: pairingCase.heading })
      .waitFor();
    assert.equal(
      await page.getByRole("button", { name: "Create new account" }).count(),
      0,
      `${pairingCase.name} exposed unavailable account choices`,
    );
    await page.screenshot({
      path: path.join(
        artifacts,
        `onboarding-pairing-${pairingCase.name}-desktop.png`,
      ),
    });
    await page.setViewportSize({ width: 560, height: 700 });
    await page.screenshot({
      path: path.join(
        artifacts,
        `onboarding-pairing-${pairingCase.name}-compact.png`,
      ),
      fullPage: true,
    });
    await context.close();
  }
}

async function assertOnboardingRevisionRace(browser, url) {
  const state = mockState();
  const readySnapshot = structuredClone(state.snapshot);
  state.snapshot.account = { state: "uninitialized", pairing: null };
  state.snapshot.backend.network.state = "waiting_for_account";
  const staleSnapshot = structuredClone(state.snapshot);
  staleSnapshot.revision = readySnapshot.revision + 1;
  readySnapshot.revision = staleSnapshot.revision + 1;

  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Your Hub account" }).waitFor();

  const result = await page.evaluate(
    async ({ newer, stale }) => {
      const { canonicalStore } = await import(
        "/src/state/canonical/canonicalStore.ts"
      );
      return {
        newerAccepted: canonicalStore.getState().acceptSnapshot(newer),
        staleAccepted: canonicalStore.getState().acceptSnapshot(stale),
      };
    },
    { newer: readySnapshot, stale: staleSnapshot },
  );
  assert.deepEqual(result, {
    newerAccepted: true,
    staleAccepted: false,
  });
  await page.getByRole("heading", { name: "Friends", exact: true }).waitFor();
  assert.equal(
    await page.getByRole("heading", { name: "Your Hub account" }).count(),
    0,
    "stale onboarding snapshot moved ready stage backward",
  );
  await context.close();
}

async function assertGateCannotNavigate(page, heading) {
  await navigateProductRouter(page, "/devices", {
    state: { accountId: "bypass-attempt" },
  });
  await page.getByRole("heading", { name: heading }).waitFor();
  assert.equal(
    await page.getByRole("heading", { name: "Devices", exact: true }).count(),
    0,
    `${heading} gate was bypassed by product router navigation`,
  );
}
