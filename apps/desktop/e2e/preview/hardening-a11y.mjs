import { chromium } from 'playwright-core';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { previewIds } from './index.mjs';

const out = 'e2e/preview/out/hardening-2026-10-08/a11y';
const looks = ['sky-light','sky-dark','night-dark','lens-light','lens-dark',
  'horizon-dark','pixel-light','pixel-dark','relay-dark'];
const arg = (name, fallback) => process.argv.find(a => a.startsWith(`--${name}=`))?.split('=')[1] ?? fallback;
const selectedLooks = arg('look','all') === 'all' ? looks : arg('look','all').split(',');
const modes = arg('mode','all') === 'all' ? ['forced','reduced'] : arg('mode','all').split(',');
const browser = await chromium.launch({
  executablePath: 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', headless: true,
});
await mkdir(out, { recursive: true });
const prior = await readFile(`${out}/results.json`,'utf8').then(JSON.parse).catch(()=>[]);
const rows = prior.filter(row=>!row.failure);
const routes = {
  home: '/home', people: '/people', settings: '/settings/profile',
  dm: `/messages/classic/${previewIds.account('aiko')}`,
  chat: `/spaces/${previewIds.space('tokyo')}/channels/${previewIds.channel('tokyo','general')}`,
  voice: `/spaces/${previewIds.space('tokyo')}/channels/${previewIds.channel('tokyo','lounge')}`,
  attachment: `/messages/classic/${previewIds.account('kenji')}`,
};

