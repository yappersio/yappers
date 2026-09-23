import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import path from "node:path";

import { installTauriMock, mockState } from "./product-shell-mock.mjs";

export async function exerciseFeedback({
  page,
  artifacts,
  assertFocused,
}) {
  const trace = [];
  const profileButton = page.getByRole("button", { name: "Edit profile" });

  await profileButton.click();
  await page.getByRole("dialog", { name: "Edit profile" }).waitFor();
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext("update_profile", "future_safe_code"),
  );
  await page.getByRole("button", { name: "Save" }).click();
  await page
    .getByText("Diagnostic code: future_safe_code", { exact: true })
    .waitFor();
  assert.equal(
    (await page.getByRole("alert").innerText()).includes("raw Rust"),
    false,
    "inline feedback exposed backend prose",
  );
  await page.screenshot({
    path: path.join(artifacts, "feedback-inline.png"),
  });
  await page.screenshot({
    path: path.join(artifacts, "feedback-unknown-code.png"),
  });
  trace.push("inline:unknown-safe-code");
  await page.keyboard.press("Escape");
  await assertFocused(page, profileButton, "profile trigger after inline error");

  await profileButton.click();
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext(
      "update_profile",
      "profile_refresh_pending",
    ),
  );
  await page.getByRole("button", { name: "Save" }).click();
  await page
    .locator(".feedback-ribbon strong")
    .filter({
      hasText: "Profile saved. The local view has not refreshed yet.",
    })
    .waitFor();
  await assertFocused(page, profileButton, "profile trigger after degraded save");
  assert.match(
    await page.locator("#feedback-host > [aria-live='polite']").innerText(),
    /Profile saved/,
    "degraded result was not announced in the polite live region",
  );
  assert.equal(
    await page.locator("#feedback-host [aria-live]").count(),
    1,
    "feedback host exposed more than one live announcement channel",
  );
  assert.equal(
    await page.locator("#feedback-host .feedback-ribbon[role]").count(),
    0,
    "visible feedback duplicated hidden live-region semantics",
  );
  await page.screenshot({
    path: path.join(artifacts, "feedback-ribbon.png"),
  });
  await page.screenshot({
    path: path.join(artifacts, "feedback-degraded.png"),
  });
  trace.push("ribbon:durable-result-refresh-degraded");

  const profileFeedback = page
    .locator(".feedback-ribbon")
    .filter({ hasText: "Diagnostic code: profile_refresh_pending" });
  let snapshotFetches = await page.evaluate(() =>
    window.__HUB_TEST__.snapshotFetches(),
  );
  await profileFeedback.getByRole("button", { name: "Retry" }).click();
  await page.waitForFunction(
    (before) => window.__HUB_TEST__.snapshotFetches() === before + 1,
    snapshotFetches,
  );
  await profileFeedback.waitFor();
  trace.push("retry:equal-snapshot-retained");

  const newerGeneration = await page.evaluate(async () => {
    const { feedbackStore } = await import(
      "/src/state/utility/feedbackStore.ts"
    );
    return (
      Object.values(feedbackStore.getState().notices).find(
        (notice) => notice.code === "profile_refresh_pending",
      ).owner.generation + 1
    );
  });
  await page.evaluate(() => window.__HUB_TEST__.holdNextSnapshot());
  snapshotFetches = await page.evaluate(() =>
    window.__HUB_TEST__.snapshotFetches(),
  );
  await profileFeedback.getByRole("button", { name: "Retry" }).evaluate(
    (button) => {
      button.click();
      button.click();
    },
  );
  await page.waitForFunction(
    (before) => window.__HUB_TEST__.snapshotFetches() === before + 1,
    snapshotFetches,
  );
  await page.evaluate(async (generation) => {
    const { feedbackStore } = await import(
      "/src/state/utility/feedbackStore.ts"
    );
    feedbackStore.getState().publish(
      {
        owner: {
          accountId: "a".repeat(64),
          surface: "profile",
          targetId: "a".repeat(64),
          generation,
        },
        placement: "entity",
        tone: "degraded",
        message: "profile-refresh-pending",
        code: "profile_refresh_pending",
        retry: {
          kind: "refresh-snapshot",
          target: { accountId: "a".repeat(64), generation: 7 },
        },
        policy: {
          durability: "persistent",
          dismissal: "explicit-or-canonical-resolution",
        },
      },
      "Newer profile refresh",
    );
    window.__HUB_TEST__.setProfile("Ada", generation - 1);
    window.__HUB_TEST__.releaseNextSnapshot();
  }, newerGeneration);
  await page.waitForFunction(() => {
    const button = [...document.querySelectorAll("button")].find(
      (candidate) => candidate.textContent?.includes("Retry"),
    );
    return button !== undefined && !button.disabled;
  });
  assert.equal(
    await page.evaluate(async () => {
      const { feedbackStore } = await import(
        "/src/state/utility/feedbackStore.ts"
      );
      return Object.values(feedbackStore.getState().notices).find(
        (notice) => notice.code === "profile_refresh_pending",
      )?.owner.generation;
    }),
    newerGeneration,
    "older held retry cleared a republished generation",
  );
  trace.push("retry:newer-generation-retained");
  trace.push("retry:same-key-double-submit-rejected");

  await page.evaluate(async (generation) => {
    const { feedbackStore } = await import(
      "/src/state/utility/feedbackStore.ts"
    );
    feedbackStore.getState().publish(
      {
        owner: {
          accountId: "a".repeat(64),
          surface: "profile",
          targetId: "a".repeat(64),
          generation,
        },
        placement: "entity",
        tone: "degraded",
        message: "profile-refresh-pending",
        code: "profile_refresh_secondary",
        retry: {
          kind: "refresh-snapshot",
          target: { accountId: "a".repeat(64), generation: 8 },
        },
        policy: {
          durability: "persistent",
          dismissal: "explicit-or-canonical-resolution",
        },
      },
      "Secondary profile refresh",
    );
    window.__HUB_TEST__.holdNextSnapshot();
  }, newerGeneration);
  const siblingFeedback = page
    .locator(".feedback-ribbon")
    .filter({ hasText: "Diagnostic code: profile_refresh_secondary" });
  snapshotFetches = await page.evaluate(() =>
    window.__HUB_TEST__.snapshotFetches(),
  );
  await profileFeedback.getByRole("button", { name: "Retry" }).click();
  await page.waitForFunction(
    (before) => window.__HUB_TEST__.snapshotFetches() === before + 1,
    snapshotFetches,
  );
  assert.equal(
    await siblingFeedback.getByRole("button", { name: "Retry" }).isEnabled(),
    true,
    "one retry disabled an unrelated semantic target",
  );
  await siblingFeedback.getByRole("button", { name: "Retry" }).click();
  await page.waitForFunction(
    (before) => window.__HUB_TEST__.snapshotFetches() === before + 2,
    snapshotFetches,
  );
  await page.evaluate(() => window.__HUB_TEST__.releaseNextSnapshot());
  await page.waitForFunction(
    () =>
      [...document.querySelectorAll(".feedback-ribbon button")].filter(
        (button) => button.textContent?.includes("Retry") && button.disabled,
      ).length === 0,
  );
  trace.push("retry:different-keys-independent");

  await page.evaluate((generation) => {
    window.__HUB_TEST__.setProfileRevisions(
      "Ada",
      generation,
      generation + 1,
    );
  }, newerGeneration);
  await profileFeedback.getByRole("button", { name: "Retry" }).click();
  await profileFeedback.waitFor({ state: "detached" });
  await siblingFeedback.waitFor({ state: "detached" });
  trace.push("retry:newer-canonical-profile-resolved");

  const requestResult = await page.evaluate(async () => {
    const { createTargetRequestCoordinator } = await import(
      "/src/features/feedback/targetRequestCoordinator.ts"
    );
    const coordinator = createTargetRequestCoordinator();
    const accepted = [];
    let release;
    const pending = new Promise((resolve) => {
      release = resolve;
    });
    const targetA = { targetId: "account-a", generation: 1 };
    const targetB = { targetId: "account-b", generation: 1 };
    coordinator.activate(targetA);
    const first = coordinator.run(targetA, () => pending, (value) =>
      accepted.push(value),
    );
    const duplicate = await coordinator.run(
      targetA,
      async () => "duplicate",
      (value) => accepted.push(value),
    );
    coordinator.activate(targetB);
    release("late-a");
    await first;
    return { duplicate, accepted };
  });
  assert.deepEqual(requestResult, { duplicate: false, accepted: [] });
  trace.push("retry:double-submit-rejected");
  trace.push("retry:late-target-result-dropped");

  await writeFile(
    path.join(artifacts, "feedback-stale-retry-focus-live.json"),
    `${JSON.stringify(trace, null, 2)}\n`,
    "utf8",
  );
}

