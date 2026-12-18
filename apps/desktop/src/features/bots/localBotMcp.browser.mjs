// From apps/desktop run node src/features/bots/localBotMcp.browser.mjs
// Exercise the real panel, editor and confirmation queue with a scripted Tauri boundary.
import assert from "node:assert/strict";
import { chromium } from "playwright-core";
import { createServer } from "vite";

const fixture = `
  import { createElement as h } from "react";
  import { createRoot } from "react-dom/client";
  import { canonicalStore } from "/src/state/canonical/canonicalStore";
  import { I18nProvider } from "/src/i18n/I18nProvider";
  import { ConfirmHost } from "/src/shared/ui/overlay/ConfirmHost";
  import { toast } from "/src/shared/ui/overlay/toast";
  import { LocalBotsSection } from "/src/features/bots/LocalBotsSection";
  import { LocalBotAiPanel } from "/src/features/bots/LocalBotAiPanel";
  import { MCP_GRANT_KEYS } from "/src/bridge/localBotMcpBridge";
  const account = "aa".repeat(32);
  canonicalStore.getState().acceptSnapshot({revision: 1, account: {state:"ready", accountId:account, contacts:[]}});
  const off = { include: [], exclude: [] };
  const status = {
    enabled: true, account, tokenCreatedAtMs: 1, approvals: [], badge: true,
    url: "http://127.0.0.1:1234", listener: {state: "listening", port:1234},
    settings: {
      history_days: 7, all_channels:false, extra_channels:[], approval_destructive:true,
      wake_mentions_only:true, file_folders:[], create_yapp_ask_first:true,
      grants: Object.fromEntries(MCP_GRANT_KEYS.map(key => [key, off])),
    },
    ownerPolicy: {read:off, reply:off, historyDays:7, replyAskFirst:true, myYapps:false},
  };
  const test = window.fxc = { status, stops:0, saves:[], notices:[] };
  toast.show = options => test.notices.push(options.title);
  const interval = window.setInterval;
  window.setInterval = (fn, ms, ...args) => {
    if (ms === 5000) { test.poll = fn; return 0; }
    return interval(fn, ms, ...args);
  };
  window.__TAURI_INTERNALS__ = {invoke: async (command, args) => {
    switch (command) {
      case "local_bot_list": return {bots:[{name:"test", status:null}]};
      case "local_bot_mcp_status": {
        const result = structuredClone(status);
        if (test.delay) {
          test.delay = false;
          await new Promise(resolve => { test.release = resolve; });
        }
        return result;
      }
      case "local_bot_mcp_audit": return {entries:[]};
      case "local_bot_mcp_directory": return {friends:[], spaces:[]};
      case "local_bot_mcp_set": test.saves.push(args.switches); return null;
      case "local_bot_mcp_rotate":
        status.tokenCreatedAtMs++;
        return {token:"TEST-KEY", tokenCreatedAtMs:status.tokenCreatedAtMs, listener:status.listener, url:status.url};
      case "ai_stop_everywhere":
        test.stops++;
        if (test.stops === 1) return {stopped:["one"],failed:[{bot:"two",code:"internal"}]};
        if (test.stops === 2) return {stopped:["one"],failed:[{bot:"",code:"inventory"}]};
        return {stopped:["one","two"],failed:[]};
    }
  }};
  createRoot(document.querySelector("#root")).render(
    h(I18nProvider, {initialPreference:"en",systemLanguages:["en"]},
      h(LocalBotsSection, {hasRooms:true,onJoin:()=>{}}), h(LocalBotAiPanel, {name:"test"}), h(ConfirmHost))
  );
`;

const server = await createServer({ server: { host: "127.0.0.1", port: 0 }, logLevel:"error" });
let browser;
try {
  await server.listen();
  browser = await chromium.launch({ headless: true });
  const html = await server.transformIndexHtml("/fxc.html",
    `<html><body><div id="root"></div><script type="module">${fixture}</script></body></html>`);
  for (const width of [1280, 390]) {
    const page = await browser.newPage({ viewport:{width,height:820}, reducedMotion:"reduce" });
    page.setDefaultTimeout(10000);
    page.on("pageerror", error => console.error(error.message));
    await page.route("**/fxc.html", route => route.fulfill({contentType:"text/html",body:html}));
    await page.goto(server.resolvedUrls.local[0] + "fxc.html");
    const stop = page.getByRole("button", {name:"Stop AI everywhere", exact:true});
    const confirm = page.getByRole("alertdialog");
    const submit = confirm.getByRole("button", {name:"Stop AI everywhere", exact:true});
    await stop.click();
    await confirm.getByRole("button", {name:"Cancel"}).press("Enter");
    await confirm.waitFor({state:"hidden"});
    assert.equal(await page.evaluate(() => window.fxc.stops), 0);
    await stop.click();
    await submit.click();
    await confirm.getByText(/Could not finish turning off AI for two/).waitFor();
    assert.deepEqual(await page.evaluate(() => window.fxc.notices), []);
    await submit.click();
    await confirm.getByText(/Some bots could not be checked/).waitFor();
    assert.deepEqual(await page.evaluate(() => window.fxc.notices), []);
    await submit.press("Enter");
    await confirm.waitFor({state:"hidden"});
    assert.deepEqual(await page.evaluate(() => window.fxc.notices), ["AI is off for every bot."]);
    console.log(width, "Stop cancellation, failure and retry passed");

    await page.evaluate(() => {
      window.fxc.status.settings.file_folders = ["/TEST/stale-poll"];
      window.fxc.delay = true;
      window.fxc.poll();
      window.fxc.status.settings.file_folders = [];
    });
    await page.getByRole("button", {name:"New key"}).click();
    const key = page.locator('input[value="TEST-KEY"]');
    await key.waitFor();
    await page.evaluate(async () => {
      window.fxc.release();
      await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
    assert.equal(await page.getByText("/TEST/stale-poll").count(), 0);
    await page.evaluate(async () => {
      window.fxc.status.ownerPolicy.read = {include: [{kind:"all_dms"}], exclude:[]};
      window.fxc.poll();
      await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
    await page.getByText("Read my private messages", {exact:true}).locator("..").getByRole("button", {name:"Edit"}).click();
    const save = page.getByRole("dialog").getByRole("button", {name:"Save", exact:true});
    await save.waitFor();
    await page.evaluate(async () => {
      window.fxc.status.tokenCreatedAtMs++;
      window.fxc.status.ownerPolicy.read = {include: [], exclude:[]};
      window.fxc.poll();
      await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
    if (await save.isVisible()) await save.click();
    assert.deepEqual(await page.evaluate(() => window.fxc.saves), [], "a stale draft was submitted for a replacement key");
    await save.waitFor({state:"hidden"});
    await key.waitFor({state:"hidden"});
    assert.equal(await page.getByText(/Bearer TEST-KEY/).count(), 0);
    console.log(width, "rotation discarded draft and snippets");
    await page.close();
  }
} finally {
  await browser?.close();
  await server.close();
}
