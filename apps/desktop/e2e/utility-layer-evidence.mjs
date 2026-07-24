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
  const settingsButton = page.getByRole("button", {
    name: "Content sharing settings",
  });
  const profileButton = page.getByRole("button", { name: "Edit profile" });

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

  await settingsButton.click();
  await page.getByRole("heading", { name: "Content sharing" }).waitFor();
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
      kind: "content-settings",
      target: { section: "conditions" },
      origin: "content-settings-trigger",
    });
  });
  await page.waitForFunction(() => {
    const element = document.querySelector(".utility-inspector-host");
    return element?.getAttribute("data-utility-target") === "conditions";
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
  trace.push("retarget:content-settings:conditions");

  const enabled = page.locator(".settings-toggle input").first();
  await enabled.waitFor();
  if (await enabled.isChecked()) await enabled.uncheck();
  const compactSession = await host.getAttribute("data-utility-session");
  await page.screenshot({
    path: path.join(artifacts, "utility-wide.png"),
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.locator("#content-settings-sidebar").waitFor();
  assert.equal(
    await host.getAttribute("data-utility-session"),
    compactSession,
    "responsive adaptation changed utility session",
  );
  assert.equal(await enabled.isChecked(), false, "responsive adaptation lost draft state");
  await page.screenshot({
    path: path.join(artifacts, "utility-compact.png"),
    fullPage: true,
  });
  trace.push("responsive:wide-to-compact:same-session");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.keyboard.press("Escape");
  await page.locator("#content-settings-sidebar").waitFor({ state: "detached" });
  await assertFocused(page, settingsButton, "settings trigger");

  await activityButton.click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  await profileButton.click();
  await page.getByRole("dialog", { name: "Edit profile" }).waitFor();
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
    const view = document.querySelector(".product-workspace")?.getBoundingClientRect();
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
