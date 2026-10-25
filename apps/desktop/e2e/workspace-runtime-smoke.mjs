// Real pointer/keyboard paths against the isolated preview backend; no native backend or uploads.
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { waitForMotionLockFree } from "./preview/motion.mjs";

const port = Number(process.env.WORKSPACE_PREVIEW_PORT || 1460);
const output = path.resolve("../../target/workspace-runtime");
await mkdir(output, { recursive: true });
await waitForMotionLockFree();
const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
const page = await context.newPage(), checks = [], errors = [];
page.on("pageerror", error => errors.push(error.message));
const settle = () => page.waitForTimeout(350);
const check = (name, pass) => { checks.push({ name, pass: Boolean(pass) }); if (!pass) throw new Error(name); };
const url = (scenario = "workspaces-three", look = "night-dark", locale = "en") => `http://127.0.0.1:${port}/?${new URLSearchParams({ scenario, look, locale, quality: "full" })}`;
const readDocument = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), `hub.workspaces.v1.${encodeURIComponent(previewIds.localAccountId)}`);
const active = async () => { const document = await readDocument(); return document.workspaces[document.activeWorkspaceId]; };
const windowBox = id => page.locator(`[data-workspace-window="${id}"]`).boundingBox();
const header = id => page.locator(`[data-workspace-grip="${id}"]`);
const shot = async name => { await settle(); await page.screenshot({ path: path.join(output, name + ".png") }); };
async function reset() { await page.goto(url()); await page.locator('[data-destination="workspaces"] a').click(); await page.locator('[data-workspace-window="window-3"]').waitFor(); await settle(); }

