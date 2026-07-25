import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import path from "node:path";

export async function capturePrimitiveEvidence({
  browser,
  url,
  artifacts,
  assertFocused,
}) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await context.tracing.start({ screenshots: true, snapshots: true });
  const page = await context.newPage();
  const keyboardTrace = [];
  await page.goto(new URL("/e2e/primitive-fixture.html", url).href);
  await page.getByRole("heading", { name: "Foundation primitives" }).waitFor();
  await assertLayerOrder(page);
  await page.screenshot({ path: path.join(artifacts, "primitives-desktop.png") });

  const motionButton = page.getByRole("button", { name: "Show motion sample" });
  await page.screenshot({ path: path.join(artifacts, "motion-normal-before.png") });
  await motionButton.click();
  const motionSample = page.locator("[data-hub-motion-reveal]");
  await motionSample.waitFor();
  await page.waitForTimeout(350);
  assert.equal(
    await motionSample.getAttribute("data-hub-spatial-motion"),
    "on",
    "normal motion did not retain bounded travel",
  );
  await page.screenshot({ path: path.join(artifacts, "motion-normal-after.png") });
  await page.getByRole("button", { name: "Hide motion sample" }).click();
  await motionSample.waitFor({ state: "detached" });

  const tooltipButton = page.getByRole("button", { name: "Inspect sample" });
  await tooltipButton.focus();
  await page.getByRole("tooltip").waitFor();
  keyboardTrace.push({ primitive: "tooltip", key: "Tab/focus", result: "opened" });
  await page.keyboard.press("Escape");
  await page.getByRole("tooltip").waitFor({ state: "detached" });
  await assertFocused(page, tooltipButton, "tooltip trigger");
  keyboardTrace.push({
    primitive: "tooltip",
    key: "Escape",
    result: "dismissed; focus preserved",
  });

  const menuButton = page.getByRole("button", { name: "Open action menu" });
  await menuButton.focus();
  await page.keyboard.press("Enter");
  await page.getByRole("menu").waitFor();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.getByText("Selected: Duplicate sample", { exact: true }).waitFor();
  await assertFocused(page, menuButton, "menu trigger");
  keyboardTrace.push({
    primitive: "menu",
    key: "Enter ArrowDown Enter",
    result: "selected; focus restored",
  });

  const contextTarget = page.locator('[aria-label="Open context actions"]');
  await contextTarget.focus();
  await page.keyboard.press("Shift+F10");
  await page.getByRole("menu").waitFor();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await assertFocused(page, contextTarget, "context target");
  keyboardTrace.push({
    primitive: "context-menu",
    key: "Shift+F10 ArrowDown Enter",
    result: "selected; focus restored",
  });

  const modalButton = page.getByRole("button", { name: "Open focus modal" });
  await modalButton.click();
  await page.getByRole("dialog", { name: "Foundation focus modal" }).waitFor();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Escape");
  await page
    .getByRole("dialog", { name: "Foundation focus modal" })
    .waitFor({ state: "detached" });
  await assertFocused(page, modalButton, "modal trigger");
  keyboardTrace.push({
    primitive: "modal",
    key: "Tab Escape",
    result: "dismissed; focus restored",
  });

  await page.evaluate(() => {
    document.documentElement.dataset.hubReducedTransparency = "true";
  });
  assert.equal(
    await page
      .locator(".primitive-fixture-controls")
      .evaluate((element) => getComputedStyle(element).backdropFilter),
    "none",
    "reduced transparency did not replace glass",
  );
  await page.evaluate(() => {
    delete document.documentElement.dataset.hubReducedTransparency;
  });

  await context.tracing.stop({
    path: path.join(artifacts, "motion-normal-trace.zip"),
  });

  await page.setViewportSize({ width: 560, height: 700 });
  await assertDocumentWidth(page, "primitive compact");
  await page.screenshot({
    path: path.join(artifacts, "primitives-compact.png"),
    fullPage: true,
  });

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ forcedColors: "active" });
  await menuButton.focus();
  assert.notEqual(
    await menuButton.evaluate((element) => getComputedStyle(element).outlineStyle),
    "none",
    "forced-colors focus ring missing",
  );
  await page.emulateMedia({ forcedColors: "none" });

  await writeFile(
    path.join(artifacts, "primitives-keyboard-trace.json"),
    `${JSON.stringify(keyboardTrace, null, 2)}\n`,
    "utf8",
  );
  await context.close();
  await captureReducedMotionEvidence({ browser, url, artifacts });
  await captureVisualMatrix({ browser, url, artifacts });
}

