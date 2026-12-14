// Separate from timing runs. These assertions deliberately read geometry.
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { chromium } from "playwright-core";
import { previewIds } from "../preview/index.mjs";

const out = "../../target/perf/surfaces";
await mkdir(out, {recursive:true});
const route = "/spaces/" + previewIds.space("tokyo") + "/channels/" + previewIds.channel("tokyo", "general");
const looks = ["night-dark","horizon-dark","pixel-dark","relay-dark","sky-light",
  "lens-dark","pixel-light","sky-dark","lens-light","terminal-dark"];
const members = '[data-scope=channel-header][data-tool=members] button';

function geometry() {
  const panel = document.querySelector("#hub-shell-context");
  const body = panel?.querySelector("[data-part=context-content]");
  const stage = document.querySelector("[data-scope=shell][data-part=stage]");
  const rect = panel?.getBoundingClientRect();
  const icons = Array.from(body?.querySelectorAll("svg") ?? [], el => el.getBoundingClientRect().height);
  const text = Array.from(body?.querySelectorAll("button,span") ?? [], el => parseFloat(getComputedStyle(el).fontSize));
  return { stage: stage.clientWidth, panel: rect?.width ?? 0, x: rect?.x, glyph: Math.max(0,...icons),
    font: Math.max(0,...text), transform: panel && getComputedStyle(panel).transform,
    inner: body && getComputedStyle(body).transform };
}
function surfaces() {
  const result = {};
  for (const part of ["nav","stage","context"]) {
    const node = document.querySelector('[data-scope=shell][data-part=' + part + ']');
    const style = getComputedStyle(node);
    result[part] = [node.clientWidth,node.clientHeight,style.visibility,style.opacity,style.backgroundColor,style.boxShadow];
  }
  result.look = document.documentElement.className;
  result.material = document.documentElement.dataset.hubMaterial;
  result.panes = Array.from(document.querySelectorAll('[data-scope=world] canvas'))
    .filter(n => n.clientWidth && n.clientHeight)
    .map(n=>[n.dataset.part,n.clientWidth,n.clientHeight,n.width>0 && n.height>0]).sort();
  return result;
}

const browser = await chromium.launch({headless:true});
try {
  const page = await browser.newPage({viewport:{width:1440,height:900}});
  page.on("pageerror",e=>console.error(e));
  const failures = [];
  for (const look of process.argv.slice(2).length ? process.argv.slice(2) : looks) {
    assert.ok(looks.includes(look));
    const query = new URLSearchParams({scenario:"voice-connected",look,route,quality:"full",locale:"en",lock:"set"});
    await page.goto("http://127.0.0.1:"+(process.env.PORT||14938)+"/?"+query,{timeout:90000});
    await page.waitForSelector(members);
    await page.waitForTimeout(1200);
    await page.evaluate(() => window.__HUB_PREVIEW__.ready);
    const initial = await page.evaluate(geometry);
    const cycles = [];
    const settled = () => page.waitForSelector(
      '[data-scope=shell][data-context=docked]:not([data-context-motion]) #hub-shell-context[data-state=open]',
    );
    for (let i=0; i<(look==="horizon-dark" ? 6 : 2); i++) {
      await page.evaluate(() => window.__HUB_PREVIEW__.navigate("/people"));
      await page.waitForTimeout(350);
      await page.evaluate(path => window.__HUB_PREVIEW__.navigate(path),route);
      await page.waitForSelector(members);
      await page.waitForTimeout(550);
      await settled();
      cycles.push(await page.evaluate(geometry));
    }
    await page.locator(members).first().evaluate(el => el.click());
    await page.waitForSelector("#hub-shell-context",{state:"detached"});
    await page.waitForTimeout(200);
    await page.evaluate(() => {
      window.sizes = [];
      const stage = document.querySelector("[data-scope=shell][data-part=stage]");
      window.capture = () => {
        const box = document.querySelector("#hub-shell-context")?.getBoundingClientRect();
        if (box) window.sizes.push([stage.clientWidth,box.x,box.width]);
        window.sample = requestAnimationFrame(window.capture);
      };
      window.capture();
    });
    await page.locator(members).first().evaluate(el => el.click());
    await page.waitForTimeout(900);
    await settled();
    const sizes = await page.evaluate(()=>{cancelAnimationFrame(window.sample);return window.sizes;});
    const before = await page.evaluate(surfaces);
    const checks = [];
    for (const hidden of [false,true]) {
      await page.evaluate(hidden => {
        if (hidden) {
          window.dispatchEvent(new Event("blur"));
          Object.defineProperty(document,"hidden",{configurable:true,value:true});
          Object.defineProperty(document,"visibilityState",{configurable:true,value:"hidden"});
          document.dispatchEvent(new Event("visibilitychange"));
        }
        window.__HUB_PREVIEW__.appLock.outside.lock();
      },hidden);
      await page.waitForSelector("html[data-app-locked]",{state:"attached"});
      await page.waitForTimeout(100);
      await page.evaluate(hidden => {
        if (hidden) {
          delete document.hidden;
          delete document.visibilityState;
          document.dispatchEvent(new Event("visibilitychange"));
          window.dispatchEvent(new Event("focus"));
        }
        window.__HUB_PREVIEW__.appLock.outside.unlock();
      },hidden);
      await page.waitForSelector("html[data-app-locked]",{state:"detached"});
      await page.waitForTimeout(700);
      checks.push(await page.evaluate(surfaces));
    }
    await writeFile(out+"/"+look+".json",JSON.stringify({initial,cycles,sizes,before,checks},null,2));
    try {
      assert.ok(initial.panel>0 && initial.font>0);
      for (const frame of cycles) {
        assert.equal(frame.panel,initial.panel);
        assert.ok(frame.glyph<=Math.max(initial.glyph,64) && frame.font>0 && frame.font<=Math.max(32,initial.font));
        assert.equal(frame.transform,"none");
        assert.equal(frame.inner,"none");
      }
      assert.ok(sizes.length>0);
      // A transient ref detach used to cancel the slide before frame one.
      assert.ok(sizes.some(([,x]) => x > initial.x + 1), "missing drawer entrance");
      assert.ok(Math.abs(sizes.at(-1)[1] - initial.x) < 1, "drawer did not settle");
      for (const [width,x,panel] of sizes) {
        assert.equal(width,initial.stage);
        assert.ok(x>=initial.x-1 && Math.abs(panel-initial.panel)<1);
      }
      for (const check of checks) assert.deepEqual(check,before);
      console.log(look,"passed",sizes.length);
    } catch(error) {
      failures.push(look);
      console.error(look,error.message.slice(0,360));
    }
  }
  assert.deepEqual(failures,[]);
} finally {
  await browser.close();
}