export async function captureRecoveryEvidence({
  browser,
  url,
  artifacts,
}) {
  const state = mockState();
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page
    .getByRole("button", { name: "Network activity", exact: true })
    .click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  await page.evaluate(() => {
    window.__HUB_TEST__.setRecovery(8);
    window.__HUB_TEST__.emitStateChanged(8);
  });
  await page
    .getByRole("heading", { name: "Account recovery required" })
    .waitFor();
  assert.equal(
    await page.getByRole("button", { name: "Edit profile" }).count(),
    0,
    "normal mutation remained mounted during account recovery",
  );
  assert.equal(
    await page.evaluate(async () => {
      const { utilityStore } = await import(
        "/src/state/utility/utilityStore.ts"
      );
      return utilityStore.getState().inspector.status;
    }),
    "closed",
    "account recovery did not close normal utility state",
  );
  assert.deepEqual(
    await page.evaluate(async () => {
      const { feedbackStore } = await import(
        "/src/state/utility/feedbackStore.ts"
      );
      const state = feedbackStore.getState();
      return {
        notices: Object.keys(state.notices),
        announcement: state.announcement,
      };
    }),
    { notices: [], announcement: null },
    "account recovery retained prior account feedback",
  );
  const fetchesBeforeRetry = await page.evaluate(() =>
    window.__HUB_TEST__.snapshotFetches(),
  );
  await page.evaluate(() => {
    window.__HUB_TEST__.holdNextSnapshot();
    const recoveryButton = [...document.querySelectorAll("button")].find(
      (candidate) => candidate.textContent?.includes("Refresh account state"),
    );
    recoveryButton?.click();
    recoveryButton?.click();
  });
  await page.evaluate(() => window.__HUB_TEST__.releaseNextSnapshot());
  await page.waitForFunction(
    () =>
      ![...document.querySelectorAll("button")].find((candidate) =>
        candidate.textContent?.includes("Refresh account state"),
      )?.hasAttribute("disabled"),
  );
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.snapshotFetches()),
    fetchesBeforeRetry + 1,
    "account recovery allowed a duplicate in-flight retry",
  );
  await page.screenshot({
    path: path.join(artifacts, "feedback-account-recovery.png"),
  });
  await context.close();
}