async function captureReducedMotionEvidence({ browser, url, artifacts }) {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    reducedMotion: "reduce",
  });
  await context.tracing.start({ screenshots: true, snapshots: true });
  const page = await context.newPage();
  await page.goto(new URL("/e2e/primitive-fixture.html", url).href);
  await page.getByRole("heading", { name: "Foundation primitives" }).waitFor();
  await page.screenshot({ path: path.join(artifacts, "motion-reduced-before.png") });

  await page.getByRole("button", { name: "Show motion sample" }).click();
  const motionSample = page.locator("[data-hub-motion-reveal]");
  await motionSample.waitFor();
  assert.equal(
    await motionSample.getAttribute("data-hub-spatial-motion"),
    "off",
    "reduced motion retained spatial travel",
  );
  await page.waitForTimeout(350);
  await page.screenshot({ path: path.join(artifacts, "motion-reduced-after.png") });
  await page.getByRole("button", { name: "Hide motion sample" }).click();
  await motionSample.waitFor({ state: "detached" });
  assert.equal(
    await page
      .locator(".hub-skeleton")
      .first()
      .evaluate((element) => getComputedStyle(element, "::after").animationName),
    "none",
    "reduced motion did not stop skeleton animation",
  );
  await page.screenshot({
    path: path.join(artifacts, "primitives-reduced-motion.png"),
  });
  await context.tracing.stop({
    path: path.join(artifacts, "motion-reduced-trace.zip"),
  });
  await context.close();
}

async function captureVisualMatrix({ browser, url, artifacts }) {
  const variants = [
    {
      name: "dark",
      context: { colorScheme: "dark" },
      dataset: { hubTheme: "dark" },
    },
    {
      name: "light",
      context: { colorScheme: "light" },
      dataset: { hubTheme: "light" },
    },
    {
      name: "system",
      context: { colorScheme: "light" },
      dataset: { hubTheme: "system" },
    },
    {
      name: "reduced-transparency",
      context: { colorScheme: "dark" },
      dataset: { hubTheme: "dark", hubReducedTransparency: "true" },
    },
  ];
  for (const variant of variants) {
    const context = await browser.newContext({
      viewport: { width: 1280, height: 920 },
      ...variant.context,
    });
    await context.addInitScript((dataset) => {
      for (const [name, value] of Object.entries(dataset)) {
        document.documentElement.dataset[name] = value;
      }
    }, variant.dataset);
    const page = await context.newPage();
    await page.goto(new URL("/e2e/primitive-fixture.html", url).href);
    await page.evaluate((dataset) => {
      for (const [name, value] of Object.entries(dataset)) {
        document.documentElement.dataset[name] = value;
      }
    }, variant.dataset);
    await page.getByRole("heading", { name: "Foundation primitives" }).waitFor();
    await assertDocumentWidth(page, `primitive ${variant.name}`);
    await assertTypographyFits(page, variant.name);
    if (variant.name === "reduced-transparency") {
      assert.equal(
        await page
          .locator(".hub-glass-surface")
          .first()
          .evaluate((element) => getComputedStyle(element).backdropFilter),
        "none",
        "reduced transparency matrix retained blur",
      );
    }
    await page.screenshot({
      path: path.join(artifacts, `primitives-${variant.name}.png`),
      fullPage: true,
    });
    await context.close();
  }

  const forcedContext = await browser.newContext({
    viewport: { width: 1280, height: 920 },
    forcedColors: "active",
  });
  const forcedPage = await forcedContext.newPage();
  await forcedPage.goto(new URL("/e2e/primitive-fixture.html", url).href);
  await forcedPage.getByRole("heading", { name: "Foundation primitives" }).waitFor();
  await assertDocumentWidth(forcedPage, "primitive forced colors");
  await forcedPage.screenshot({
    path: path.join(artifacts, "primitives-forced-colors.png"),
    fullPage: true,
  });
  await forcedContext.close();

  const fallbackContext = await browser.newContext({
    viewport: { width: 1280, height: 920 },
    colorScheme: "dark",
  });
  await fallbackContext.route("**/*.woff2", (route) => route.abort());
  const fallbackPage = await fallbackContext.newPage();
  await fallbackPage.goto(new URL("/e2e/primitive-fixture.html", url).href);
  await fallbackPage.getByRole("heading", { name: "Foundation primitives" }).waitFor();
  await fallbackPage.evaluate(() => document.fonts.ready);
  assert.equal(
    await fallbackPage.evaluate(() => document.fonts.check('16px "Monda"')),
    false,
    "font-failure fixture unexpectedly loaded Monda",
  );
  assert.equal(
    await fallbackPage.evaluate(() => document.fonts.check('16px "Fira Code"')),
    false,
    "font-failure fixture unexpectedly loaded Fira Code",
  );
  await assertDocumentWidth(fallbackPage, "primitive font fallback");
  await assertTypographyFits(fallbackPage, "font fallback");
  await fallbackPage.screenshot({
    path: path.join(artifacts, "primitives-font-fallback.png"),
    fullPage: true,
  });
  await fallbackContext.close();
}

