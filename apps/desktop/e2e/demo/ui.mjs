import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";

export async function visible(locator, timeout = 30_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    for (let i = 0; i < await locator.count(); i++) {
      if (await locator.nth(i).isVisible()) return locator.nth(i);
    }
    await delay(100);
  }
  // Do not embed DOM text, form values, or invite tokens in failure logs.
  throw new Error("Expected demo UI control did not become visible; inspect this scene before retrying.");
}

export async function activate(locator) {
  const target = await visible(locator);
  await target.hover();
  await delay(800);
  await target.click({ delay: 100 });
  await delay(1_200);
}

export async function click(page, role, name) {
  await page.bringToFront();
  await activate(page.getByRole(role, { name, exact: typeof name === "string" }));
}

export async function nav(page, name) {
  const accessibleName = name === "People" ? /^People(?:,|$)/ : name;
  const links = page.getByRole("link", { name: accessibleName, exact: typeof accessibleName === "string" });
  for (let i = 0; i < await links.count(); i++) {
    if (await links.nth(i).isVisible()) {
      await page.bringToFront();
      await activate(links.nth(i));
      return;
    }
  }
  await click(page, "button", accessibleName);
}

export async function typeInto(locator, text) {
  const field = await visible(locator);
  await field.click();
  await delay(650);
  await field.fill("");
  await field.pressSequentially(text, { delay: 90 });
  await delay(1_300);
}

export async function pasteInto(locator, text) {
  const field = await visible(locator);
  await field.click();
  await delay(700);
  await field.fill(text);
  await delay(1_500);
}

export async function closeDialog(page) {
  const dialogs = page.getByRole("dialog");
  for (let i = 0; i < await dialogs.count(); i++) {
    if (!(await dialogs.nth(i).isVisible())) continue;
    const close = dialogs.nth(i).getByRole("button", { name: "Close", exact: true });
    await delay(1_200);
    await activate(await visible(close, 3_000));
  }
}

export async function assertProduct(page, experience) {
  assert.equal(await page.locator('[data-scope="onboarding"][data-part="word-grid"]:visible').count(), 0,
    "Recovery screen must never be recorded");
  assert.equal(await page.locator('input[type="password"]:visible').count(), 0,
    "A secret entry screen is visible");
  await visible(page.locator('[data-scope="shell"][data-part="root"]'), 60_000);
  assert.ok(await page.evaluate((id) => document.documentElement.classList.contains(`hub-exp-${id}`), experience),
    "The demo theme does not match the requested cast");
}

// Only called on brand-new, harness-owned accounts, before recording exists.
export async function onboard(page, person) {
  let words = [];
  try {
    await page.bringToFront();
    // A real persisted locale preference, never preview state or mocked backend data.
    await page.evaluate(() => localStorage.setItem("hub.locale.v1", "en"));
    await page.reload();
    const card = await visible(page.locator(
      `[data-scope="choice-cards"][data-part="item"]:has([data-part="item-input"][value="${person.experience}"])`,
    ));
    await card.click();
    await click(page, "button", "Continue");
    await click(page, "button", "Create an account");
    await page.getByRole("heading", { name: "Your recovery words", exact: true }).waitFor();
    words = await page.locator('[data-scope="onboarding"][data-part="word"]').allTextContents();
    assert.equal(words.length, 12);
    await click(page, "button", "I’ve written them down");
    const fields = page.locator('[data-scope="onboarding"][data-part="verify-grid"] input');
    await fields.first().waitFor();
    assert.equal(await fields.count(), 3);
    for (let i = 0; i < 3; i++) {
      const id = await fields.nth(i).getAttribute("id");
      assert.ok(id);
      const label = await page.locator(`label[for="${id}"]`).textContent();
      const position = Number(label?.match(/\d+/)?.[0]);
      assert.ok(position >= 1 && position <= 12);
      await fields.nth(i).fill(words[position - 1].trim());
    }
    await click(page, "button", "Continue");
    words.fill("");
    words = [];
    await page.getByRole("heading", { name: "Set up your profile", exact: true }).waitFor();
    await page.getByRole("textbox", { name: "Display name", exact: true }).fill(person.name);
    await click(page, "button", "Save profile");
    await click(page, "button", "Enter Hub");
    await assertProduct(page, person.experience);
  } catch {
    // Playwright error call logs can contain the value passed to fill().
    throw new Error(`Onboarding for ${person.name} needs inspection; secret-bearing error details suppressed.`);
  } finally {
    words.fill("");
  }
}
