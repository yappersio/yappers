import assert from "node:assert/strict";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { productRouterState } from "./shell-routing-evidence.mjs";

const shell = '[data-scope="shell"][data-part="layout"]';
const stage = '[data-scope="shell"][data-part="stage"]';
const channel = `/spaces/${previewIds.space("tokyo")}/channels/${previewIds.channel("tokyo", "general")}`;
const voice = `/spaces/${previewIds.space("tokyo")}/channels/${previewIds.channel("tokyo", "lounge")}`;
const dm = `/messages/classic/${previewIds.account("aiko")}`;
async function boot(page, url, { look = "sky-light", locale = "en", scenario = "default", route = "/home", delay } = {}) {
  await page.goto(`${url}/?${new URLSearchParams({ look, locale, scenario, route, run: "none", ...(delay ? { delay } : {}) })}`, { waitUntil: "domcontentloaded" });
  await page.waitForFunction(() => window.__HUB_PREVIEW__);
  if (scenario !== "startup") await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(() => document.fonts.ready);
}
async function navigate(page, route) {
  await page.evaluate(route => window.__HUB_PREVIEW__.navigate(route), route);
  await page.waitForFunction(async route => (await import("/src/app/router/router.tsx")).productRouter.state.location.pathname === route, route);
  await page.waitForTimeout(250);
}
async function layout(page, label) {
  const geometry = await page.evaluate(({shell,stage}) => {
    const box = selector => { const e=document.querySelector(selector); if(!e)return null; const r=e.getBoundingClientRect(); return r.width&&r.height?{left:r.left,right:r.right,top:r.top,bottom:r.bottom}:null; };
    return { width:innerWidth,height:innerHeight,documentWidth:document.documentElement.scrollWidth,bodyWidth:document.body.scrollWidth,shell:box(shell),stage:box(stage) };
  }, {shell,stage});
  assert.ok(geometry.shell && geometry.stage, `${label}: shell and stage must exist`);
  assert.ok(geometry.documentWidth <= geometry.width + 1 && geometry.bodyWidth <= geometry.width + 1, `${label}: horizontal overflow`);
  assert.ok(geometry.stage.left >= -1 && geometry.stage.right <= geometry.width + 1, `${label}: stage outside viewport`);
}
async function assertRoute(page, route) {
  assert.deepEqual(await productRouterState(page), { pathname:route,accountId:previewIds.localAccountId });
}

