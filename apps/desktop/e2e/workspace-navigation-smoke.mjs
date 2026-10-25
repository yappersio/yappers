// Account-owned slot navigation against the isolated preview, using actual controls.
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { waitForMotionLockFree } from "./preview/motion.mjs";

const output = path.resolve("../../target/workspace-navigation", process.argv.includes("--baseline") ? "baseline" : "fixed");
await mkdir(output, { recursive: true });
await waitForMotionLockFree();
const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
const page = await browser.newPage({ viewport: { width: 1180, height: 900 } });
const checks = [], errors = [];
page.on("pageerror", error => errors.push(error.message));
const check = (name, pass) => { checks.push({ name, pass: Boolean(pass) }); if (!pass) throw new Error(name); };
const settle = () => page.waitForTimeout(350);
const slot = number => page.locator(".workspace-slots button").nth(number - 1);
const shown = id => page.locator(`.workspace-route[data-workspace-id="${id}"]`).count();
const state = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), `hub.workspaces.v1.${encodeURIComponent(previewIds.localAccountId)}`);

try {
  await page.goto("http://127.0.0.1:1460/?scenario=workspaces-three&look=night-dark&locale=en");
  await page.locator('[data-destination="workspaces"] a').click();
  await page.locator('[data-workspace-window="window-3"]').waitFor(); await settle();
  await slot(3).click(); await settle();
  check("Clicking slot 3 opens that workspace without a Home redirect", await shown("workspace-3") === 1);
  check("The active slot and displayed empty workspace agree", (await state()).activeWorkspaceId === "workspace-3" && await slot(3).getAttribute("aria-current") === "page" && await page.locator("[data-workspace-window]").count() === 0);
  await page.locator(".workspace-nav .workspace-source-row").getByText("Aiko Tanaka", { exact: true }).click(); await settle();
  const slotThree = (await state()).workspaces["workspace-3"], aiko = Object.keys(slotThree.windows)[0];
  check("Adding a chat belongs to the selected slot", Object.keys(slotThree.windows).length === 1 && await page.locator(`[data-workspace-window="${aiko}"]`).count() === 1);
  await slot(1).click(); await settle();
  check("Returning to slot 1 restores its three original panes", await shown("workspace-1") === 1 && await page.locator("[data-workspace-window]").count() === 3);
  await slot(3).click(); await settle();
  check("Returning to slot 3 preserves its own chat", await shown("workspace-3") === 1 && await page.locator(`[data-workspace-window="${aiko}"]`).count() === 1);
  await slot(3).click(); await settle();
  check("Reselecting the active slot stays in the workspace", await shown("workspace-3") === 1);
  await page.locator(".workspace-stage").focus(); await page.keyboard.press("Control+Shift+Enter"); await page.keyboard.press("2"); await settle();
  check("Arrange-mode number keys navigate with the same account ownership", await shown("workspace-2") === 1 && (await state()).activeWorkspaceId === "workspace-2");
  await page.keyboard.press("3"); await settle();
  check("Keyboard switching back retains slot contents", await shown("workspace-3") === 1 && await page.locator(`[data-workspace-window="${aiko}"]`).count() === 1);
  await page.keyboard.press("Escape"); await page.mouse.move(600,400);
  await page.screenshot({ path: path.join(output,"slot-three.png") });
  check("No JavaScript errors", errors.length === 0);
  console.log(JSON.stringify({ passed: checks.length }));
} catch(error) { errors.push(String(error)); console.error(error); process.exitCode = 1; await page.screenshot({ path:path.join(output,"failure.png") }); }
finally { await writeFile(path.join(output,"checks.json"),JSON.stringify({ checks,errors },null,2)); await browser.close(); }