async function assertTypographyFits(page, label) {
  const result = await page.locator(".primitive-type-sample").evaluate((element) => ({
    width: element.clientWidth,
    scrollWidth: element.scrollWidth,
    height: element.clientHeight,
    scrollHeight: element.scrollHeight,
  }));
  assert.ok(result.scrollWidth <= result.width + 1, `${label}: typography clipped inline`);
  assert.ok(result.scrollHeight <= result.height + 1, `${label}: typography clipped block`);
}

async function assertLayerOrder(page) {
  const layers = await page.evaluate(() => {
    const style = getComputedStyle(document.documentElement);
    const read = (name) => Number.parseInt(style.getPropertyValue(name), 10);
    return {
      drag: read("--hub-layer-drag"),
      inspector: read("--hub-layer-inspector"),
      floating: read("--hub-layer-popover"),
      command: read("--hub-layer-command"),
      feedback: read("--hub-layer-feedback"),
      backdrop: read("--hub-layer-backdrop"),
      modal: read("--hub-layer-modal"),
      modalChild: read("--hub-layer-modal-child"),
    };
  });
  assert.ok(layers.drag < layers.inspector, "drag layer must stay below inspector");
  assert.ok(layers.inspector < layers.floating, "inspector must stay below root floating");
  assert.equal(layers.floating, layers.command, "root floating and command share a tier");
  assert.ok(layers.command < layers.feedback, "command must stay below feedback");
  assert.ok(layers.feedback < layers.backdrop, "feedback must stay below modal backdrop");
  assert.ok(layers.backdrop < layers.modal, "backdrop must stay below modal");
  assert.ok(layers.modal < layers.modalChild, "modal child must stay above modal");
}

async function assertDocumentWidth(page, label) {
  const result = await page.evaluate(() => ({
    viewport: window.innerWidth,
    documentWidth: document.documentElement.scrollWidth,
    bodyWidth: document.body.scrollWidth,
  }));
  assert.ok(result.documentWidth <= result.viewport + 1, `${label}: document overflow`);
  assert.ok(result.bodyWidth <= result.viewport + 1, `${label}: body overflow`);
}