export async function checkLook({ browser, url, artifacts, look, locale }) {
  const context = await browser.newContext({ locale:locale === "tr" ? "tr-TR":"en-US",viewport:{width:1280,height:800} });
  const page = await context.newPage(), errors=[];
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => { if (message.type() === "error" && /React Router caught|TypeError|ReferenceError/.test(message.text())) errors.push(message.text()); });
  try {
    await boot(page, url, {look,locale}); await page.locator(shell).waitFor(); await assertRoute(page,"/home");
    const origin = page.url();
    await page.locator('[data-scope="home-hero"][data-part="greeting-name"]').getByText("Deniz",{exact:true}).waitFor();
    const order=await page.evaluate(()=>window.__HUB_TEST__.startupOrder());
    assert.ok(order.indexOf("listen")>=0&&order.indexOf("listen")<order.indexOf("get_app_snapshot"),"Listeners must precede the canonical read");
    await page.evaluate(selector=>{window.__shellSmokeNode=document.querySelector(selector);},shell);
    await layout(page,`${look}/${locale}/home`);
    await page.evaluate(()=>Promise.all([document.fonts.load('16px "Monda"',"ÇĞİÖŞÜ çğıöşü"),document.fonts.load('16px "Fira Code"',"ÇĞİÖŞÜ çğıöşü")]));
    assert.equal(await page.evaluate(()=>document.fonts.check('16px "Monda"',"ÇĞİÖŞÜ çğıöşü")&&document.fonts.check('16px "Fira Code"',"ÇĞİÖŞÜ çğıöşü")),true,"Bundled Turkish glyph faces are not ready");
    await page.screenshot({path:path.join(artifacts,`${look}-${locale}-home.png`)});
    if (look === "relay-dark") {
      // The poster skin must preserve the shared narrow-stage action wrapping.
      await page.setViewportSize({width:390,height:844});
      await page.waitForTimeout(300);
      const hero = await page.evaluate(() => {
        const box = part => document.querySelector(`[data-scope="home-hero"][data-part="${part}"]`).getBoundingClientRect().toJSON();
        return {root:box("root"),identity:box("identity"),name:box("greeting-name"),actions:box("actions")};
      });
      assert.ok(hero.identity.width >= hero.name.width, `${locale}: narrow Relay welcome name is squeezed`);
      assert.ok(hero.actions.left >= hero.root.left && hero.actions.right <= hero.root.right, `${locale}: narrow Relay welcome actions escape the card`);
      assert.ok(hero.identity.bottom <= hero.actions.top + 1 || hero.identity.right <= hero.actions.left + 1, `${locale}: narrow Relay welcome actions overlap the identity`);
      await page.screenshot({path:path.join(artifacts,`${look}-${locale}-narrow-home.png`)});
      await page.setViewportSize({width:1280,height:800});
    }
    for(const route of ["/people","/messages/classic",dm,"/spaces",channel,"/activity","/settings/profile"]) {
      await navigate(page,route); await assertRoute(page,route); await layout(page,`${look}/${locale}/${route}`);
      assert.equal(page.url(),origin,"Memory navigation must not alter the WebView URL");
      assert.equal(await page.evaluate(selector=>window.__shellSmokeNode===document.querySelector(selector),shell),true,"Route changes remounted the shell");
      assert.equal(await page.locator('[data-scope="shell"][data-part="route-error-code"]').count(),0,"Route failed to render");
      const content = route === "/messages/classic" ? '[data-scope="messages-chooser"][data-part="root"]'
        : route === channel ? '[data-scope="space-channel"][data-part="root"]'
        : route === "/spaces" ? '[data-scope="spaces-dashboard"][data-part="root"]'
        : route === "/activity" ? '[data-scope="activity-header"][data-part="root"]' : null;
      if(content)await page.locator(content).waitFor();
    }
    await navigate(page,"/home");
    const label=await page.evaluate(()=>window.__HUB_PREVIEW__.t("shell.search.label"));
    const trigger=page.getByRole("button",{name:label,exact:true}); await trigger.click();
    const command=page.getByRole("dialog");await command.waitFor();
    assert.equal(await command.locator('input').evaluate(e=>document.activeElement===e),true,"Command input did not receive focus");
    await page.keyboard.press("Escape");await command.waitFor({state:"hidden"});
    assert.equal(await trigger.evaluate(e=>document.activeElement===e),true,"Command close lost trigger focus");
    await page.setViewportSize({width:720,height:600});await page.waitForTimeout(300);await layout(page,`${look}/${locale}/compact`);
    await page.screenshot({path:path.join(artifacts,`${look}-${locale}-compact.png`)});
    await page.emulateMedia({reducedMotion:"reduce"});await page.waitForFunction(()=>document.documentElement.dataset.hubMotion==="reduced");
    await layout(page,`${look}/${locale}/reduced`);
    await page.emulateMedia({forcedColors:"active"});await layout(page,`${look}/${locale}/forced-colors`);
    assert.deepEqual(errors,[],`${look}/${locale}: page errors`);
  } finally { await context.close(); }
}

export async function checkStates({ browser, url, artifacts }) {
  const context=await browser.newContext({viewport:{width:1280,height:800}}),page=await context.newPage();
  const errors=[];page.on("pageerror",e=>errors.push(e.message));
  try {
    await boot(page,url,{scenario:"startup"});await page.locator('[data-scope="startup"][data-part="loading"]').waitFor();
    assert.equal(await page.locator(shell).count(),0,"Startup exposed product UI before a canonical snapshot");
    await boot(page,url,{scenario:"onboarding"});await page.locator('[data-scope="onboarding-card"][data-step="experience"]').waitFor();
    assert.equal(await page.locator(shell).count(),0,"Onboarding exposed gated product UI");
    await boot(page,url,{scenario:"empty",route:"/spaces"});await page.locator('[data-scope="empty-state"][data-part="root"]').waitFor();
    await boot(page,url,{scenario:"error",route:channel});await page.getByRole("button",{name:await page.evaluate(()=>window.__HUB_PREVIEW__.t("scopedSpaces.retry")),exact:true}).first().waitFor();
    await boot(page,url,{scenario:"voice-connected",route:voice});await page.locator('[data-scope="voice-stage"][data-part="root"]').waitFor();await layout(page,"voice stage");
    await page.screenshot({path:path.join(artifacts,"voice-ready.png")});
    await boot(page,url);await page.locator(shell).waitFor();
    const reads = await page.evaluate(()=>{const t=window.__HUB_TEST__,reads=t.snapshotFetches();t.holdNextSnapshot();t.setProfile("Snapshot race older",100);t.emitStateChanged(100);return reads;});
    await page.waitForFunction(reads=>window.__HUB_TEST__.snapshotFetches()>reads,reads);
    await page.evaluate(()=>{const t=window.__HUB_TEST__;t.setProfile("Snapshot race newest",101);t.emitStateChanged(101);t.releaseNextSnapshot();});
    await page.getByText("Snapshot race newest",{exact:true}).first().waitFor();
    assert.equal(await page.getByText("Snapshot race older",{exact:true}).count(),0,"Stale canonical snapshot won the race");
    await page.evaluate(()=>{document.documentElement.style.zoom="2";});await layout(page,"200% zoom");
    assert.deepEqual(errors,[],"Gate and state transitions raised page errors");
  } finally {await context.close();}
}