try {
  await page.setViewportSize({ width: 1112, height: 630 });
  await reset();
  check("Compact attachment button fits its slot and centers the icon", await page.locator('.workspace-window-body [data-scope="composer"][data-part="leading"]').evaluateAll(slots => slots.every(slot => {
    const s = slot.getBoundingClientRect(), b = slot.querySelector("button").getBoundingClientRect(), icon = slot.querySelector("svg").getBoundingClientRect();
    return b.width === 28 && b.height === 28 && icon.width === 16 && icon.height === 16 && b.right <= s.right + .1 && b.bottom <= s.bottom + .1
      && Math.abs(icon.x + icon.width / 2 - b.x - b.width / 2) < .1 && Math.abs(icon.y + icon.height / 2 - b.y - b.height / 2) < .1;
  })));
  await header("window-1").getByRole("button", { name: "Window actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Open beside", exact: true }).click();
  await page.getByRole("dialog", { name: "Add window", exact: true }).getByRole("button", { name: "Mert Kaya", exact: true }).click();
  await settle();
  check("Open beside preserves all four visible windows at 816px", await page.locator('[data-workspace-window]').count() === 4 && await page.locator('.workspace-context-hud').count() === 0);
  check("Right-hand stack remains one column", Math.abs((await windowBox("window-2")).x - (await windowBox("window-3")).x) < 1);
  check("Open beside produces three visible columns", await page.locator('[data-workspace-window]').evaluateAll(windows => new Set(windows.map(node => Math.round(node.getBoundingClientRect().x))).size === 3));
  await shot("workspace-three-columns-compact");
  await page.setViewportSize({ width: 1440, height: 900 });
  await reset();
  check("Three actual source views mount", await page.locator("[data-workspace-window]").count() === 3);
  check("Workspace stage has no page title or action toolbar", await page.locator(".workspace-route h1,.workspace-route > header").count() === 0);
  check("Retired Canvas creation is absent", await page.getByRole("button", { name: "New Canvas", exact: true }).count() === 0);
  check("Corners remain within their window", await page.locator(".workspace-corner").evaluateAll(nodes => nodes.every(node => { const rect = node.getBoundingClientRect(); return [...document.querySelectorAll('[data-workspace-window]')].some(tile => { const box = tile.getBoundingClientRect(); return rect.left >= box.left - .5 && rect.top >= box.top - .5 && rect.right <= box.right + .5 && rect.bottom <= box.bottom + .5; }); })));
  await page.mouse.move(1430, 20);
  check("Idle corners have no visible ornaments", await page.locator(".workspace-corner").evaluateAll(nodes => nodes.every(node => Number(getComputedStyle(node).opacity) === 0)));
  await shot("workspace-night");

  const before = await active(), old = await windowBox("window-1"), grip = await header("window-1").boundingBox(), neighbor = await windowBox("window-2");
  await page.mouse.move(grip.x + 140, grip.y + 17); await page.mouse.down(); await page.mouse.move(grip.x + 230, grip.y + 140, { steps: 9 }); await settle();
  check("Tiled window lifts and follows the mouse", (await windowBox("window-1")).y > old.y + 60 && await page.locator('.workspace-window.is-moving').count() === 1);
  check("Drag does not persist its provisional layout", JSON.stringify((await active()).root) === JSON.stringify(before.root));
  check("Pickup retains neighboring slots before a target is reached", Math.abs((await windowBox("window-2")).x - neighbor.x) < 1);
  await page.mouse.move(neighbor.x + neighbor.width / 2, neighbor.y + neighbor.height / 2, { steps: 8 }); await settle();
  const candidateNeighbor = await windowBox("window-2");
  check("Real neighboring chat morphs into the candidate swap slot", Math.abs(candidateNeighbor.x - old.x) < 1 && Math.abs(candidateNeighbor.width - old.width) < 1);
  check("Live geometry uses no virtual overlay or duplicate chat", await page.locator('.workspace-drop-preview').count() === 0 && await page.locator('[data-workspace-window]').count() === 3);
  await shot("workspace-live-drag"); await page.keyboard.press("Escape"); await page.mouse.up(); await settle();
  check("Escape restores the arrangement", Math.abs((await windowBox("window-1")).width - old.width) < 2);
  await header("window-2").dblclick(); await settle(); check("Promote keeps neighbors visible", Boolean((await active()).promoted) && await page.locator("[data-workspace-window]").count() === 3);
  await header("window-2").dblclick(); await settle(); check("Restore recovers original tree", JSON.stringify((await active()).root) === JSON.stringify(before.root));

  await header("window-2").click(); await page.keyboard.press("Alt+Shift+f"); await settle();
  check("Default float shortcut creates independent geometry", Boolean((await active()).floating["window-2"]));
  const floating = await header("window-2").boundingBox(), floatBefore = (await active()).floating["window-2"];
  await page.mouse.move(floating.x + 110, floating.y + 16); await page.mouse.down(); await page.mouse.move(floating.x + 150, floating.y + 60, { steps: 6 }); await page.mouse.up(); await settle();
  check("Floating window moves independently", (await active()).floating["window-2"].x !== floatBefore.x);
  await page.keyboard.press("Alt+Shift+f"); await settle(); check("Float shortcut retiles", !(await active()).floating["window-2"]);

  await header("window-2").click({ button: "right" }); await page.getByRole("menuitem", { name: "Promote", exact: true }).waitFor();
  check("Context menu exposes source and layout actions", await page.getByRole("menuitem", { name: "Float window", exact: true }).isVisible()); await shot("workspace-context-menu"); await page.keyboard.press("Escape");
  await page.locator('[data-workspace-window="window-2"]').getByRole("button", { name: "Profile", exact: true }).click();
  await page.locator(".workspace-profile").waitFor(); check("DM recipient opens anchored real profile", (await page.locator(".workspace-profile").innerText()).includes("Aiko")); await shot("workspace-profile"); await page.keyboard.press("Escape"); await settle();
  await page.locator('[data-workspace-window="window-2"]').getByRole("button", { name: "Search loaded messages", exact: true }).click();
  const search = page.locator('[data-workspace-window="window-2"] .workspace-window-search input'); await search.fill("umbrella"); await search.press("Enter"); await settle();
  check("Inline chat search expands inside the window", await search.isVisible()); await shot("workspace-search"); await search.press("Escape");

  await page.locator('[data-workspace-window="window-2"]').getByRole("button", { name: "Attach files", exact: true }).click();
  await page.locator('[data-workspace-window="window-2"]').getByText("kamakura-guide.pdf", { exact: true }).waitFor();
  check("Composer plus selects real attachment fixture", await page.locator('[data-workspace-window="window-2"]').getByText("kamakura-guide.pdf", { exact: true }).isVisible());
  check("Composer attachment does not open Workspace picker", await page.getByRole("dialog", { name: "Add window", exact: true }).count() === 0);
  await shot("workspace-attachments");
  await page.locator('[data-workspace-window="window-1"]').getByRole("button", { name: "Members", exact: true }).click(); await settle();
  check("Members use one context column", await page.locator('[data-shell-part="context"]').count() <= 1); await shot("workspace-members"); await page.keyboard.press("Escape");
  await reset(); await header("window-1").click(); await page.keyboard.press("Alt+Enter");
  await page.getByRole("dialog", { name: "Add window", exact: true }).waitFor(); check("Alt Enter opens best-fit source picker", await page.getByRole("dialog", { name: "Add window", exact: true }).isVisible()); await page.keyboard.press("Escape"); await settle();
  await page.locator('[data-workspace-window="window-2"] textarea').first().focus(); await page.keyboard.press("Alt+Enter");
  check("Shortcut does not open a picker while typing", await page.getByRole("dialog", { name: "Add window", exact: true }).count() === 0);

  await page.goto(url("settings-workspaces")); await page.getByRole("heading", { name: "Workspaces", exact: true }).waitFor();
  check("Shortcut settings show all six configurable actions", await page.getByText("Open chat · best fit", { exact: true }).isVisible() && await page.getByText("Float / tile chat", { exact: true }).isVisible());
  const recorder = page.locator('[data-scope="shortcut-recorder"][data-part="root"]').first();
  await recorder.getByRole("button").first().click(); await page.keyboard.press("Alt+Shift+n");
  check("Shortcut editor persists chosen keys", await page.evaluate(key => JSON.parse(localStorage.getItem(key)).bindings.openAuto.key === "n", `hub.workspace-shortcuts.v1.${encodeURIComponent(previewIds.localAccountId)}`));
  await recorder.getByRole("button").first().click(); await page.keyboard.press("Control+k");
  check("Shortcut editor rejects app conflicts", (await recorder.innerText()).includes("already in use")); await page.keyboard.press("Escape");
  await page.locator('[data-destination="workspaces"] a').click(); await header("window-1").click(); await page.keyboard.press("Alt+Shift+n"); await page.getByRole("dialog", { name: "Add window", exact: true }).waitFor();
  check("Remapped shortcut executes in Workspace", await page.getByRole("dialog", { name: "Add window", exact: true }).isVisible()); await page.keyboard.press("Escape");
  await page.goto(url("settings-workspaces")); await page.getByRole("button", { name: "Reset shortcuts", exact: true }).click();
  check("Reset restores Alt Enter", await page.evaluate(key => JSON.parse(localStorage.getItem(key)).bindings.openAuto.key === "Enter", `hub.workspace-shortcuts.v1.${encodeURIComponent(previewIds.localAccountId)}`));
  await shot("workspace-shortcut-settings");
  await page.goto(url("workspaces-six-channels")); await page.locator('[data-workspace-window="window-6"]').waitFor(); await settle();
  check("Six channel windows fit concurrently", await page.locator('[data-workspace-window]').count() === 6); await shot("workspace-six-channels");
  await page.getByRole("button", { name: "2: Workspace 2", exact: true }).click(); await settle();
  check("Hidden workspace unmounts its live content", await page.locator('[data-workspace-window]').count() === 0);
  await reset();
  const swapTarget = await windowBox("window-2"), swapGrip = await header("window-1").boundingBox();
  await page.mouse.move(swapGrip.x + 140, swapGrip.y + 17); await page.mouse.down();
  await page.mouse.move(swapTarget.x + swapTarget.width / 2, swapTarget.y + swapTarget.height / 2, { steps: 10 }); await settle(); await page.mouse.up(); await settle();
  check("Dropping on a chat commits the shown swap", Math.abs((await windowBox("window-1")).x - swapTarget.x) < 1 && Math.abs((await windowBox("window-1")).width - swapTarget.width) < 1);
  check("No JavaScript runtime errors", errors.length === 0);
  console.log(JSON.stringify({ passed: checks.length, errors }));
} catch (error) {
  errors.push(String(error)); await page.screenshot({ path: path.join(output, "failure.png") }); console.error(error); process.exitCode = 1;
} finally {
  await writeFile(path.join(output, "checks.json"), JSON.stringify({ checks, errors }, null, 2)); await browser.close();
}
