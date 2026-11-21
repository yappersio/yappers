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
  await exerciseOptionalProfile(browser, url, artifacts);
  await exerciseSecretSafeImport(browser, url, artifacts);
  await captureHandoffEvidence(browser, url, artifacts, {
    label: "normal",
    reducedMotion: "no-preference",
    disableMedia: false,
  });
  await captureHandoffEvidence(browser, url, artifacts, {
    label: "reduced-motion",
    reducedMotion: "reduce",
    disableMedia: false,
  });
  await captureHandoffEvidence(browser, url, artifacts, {
    label: "media-failure",
    reducedMotion: "no-preference",
    disableMedia: true,
  });
  await captureBackupGate(browser, url, artifacts);
  await captureRecoveryGate(browser, url, artifacts);
  await capturePairingStages(browser, url, artifacts);
  await assertOnboardingRevisionRace(browser, url);
}

async function captureHandoffEvidence(
  browser,
  url,
  artifacts,
  { label, reducedMotion, disableMedia },
) {
  const initialState = mockState();
  const readySnapshot = structuredClone(initialState.snapshot);
  initialState.snapshot.account = { state: "uninitialized", pairing: null };
  initialState.snapshot.backend.network.state = "waiting_for_account";
  readySnapshot.revision = initialState.snapshot.revision + 1;
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
    reducedMotion,
  });
  if (disableMedia) {
    await context.addInitScript(() => {
      Object.defineProperty(HTMLMediaElement.prototype, "play", {
        configurable: true,
        value: () => Promise.reject(new Error("media disabled by test")),
      });
      Object.defineProperty(HTMLCanvasElement.prototype, "getContext", {
        configurable: true,
        value: () => null,
      });
    });
  }
  await context.addInitScript(installTauriMock, initialState);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Your Yappers account" }).waitFor();
  await page.evaluate(
    (snapshot) =>
      import("/src/state/canonical/canonicalStore.ts").then(
        ({ canonicalStore }) =>
          canonicalStore.getState().acceptSnapshot(snapshot),
      ),
    readySnapshot,
  );
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();

  const handoff = page.locator("[data-onboarding-shell-handoff]");
  await handoff.waitFor();
  assert.equal(
    await handoff.getAttribute("data-handoff-motion"),
    reducedMotion === "reduce" ? "static" : "bounded",
    `${label} handoff used the wrong motion mode`,
  );
  assert.equal(
    await handoff.getAttribute("data-handoff-media"),
    "static",
    `${label} handoff depended on media`,
  );
  assert.equal(
    await handoff.evaluate((element) => element === document.activeElement),
    true,
    `${label} handoff did not focus the product landmark`,
  );
  assert.equal(
    await page.getByRole("heading", { name: "Your Yappers account" }).count(),
    0,
    `${label} handoff retained the onboarding surface`,
  );
  assert.equal(
    await page
      .locator("video, canvas")
      .count(),
    0,
    `${label} handoff retained media or GPU surfaces`,
  );
  await page.waitForTimeout(300);
  assert.equal(
    await handoff.evaluate((element) => getComputedStyle(element).opacity),
    "1",
    `${label} handoff did not settle visibly`,
  );
  await page.screenshot({
    path: path.join(artifacts, `onboarding-handoff-${label}.png`),
  });
  await context.close();
}

