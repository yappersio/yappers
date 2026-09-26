import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import path from "node:path";

import {
  assertShellListeners,
  installTauriMock,
  mockState,
} from "./product-shell-mock.mjs";

const keyboardTargets = [
  "Settings",
  "Network activity",
  "Refresh status",
  "Edit profile",
  "People",
  "Devices",
];

export async function exerciseAccessibilityModes({ page, artifacts }) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.screenshot({
    path: path.join(artifacts, "phase-01-final-desktop.png"),
  });

  const reached = await collectTabOrder(page, 30);
  for (const target of keyboardTargets) {
    assert.ok(
      reached.includes(target),
      `keyboard order did not reach ${target}: ${reached.join(" | ")}`,
    );
  }

  const devicesLink = page.getByRole("link", {
    name: "Devices",
    exact: true,
  });
  await devicesLink.focus();
  const customFocus = await devicesLink.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      outlineStyle: style.outlineStyle,
      filter: style.filter,
    };
  });
  assert.equal(
    customFocus.outlineStyle,
    "none",
    "default browser focus outline remained visible",
  );
  assert.notEqual(
    customFocus.filter,
    "none",
    "custom non-outline focus treatment was missing",
  );

  await openAndDismiss(page, "Network activity", "Network activity");
  await openAndDismiss(page, "Edit profile", "Edit profile", "dialog");

  await activateLinkWithKeyboard(page, "Devices");
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await activateLinkWithKeyboard(page, "People");
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();

  await page.setViewportSize({ width: 560, height: 700 });
  await assertNoPrimaryActionClipping(page, "compact");
  await page.screenshot({
    path: path.join(artifacts, "phase-01-final-compact.png"),
    fullPage: true,
  });

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ forcedColors: "active" });
  await assertBoundaries(page, "forced colors");
  await devicesLink.focus();
  assert.equal(
    await devicesLink.evaluate(
      (element) => getComputedStyle(element).outlineStyle,
    ),
    "solid",
    "forced colors lost its visible focus outline",
  );
  assert.equal(
    await page
      .locator("[data-app-background-noise]")
      .evaluate((element) => getComputedStyle(element).display),
    "none",
    "forced colors retained decorative Noise",
  );
  await page.screenshot({
    path: path.join(artifacts, "phase-01-final-forced-colors.png"),
  });
  await page.emulateMedia({ forcedColors: "none" });

  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.waitForFunction(
    () =>
      document.querySelector("[data-app-background-noise]")?.getAttribute(
        "data-noise-motion",
      ) === "static",
  );
  assert.equal(
    await page.evaluate(() =>
      getComputedStyle(document.documentElement)
        .getPropertyValue("--hub-motion-route")
        .trim(),
    ),
    "0ms",
    "reduced motion did not remove route motion",
  );
  await page.screenshot({
    path: path.join(artifacts, "phase-01-final-reduced-motion.png"),
  });
  await page.emulateMedia({ reducedMotion: "no-preference" });

  await page.evaluate(() => {
    document.documentElement.dataset.hubReducedTransparency = "true";
  });
  await page.getByRole("button", { name: "Edit profile" }).focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Edit profile" });
  await dialog.waitFor();
  const reducedTransparency = await dialog.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      backdropFilter: style.backdropFilter,
      borderStyle: style.borderStyle,
      borderWidth: style.borderWidth,
    };
  });
  assert.equal(
    reducedTransparency.backdropFilter,
    "none",
    "reduced transparency retained backdrop blur",
  );
  assert.notEqual(
    reducedTransparency.borderStyle,
    "none",
    "reduced transparency removed the dialog boundary",
  );
  assert.notEqual(
    reducedTransparency.borderWidth,
    "0px",
    "reduced transparency removed the dialog boundary width",
  );
  await page.screenshot({
    path: path.join(
      artifacts,
      "phase-01-final-reduced-transparency.png",
    ),
  });
  await page.keyboard.press("Escape");
  await page.evaluate(() => {
    delete document.documentElement.dataset.hubReducedTransparency;
  });
  await writeFile(
    path.join(artifacts, "phase-01-accessibility-matrix.json"),
    `${JSON.stringify(
      {
        keyboardTargets,
        reached,
        compactPrimaryActions: "not-clipped",
        forcedColors: "boundaries-preserved",
        reducedMotion: "route-motion-0ms",
        reducedTransparency,
      },
      null,
      2,
    )}\n`,
    "utf8",
  );
}

