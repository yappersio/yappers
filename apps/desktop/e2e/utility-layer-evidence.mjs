import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import path from "node:path";

export async function exerciseUtilityLayer({
  page,
  artifacts,
  assertFocused,
}) {
  const trace = [];
  const activityButton = page.getByRole("button", {
    name: "Network activity",
    exact: true,
  });
  const profileButton = page.getByRole("button", { name: "Edit profile" });

  await page.evaluate(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    utilityStore.getState().openModal({
      kind: "space-category-create",
      target: {
        accountId: "9".repeat(64),
        spaceId: "space-a",
        baseRoomRevision: "7",
      },
      origin: "space-category-create-trigger",
    });
  });
  await page.waitForFunction(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    return utilityStore.getState().modal.status === "closed";
  });
  assert.equal(
    await page.getByRole("dialog", { name: "Edit profile" }).count(),
    0,
    "descriptor-only Space modal fell through to profile editor",
  );
  trace.push("modal:wrong-account-space:fail-closed");

  await activityButton.click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  await assertWideRail(page);
  trace.push("open:network-activity");

  await page.getByRole("button", { name: "About Network Activity" }).click();
  await page.getByRole("dialog", { name: "Utility help" }).waitFor();
  trace.push("open:inspector-help");
  await page.keyboard.press("Escape");
  await page.getByRole("dialog", { name: "Utility help" }).waitFor({
    state: "detached",
  });
  await page.locator("#activity-sidebar").waitFor();
  await assertFocused(
    page,
    page.getByRole("button", { name: "About Network Activity" }),
    "inspector help trigger",
  );
  trace.push("escape:child");
  await page.keyboard.press("Escape");
  await page.locator("#activity-sidebar").waitFor({ state: "detached" });
  await assertFocused(page, activityButton, "activity trigger");
  trace.push("escape:inspector");

  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await page.locator(".device-ledger-list button").first().click();
  await page.getByRole("heading", { name: "This device", exact: true }).waitFor();
  const host = page.locator(".utility-inspector-host");
  await host.evaluate((element) => {
    element.dataset.testHostIdentity = "stable";
  });
  const firstSession = await host.getAttribute("data-utility-session");
  await page.evaluate(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    utilityStore.getState().openInspector({
      kind: "device-detail",
      target: {
        deviceId: "f".repeat(64),
        deviceGeneration: 2,
      },
      origin: "device-trigger",
    });
  });
  await page.waitForFunction(() => {
    const element = document.querySelector(".utility-inspector-host");
    return (
      element?.getAttribute("data-utility-target") ===
      `${"f".repeat(64)}:2`
    );
  });
  assert.equal(await host.count(), 1, "retarget spawned another inspector host");
  assert.equal(
    await host.getAttribute("data-test-host-identity"),
    "stable",
    "retarget replaced the physical inspector host",
  );
  assert.notEqual(
    await host.getAttribute("data-utility-session"),
    firstSession,
    "retarget did not create a new target-bound session",
  );
  trace.push("retarget:device-detail:generation-2");

  const compactSession = await host.getAttribute("data-utility-session");
  await page.waitForTimeout(320);
  await page.screenshot({
    path: path.join(artifacts, "utility-wide.png"),
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.locator(".device-inspector-header").waitFor();
  assert.equal(
    await host.getAttribute("data-utility-session"),
    compactSession,
    "responsive adaptation changed utility session",
  );
  await page.waitForTimeout(320);
  await page.screenshot({
    path: path.join(artifacts, "utility-compact.png"),
    fullPage: true,
  });
  trace.push("responsive:wide-to-compact:same-session");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.keyboard.press("Escape");
  await page.locator(".device-inspector-header").waitFor({ state: "detached" });
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();

  await activityButton.click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  await profileButton.evaluate((button) => {
    globalThis.__hubProfileRestoreCount = 0;
    const ownFocusDescriptor = Object.getOwnPropertyDescriptor(button, "focus");
    const originalFocus = button.focus;
    button.focus = function (...args) {
      globalThis.__hubProfileRestoreCount += 1;
      return originalFocus.apply(this, args);
    };
    globalThis.__hubRestoreProfileFocus = () => {
      if (ownFocusDescriptor === undefined) {
        delete button.focus;
      } else {
        Object.defineProperty(button, "focus", ownFocusDescriptor);
      }
      delete globalThis.__hubRestoreProfileFocus;
    };
  });
  await profileButton.evaluate((button) => button.click());
  const profileDialog = page.getByRole("dialog", { name: "Edit profile" });
  await profileDialog.waitFor();
  await assertFocused(
    page,
    profileDialog.getByLabel("Display name"),
    "profile dialog initial field",
  );
  assert.equal(
    await page.locator("#activity-sidebar").count(),
    0,
    "blocking modal left an incompatible inspector open",
  );
  await page.screenshot({
    path: path.join(artifacts, "utility-blocking-modal.png"),
  });
  trace.push("modal:profile-edit:root-closed");
  await page.keyboard.press("Escape");
  await page.getByRole("dialog", { name: "Edit profile" }).waitFor({
    state: "detached",
  });
  await assertFocused(page, profileButton, "profile trigger");
  assert.equal(
    await page.evaluate(() => globalThis.__hubProfileRestoreCount),
    1,
    "global modal restored focus more than once",
  );
  await page.evaluate(() => globalThis.__hubRestoreProfileFocus?.());
  trace.push("modal:profile-edit:single-focus-restore");

  await activityButton.click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  await page.getByRole("button", { name: "Show all activity" }).click();
  await page
    .getByRole("heading", { name: "All network activity", exact: true })
    .waitFor();
  assert.equal(
    await page.locator("#activity-sidebar").count(),
    0,
    "activity route did not close its inspector root",
  );
  await page.evaluate(async () => {
    const { productRouter } = await import("/src/app/router/router.tsx");
    await productRouter.navigate(-1);
  });
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  trace.push("route:activity-history:inspector-closed");

  await writeFile(
    path.join(artifacts, "utility-focus-retarget-escape.json"),
    `${JSON.stringify(trace, null, 2)}\n`,
    "utf8",
  );
}

async function assertWideRail(page) {
  const geometry = await page.evaluate(() => {
    const view = document.querySelector('[data-region="stage"]')?.getBoundingClientRect();
    const inspector = document
      .querySelector("#activity-sidebar")
      ?.getBoundingClientRect();
    return {
      workspaceRight: view?.right ?? null,
      inspectorLeft: inspector?.left ?? null,
    };
  });
  assert.ok(
    geometry.workspaceRight !== null &&
      geometry.inspectorLeft !== null &&
      geometry.workspaceRight <= geometry.inspectorLeft + 1,
    `wide inspector overlapped route workspace: ${JSON.stringify(geometry)}`,
  );
}