async function exerciseSecretSafeImport(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account = { state: "uninitialized", pairing: null };
  state.snapshot.backend.network.state = "waiting_for_account";
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  const consoleMessages = [];
  page.on("console", (message) => consoleMessages.push(message.text()));
  await page.goto(url);
  await page.getByRole("button", { name: "Import with seed" }).click();
  const seedInput = page.getByLabel("Word 1", { exact: true });
  await seedInput.fill("restoreabandon");
  await page.getByRole("button", { name: "Back" }).click();
  await page.getByRole("button", { name: "Import with seed" }).click();
  assert.equal(await seedInput.inputValue(), "");
  await seedInput.fill("restorea");
  await seedInput.press("Enter");
  assert.equal(
    await page.getByLabel("Word 2", { exact: true }).evaluate(
      (input) => input === document.activeElement,
    ),
    true,
    "SeedComposer Enter navigation did not advance to the next word",
  );

  const elevenWords = Array.from(
    { length: 11 },
    (_, index) => `restore${String.fromCharCode(97 + index)}`,
  ).join(" ");
  const twelveWords = `${elevenWords} restorel`;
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
  await page.getByRole("button", { name: "Clear all", exact: true }).click();
  assert.equal(
    await page.locator(".seed-composer input").evaluateAll((inputs) =>
      inputs.some((input) => input.value !== ""),
    ),
    false,
    "SeedComposer clear-all retained a word",
  );

  await seedInput.fill(twelveWords);
  assert.equal(
    await page.locator(".seed-composer input").evaluateAll((inputs) =>
      inputs.map((input) => input.value).filter(Boolean).join(" "),
    ),
    twelveWords,
    "full phrase paste was not split into indexed word cells",
  );
  assert.equal(await seedInput.getAttribute("type"), "password");
  await page
    .getByRole("button", { name: "Show seed words", exact: true })
    .click();
  assert.equal(await seedInput.getAttribute("type"), "text");
  await page
    .getByRole("button", { name: "Hide seed words", exact: true })
    .click();
  assert.equal(await seedInput.getAttribute("type"), "password");
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext("import_account", "invalid_seed_phrase"),
  );
  await page.getByRole("button", { name: "Import", exact: true }).click();
  await page.getByText("Seed words are invalid.", { exact: true }).waitFor();
  assert.equal(
    await page.locator(".seed-composer input").evaluateAll((inputs) =>
      inputs.map((input) => input.value).filter(Boolean).join(" "),
    ),
    twelveWords,
  );

  await page.getByRole("button", { name: "Import", exact: true }).click();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page
    .getByRole("heading", { name: "Imported identity", exact: true })
    .waitFor();
  const secretLeak = await page.evaluate(() => ({
    body: document.body.textContent?.includes("restorea") ?? false,
    localStorage: Object.values(localStorage).some((value) =>
      value.includes("restorea"),
    ),
    sessionStorage: Object.values(sessionStorage).some((value) =>
      value.includes("restorea"),
    ),
  }));
  assert.deepEqual(secretLeak, {
    body: false,
    localStorage: false,
    sessionStorage: false,
  });
  assert.equal(
    consoleMessages.some((message) => message.includes("restorea")),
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
    locale: "en-US",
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
  await page
    .getByRole("heading", { name: "Set up your profile" })
    .waitFor();
  assert.equal(
    (await page.locator("body").innerText()).includes("sample-"),
    false,
    "confirmed backup words remained during the profile step",
  );
  // The display name is required: onboarding never ends without one.
  await page.getByLabel("Display name", { exact: true }).fill("Shell Routing");
  await page.getByRole("button", { name: "Save profile", exact: true }).click();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();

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

async function exerciseOptionalProfile(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account = { state: "uninitialized", pairing: null };
  state.snapshot.backend.network.state = "waiting_for_account";
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("button", { name: "Create new account" }).click();
  await page.getByRole("button", { name: "I backed them up" }).click();
  await page.getByLabel("Word 2").fill("sample-02");
  await page.getByLabel("Word 6").fill("sample-06");
  await page.getByLabel("Word 10").fill("sample-10");
  await page.getByRole("button", { name: "Verify and continue" }).click();
  await page
    .getByRole("heading", { name: "Set up your profile" })
    .waitFor();

  const displayName = page.getByLabel("Display name");
  assert.equal(
    await displayName.evaluate((element) => element === document.activeElement),
    true,
    "the profile step did not receive deterministic field focus",
  );
  const profileGeometry = await page.evaluate(() => {
    const glass = document.querySelector(".identity-glass");
    const input = document.querySelector(
      ".profile-setup input",
    );
    if (!(glass instanceof HTMLElement) || !(input instanceof HTMLElement)) {
      return null;
    }
    const glassRect = glass.getBoundingClientRect();
    const inputRect = input.getBoundingClientRect();
    return {
      role: glass.dataset.identityRole,
      leftInset: inputRect.left - glassRect.left,
      rightInset: glassRect.right - inputRect.right,
    };
  });
  assert.ok(profileGeometry, "profile geometry was unavailable");
  assert.equal(profileGeometry.role, "profile");
  assert.ok(
    Math.abs(profileGeometry.leftInset - profileGeometry.rightInset) <= 2,
    `profile field padding is asymmetric: ${JSON.stringify(profileGeometry)}`,
  );
  await page.screenshot({
    path: path.join(artifacts, "onboarding-profile-desktop.png"),
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.screenshot({
    path: path.join(artifacts, "onboarding-profile-compact.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1280, height: 800 });

  await displayName.evaluate((element) => {
    const valueSetter = Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set;
    if (!valueSetter) throw new Error("input value setter unavailable");
    element.dispatchEvent(
      new CompositionEvent("compositionstart", { bubbles: true }),
    );
    valueSetter.call(element, "İ");
    element.dispatchEvent(
      new InputEvent("input", {
        bubbles: true,
        data: "İ",
        inputType: "insertCompositionText",
        isComposing: true,
      }),
    );
    element.dispatchEvent(
      new CompositionEvent("compositionend", {
        bubbles: true,
        data: "İ",
      }),
    );
  });
  assert.equal(
    await displayName.inputValue(),
    "İ",
    "IME composition input was not retained",
  );
  await displayName.pressSequentially("pek");
  assert.equal(
    await displayName.inputValue(),
    "İpek",
    "keyboard Unicode input was not retained",
  );
  await page.getByLabel("About").fill("Building Yappers");
  const profileStatus = page.getByLabel("Profile status", { exact: true });
  await profileStatus.fill("1234567890123456");
  await page
    .getByText("Profile status must be 15 characters or fewer.", {
      exact: true,
    })
    .waitFor();
  await page.screenshot({
    path: path.join(artifacts, "onboarding-profile-validation.png"),
  });
  await profileStatus.fill("");
  await profileStatus.pressSequentially("Focusing");
  assert.equal(
    await profileStatus.inputValue(),
    "Focusing",
    "keyboard status input was not retained",
  );
  await profileStatus.press("Escape");
  assert.equal(
    await profileStatus.inputValue(),
    "",
    "Escape did not restore the committed status",
  );
  await profileStatus.pressSequentially("Deep work");
  await page
    .getByRole("option", { name: "Use “Deep work”", exact: true })
    .waitFor();
  await profileStatus.press("Enter");
  assert.equal(
    await profileStatus.inputValue(),
    "Deep work",
    "custom status was not explicitly committed",
  );
  await profileStatus.fill("");
  await profileStatus.pressSequentially("Focusing");
  await profileStatus.press("Enter");
  assert.equal(
    await profileStatus.inputValue(),
    "Focusing",
    "keyboard status selection was not committed",
  );
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext("update_profile", "profile_text_too_long"),
  );
  await page.getByRole("button", { name: "Save profile" }).click();
  await page.getByText("Profile text is too long.", { exact: true }).waitFor();
  assert.equal(await displayName.inputValue(), "İpek");
  assert.equal(await page.getByLabel("About").inputValue(), "Building Yappers");
  assert.equal(await profileStatus.inputValue(), "Focusing");
  await page.screenshot({
    path: path.join(artifacts, "onboarding-profile-command-error.png"),
  });

  await page.getByRole("button", { name: "Save profile" }).click();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("heading", { name: "İpek", exact: true }).waitFor();
  await page.screenshot({
    path: path.join(artifacts, "onboarding-profile-settled.png"),
  });
  await context.close();
}

async function captureOnboardingGate(browser, url, artifacts) {
  const state = mockState();
  state.snapshot.account = { state: "uninitialized", pairing: null };
  state.snapshot.backend.network.state = "waiting_for_account";
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Your Yappers account" }).waitFor();
  await assertGateCannotNavigate(page, "Your Yappers account");
  await page.screenshot({
    path: path.join(artifacts, "shell-onboarding-desktop.png"),
  });
  await page.setViewportSize({ width: 1920, height: 800 });
  await page.screenshot({
    path: path.join(artifacts, "shell-onboarding-ultrawide.png"),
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
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page
    .getByRole("heading", { name: "Back up your seed words" })
    .waitFor();
  await assertGateCannotNavigate(page, "Back up your seed words");
  const secretDocument = page.locator(".seed-grid");
  await page.screenshot({
    path: path.join(artifacts, "shell-backup-desktop.png"),
    mask: [secretDocument],
    maskColor: "rgba(215, 227, 223, 1)",
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.screenshot({
    path: path.join(artifacts, "shell-backup-compact.png"),
    fullPage: true,
    mask: [secretDocument],
    maskColor: "rgba(215, 227, 223, 1)",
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
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page
    .getByRole("heading", { name: "Account recovery required" })
    .waitFor();
  await assertGateCannotNavigate(page, "Account recovery required");
  assert.equal(
    await page.locator(".onboarding-clouds").getAttribute("data-clouds-status"),
    "paused",
    "account recovery kept ambient motion running",
  );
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
        session_id: "1",
        state: "waiting",
        pairing_code: "mock-pairing-code",
        short_code: null,
        replaced_previous_session: false,
        expires_at_ms: Date.now() + 300_000,
      },
      heading: "Pair this device",
      action: "Cancel",
      canCancel: true,
    },
    {
      name: "catching-up",
      pairing: { session_id: "1", state: "catching_up" },
      heading: "Syncing account",
      action: "Cancel",
      canCancel: true,
    },
    {
      name: "installing",
      pairing: { session_id: "1", state: "installing" },
      heading: "Preparing device",
      action: "Cancel",
      canCancel: true,
    },
    {
      name: "cancelling",
      pairing: { session_id: "1", state: "cancelling" },
      heading: "Cancelling pairing",
      action: null,
      canCancel: false,
    },
    {
      name: "recovery",
      pairing: {
        session_id: "1",
        state: "recovery",
        history_unavailable: true,
        bootstrap_pending: false,
        reason: "source_unavailable",
      },
      heading: "Resume sync",
      action: "Retry sync",
      canCancel: true,
      diagnosticCode: "source_unavailable",
    },
    {
      name: "failed",
      pairing: { session_id: "1", state: "failed", reason: "interrupted" },
      heading: "Pairing was interrupted",
      action: "Retry",
      canCancel: true,
      diagnosticCode: "interrupted",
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
      locale: "en-US",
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
    const bodyText = await page.locator("body").innerText();
    assert.equal(
      /\b\d+(?:\.\d+)?%/u.test(bodyText),
      false,
      `${pairingCase.name} exposed fabricated progress`,
    );
    assert.equal(
      await page.getByRole("button", { name: "Cancel" }).count(),
      pairingCase.canCancel ? 1 : 0,
      `${pairingCase.name} exposed an invalid cancel action`,
    );
    assert.equal(
      await page.getByRole("button", { name: "Retry sync" }).count(),
      pairingCase.action === "Retry sync" ? 1 : 0,
      `${pairingCase.name} exposed an invalid recovery action`,
    );
    assert.equal(
      await page.getByRole("button", { name: "Retry", exact: true }).count(),
      pairingCase.action === "Retry" ? 1 : 0,
      `${pairingCase.name} exposed an invalid restart action`,
    );
    if (pairingCase.diagnosticCode) {
      await page
        .getByText(`Diagnostic code: ${pairingCase.diagnosticCode}`, {
          exact: true,
        })
        .waitFor();
    }
    if (pairingCase.name === "waiting") {
      assert.equal(
        bodyText.includes(pairingCase.pairing.pairing_code),
        false,
        "waiting page rendered reusable pairing payload as text",
      );
      assert.match(bodyText, /\d+:\d{2} remaining/u);
      assert.equal(await page.locator(".pairing-beam").count(), 1);
      await page
        .getByRole("button", { name: "Copy pairing code", exact: true })
        .click();
      assert.equal(
        await page.evaluate(() => window.__HUB_TEST__.clipboardText()),
        pairingCase.pairing.pairing_code,
        "copy alternative did not write the bounded pairing payload",
      );
    }
    if (
      pairingCase.name === "catching-up" ||
      pairingCase.name === "installing"
    ) {
      assert.equal(await page.locator(".pairing-orbs").count(), 1);
    }
    if (
      pairingCase.name === "recovery" ||
      pairingCase.name === "failed"
    ) {
      assert.equal(await page.locator(".pairing-beam, .pairing-orbs").count(), 0);
      assert.equal(
        await page
          .locator(".onboarding-clouds")
          .getAttribute("data-clouds-status"),
        "paused",
        `${pairingCase.name} kept strong visual motion running`,
      );
    }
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
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Your Yappers account" }).waitFor();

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
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assert.equal(
    await page.getByRole("heading", { name: "Your Yappers account" }).count(),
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