export async function captureLifecycleCleanup({
  browser,
  url,
  artifacts,
}) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assertShellListeners(
    await page.evaluate(() => window.__HUB_TEST__.listenerEventNames()),
    "home route after startup",
  );

  await page.evaluate(async () => {
    const { unmountDesktopApp } = await import(
      "/src/app/mountDesktopApp.tsx"
    );
    unmountDesktopApp();
  });
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor({
    state: "detached",
  });
  await page.waitForTimeout(50);
  const baseline = await resourceSnapshot(page);
  assert.deepEqual(baseline.listenerEvents, [], "listeners survived unmount");

  await page.evaluate(async () => {
    const { mountDesktopApp } = await import(
      "/src/app/mountDesktopApp.tsx"
    );
    mountDesktopApp(document.getElementById("root"));
  });
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page
    .getByRole("button", { name: "Network activity", exact: true })
    .click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  const mounted = await resourceSnapshot(page);
  assertShellListeners(mounted.listenerEvents, "remounted shell");
  assert.ok(
    mounted.windowKeydown > baseline.windowKeydown,
    "utility keyboard listener did not mount",
  );

  await page.evaluate(async () => {
    const { unmountDesktopApp } = await import(
      "/src/app/mountDesktopApp.tsx"
    );
    unmountDesktopApp();
  });
  await page.waitForTimeout(50);
  const afterTeardown = await resourceSnapshot(page);
  assert.deepEqual(
    afterTeardown,
    baseline,
    "timers/listeners did not return to the unmounted baseline",
  );

  await writeFile(
    path.join(artifacts, "phase-01-listener-cleanup.json"),
    `${JSON.stringify({ baseline, mounted, afterTeardown }, null, 2)}\n`,
    "utf8",
  );
  await context.close();
}

async function collectTabOrder(page, attempts) {
  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
  });
  const reached = [];
  for (let index = 0; index < attempts; index += 1) {
    await page.keyboard.press("Tab");
    const label = await page.evaluate(() => {
      const element = document.activeElement;
      if (!(element instanceof HTMLElement)) return "";
      return (
        element.getAttribute("aria-label") ??
        element.textContent?.trim() ??
        ""
      );
    });
    if (label !== "") reached.push(label.replace(/\s+/g, " "));
  }
  return reached;
}

async function openAndDismiss(page, buttonName, headingName, role = "heading") {
  await page
    .getByRole("button", { name: buttonName, exact: true })
    .focus();
  await page.keyboard.press("Enter");
  await page.getByRole(role, { name: headingName }).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole(role, { name: headingName }).waitFor({
    state: "detached",
  });
}

async function activateLinkWithKeyboard(page, name) {
  const link = page.getByRole("link", { name, exact: true });
  let focused = false;
  for (let attempt = 0; attempt < 3 && !focused; attempt += 1) {
    await link.focus();
    focused = await link.evaluate(
      (element) => document.activeElement === element,
    );
    if (!focused) {
      await page.evaluate(
        () =>
          new Promise((resolve) =>
            requestAnimationFrame(() => resolve()),
          ),
      );
    }
  }
  assert.equal(
    focused,
    true,
    `${name} link did not receive keyboard focus`,
  );
  await link.press("Enter");
}

async function assertNoPrimaryActionClipping(page, label) {
  const clipped = await page.evaluate(() =>
    [...document.querySelectorAll("button, a[href]")]
      .filter((element) => {
        const style = getComputedStyle(element);
        return (
          element.clientWidth > 0 &&
          element.clientHeight > 0 &&
          ((style.overflowX !== "visible" &&
            element.scrollWidth > element.clientWidth + 1) ||
            (style.overflowY !== "visible" &&
              element.scrollHeight > element.clientHeight + 1))
        );
      })
      .map((element) => element.getAttribute("aria-label") ?? element.textContent),
  );
  assert.deepEqual(clipped, [], `${label}: primary action clipped`);
}

async function assertBoundaries(page, label) {
  const result = await page.evaluate(() => {
    const shell = document.querySelector(".product-shell");
    const view = document.querySelector(".product-view");
    return [shell, view].map((element) => {
      const style = getComputedStyle(element);
      return {
        borderColor: style.borderColor,
        backgroundColor: style.backgroundColor,
      };
    });
  });
  assert.equal(result.length, 2, `${label}: shell regions missing`);
  for (const boundary of result) {
    assert.notEqual(
      boundary.backgroundColor,
      "rgba(0, 0, 0, 0)",
      `${label}: region lost its surface`,
    );
  }
}

async function resourceSnapshot(page) {
  return page.evaluate(() => ({
    listenerEvents: window.__HUB_TEST__.listenerEventNames().slice().sort(),
    ...window.__HUB_TEST__.resources(),
  }));
}