async function run(look,locale,width,mode) {
  const height = width === 1440 ? 900 : 720;
  const context = await browser.newContext({ viewport:{width,height},
    locale:locale === 'en' ? 'en-US' : 'tr-TR', reducedMotion:'reduce',
    forcedColors:mode === 'forced' ? 'active' : 'none' });
  const page = await context.newPage(); page.setDefaultTimeout(12000);
  const key = `${look}-${locale}-${width}-${mode}`;
  const row = {key,look,locale,width,mode,errors:[],flows:{}};
  page.on('pageerror', error => row.errors.push(error.message));
  const open = async (route,scenario='default') => {
    const q = new URLSearchParams({scenario,look,locale,quality:'full',run:'none'});
    if (route) q.set('route',route);
    await page.goto(`http://127.0.0.1:5174/?${q}`);
    await page.waitForFunction(() => typeof window.__HUB_PREVIEW__?.t === 'function');
    await page.evaluate(() => window.__HUB_PREVIEW__.ready);
    await page.waitForFunction(() => !document.querySelector('[data-appearance-loading]'));
    await page.waitForTimeout(600);
  };
  const t = k => page.evaluate(k => window.__HUB_PREVIEW__.t(k),k);
  const active = () => page.evaluate(() => {
    const e = document.activeElement; const s = e ? getComputedStyle(e) : null;
    const a = e ? getComputedStyle(e,'::after') : null;
    return {tag:e?.tagName,role:e?.getAttribute('role'),text:e?.textContent?.slice(0,120),
      label:e?.getAttribute('aria-label'),scope:e?.getAttribute('data-scope'),
      focusVisible:e?.matches(':focus-visible'),outline:s?.outline,
      afterOutline:a?.outline,afterShadow:a?.boxShadow,inert:!!e?.closest('[inert]')};
  });
  const inspect = async () => {
    const named = [];
    for (const role of ['button','link','textbox','combobox','checkbox','switch']) {
      const empty = page.getByRole(role,{name:'',exact:true});
      if(await empty.count()) named.push({role,elements:await empty.evaluateAll(es=>
        es.map(e=>e.outerHTML.slice(0,500)))});
    }
    const dom = await page.evaluate(() => {
      const visible = e => e.getClientRects().length > 0 && !e.closest('[inert]');
      const references=[];
      for(const e of document.querySelectorAll('[aria-labelledby],[aria-describedby]')) {
        if(!visible(e))continue;
        for(const attr of ['aria-labelledby','aria-describedby'])for(const id of (e.getAttribute(attr)??'').split(/\s+/))
          if(id && !document.getElementById(id))references.push({attr,id,html:e.outerHTML.slice(0,300)});
      }
      const animations=document.getAnimations().filter(a=>a.playState==='running')
        .filter(a=>a.effect?.target instanceof Element && visible(a.effect.target))
        .map(a=>({scope:a.effect.target.getAttribute('data-scope'),
          name:a.animationName??null,timing:a.effect.getTiming(),
          properties:[...new Set(a.effect.getKeyframes().flatMap(f=>Object.keys(f)))]}));
      return {references,animations,motion:document.documentElement.dataset.hubMotion,
        material:document.documentElement.dataset.hubMaterial,
        forced:matchMedia('(forced-colors: active)').matches};
    });
    return {unnamed:named,...dom};
  };
  const capture = async name => {await page.waitForTimeout(200);
    await page.screenshot({path:`${out}/${key}-${name}.png`});};
  try {
    for(const [name,route] of Object.entries(routes)) {
      await open(route,name==='voice'?'voice-connected':'default');
      const flow=await inspect();flow.tabs=[];
      for(let i=0;i<8;i++){await page.keyboard.press('Tab');flow.tabs.push(await active());}
      if(name==='people'||name==='chat') {
        await page.keyboard.press('Control+f');flow.searchFocus=await active();
        await page.keyboard.press('Escape');
      }
      if(name==='dm') {
        const message=page.locator('[data-scope=message-row][data-part=row]').first();
        await message.focus();await page.keyboard.press('Shift+F10');
        flow.menuCount=await page.getByRole('menu').count();
        await page.keyboard.press('ArrowDown');flow.menuFocus=await active();
        await page.keyboard.press('Escape');await page.waitForTimeout(300);
        flow.menuRestored=await message.evaluate(e=>e===document.activeElement);
      }
      if(name==='voice') {
        const mute=page.locator('[data-voice-part=panel-mute]').first();
        flow.beforeMute=await mute.getAttribute('aria-pressed');
        await page.keyboard.press('Control+Shift+m');await page.waitForTimeout(150);
        flow.afterMute=await mute.getAttribute('aria-pressed');
        await page.keyboard.press('Control+Shift+m');await page.waitForTimeout(150);
        flow.muteRestored=await mute.getAttribute('aria-pressed')===flow.beforeMute;
      }
      if(name==='attachment') {
        const opener=page.locator('[data-scope=space-attachment][data-part=open]').first();
        await opener.focus();await page.keyboard.press('Enter');
        await page.getByRole('dialog').waitFor();await page.waitForTimeout(400);
        flow.viewer=await inspect();flow.viewerInitial=await active();
        flow.viewerTabEscapes=[];
        for(let i=0;i<12;i++){await page.keyboard.press('Tab');
          if(!await page.evaluate(()=>document.querySelector('[role=dialog]')?.contains(document.activeElement)))
            flow.viewerTabEscapes.push(i);}
        await capture('attachment-viewer');await page.keyboard.press('Escape');
        await page.waitForTimeout(400);flow.viewerRestored=await opener.evaluate(e=>e===document.activeElement);
      }
      await capture(name);row.flows[name]=flow;
    }
    await open('/home');await page.keyboard.press('Control+k');
    await page.getByRole('combobox').waitFor();
    row.command={initial:await active()};
    await page.keyboard.press('ArrowDown');
    row.command.activeDescendant=await page.getByRole('combobox').getAttribute('aria-activedescendant');
    await page.keyboard.press('Escape');await page.waitForTimeout(350);
    row.command.after=await active();await page.keyboard.press('Control+k');
    await capture('command');await page.keyboard.press('Escape');await page.waitForTimeout(350);

    await open('/settings/appearance');
    const reset=page.getByRole('button',{name:await t('settings.resetAppearance'),exact:true});
    row.dialog={tabsToOpener:0};
    for(let i=0;i<80;i++) {await page.keyboard.press('Tab');row.dialog.tabsToOpener=i+1;
      if(await reset.evaluate(e=>e===document.activeElement))break;}
    row.dialog.openerReached=await reset.evaluate(e=>e===document.activeElement);
    await page.keyboard.press('Enter');await page.getByRole('alertdialog').waitFor();
    row.dialog.initial=await active();row.dialog.tabEscapes=[];
    for(let i=0;i<16;i++) {await page.keyboard.press(i<8?'Tab':'Shift+Tab');
      if(!await page.evaluate(()=>document.querySelector('[role=alertdialog]')?.contains(document.activeElement)))
        row.dialog.tabEscapes.push(i);}
    await capture('confirm');await page.keyboard.press('Escape');await page.waitForTimeout(400);
    row.dialog.restored=await reset.evaluate(e=>e===document.activeElement);

    await open(null,'onboarding');row.onboarding=await inspect();
    await capture('onboarding-appearance');
    const radios=page.getByRole('radio');row.onboarding.radioCount=await radios.count();
    if(await radios.count()){await radios.first().focus();await page.keyboard.press('ArrowRight');
      row.onboarding.arrowFocus=await active();}
  } catch(error){row.failure=String(error);await capture('failure').catch(()=>{});}
  rows.push(row);await context.close();
  console.log(key,JSON.stringify({failure:row.failure,errors:row.errors,
    unnamed:Object.entries(row.flows).filter(([,f])=>f.unnamed.length).map(([n,f])=>[n,f.unnamed]),
    references:Object.entries(row.flows).filter(([,f])=>f.references.length).map(([n,f])=>[n,f.references]),
    dialog:row.dialog}));
  await writeFile(`${out}/results.json`,JSON.stringify(rows,null,2));
}
const done=new Set(rows.map(row=>row.key));
const tasks=selectedLooks.flatMap(look=>['en','tr'].flatMap(locale=>[1440,1024]
  .flatMap(width=>modes.map(mode=>[look,locale,width,mode]))))
  .filter(([look,locale,width,mode])=>!done.has(`${look}-${locale}-${width}-${mode}`));
for(let i=0;i<tasks.length;i+=2)await Promise.all(tasks.slice(i,i+2).map(args=>run(...args)));
await browser.close();
