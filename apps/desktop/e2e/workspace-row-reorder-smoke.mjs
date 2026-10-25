// Same-column up/down symmetry with real pointer input and the user's compact proportions.
import { chromium } from "playwright-core";
import { mkdir,writeFile } from "node:fs/promises";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { waitForMotionLockFree } from "./preview/motion.mjs";
const label=process.argv.find(a=>a.startsWith("--label="))?.slice(8)??"baseline";
const output=path.resolve("../../target/workspace-row-reorder",label);await mkdir(output,{recursive:true});await waitForMotionLockFree();
const browser=await chromium.launch({executablePath:"C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",headless:true});
const page=await browser.newPage({viewport:{width:1250,height:830},deviceScaleFactor:1.25}),checks=[],frames=[],errors=[];
page.on("pageerror",e=>errors.push(e.message));
const check=(name,pass)=>{checks.push({name,pass:Boolean(pass)});if(!pass)throw Error(name);};
const box=id=>page.locator(`[data-workspace-window="${id}"]`).boundingBox();
const settle=()=>page.waitForTimeout(350);
const snapshot=()=>page.evaluate(key=>{const d=JSON.parse(localStorage.getItem(key));return d.workspaces[d.activeWorkspaceId];},`hub.workspaces.v1.${encodeURIComponent(previewIds.localAccountId)}`);
async function drag(id,destination,name){
 const h=await page.locator(`[data-workspace-grip="${id}"]`).boundingBox(),from={x:h.x+70,y:h.y+h.height/2};
 await page.mouse.move(from.x,from.y);await page.mouse.down();
 for(let i=1;i<=30;i++){
  const point={x:from.x+(destination.x-from.x)*i/30,y:from.y+(destination.y-from.y)*i/30};
  await page.mouse.move(point.x,point.y);await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(resolve)));
  frames.push({name,point,...await page.evaluate(()=>({guide:document.querySelector(".workspace-drop-guide")?.getAttribute("data-drop-edge"),label:document.querySelector(".workspace-drop-guide")?.textContent,panes:[...document.querySelectorAll("[data-workspace-window]")].map(e=>({id:e.dataset.workspaceWindow,rect:e.getBoundingClientRect().toJSON()}))}))});
 }
 await settle();
 const liftedHeader=await page.locator(`[data-workspace-grip="${id}"]`).boundingBox();
 check(`${name}: the grip stays under the pointer at the stage edge`,Math.abs(liftedHeader.y+liftedHeader.height/2-destination.y)<1.5);
 await page.screenshot({path:path.join(output,name+"-guide.png")});
 await page.mouse.up();await settle();
 await page.screenshot({path:path.join(output,name+"-settled.png")});
}
try{
 await page.goto("http://127.0.0.1:1460/?scenario=workspaces-three&look=night-dark&locale=tr");
 await page.locator('[data-destination="workspaces"] a').click();await page.locator('[data-workspace-window="window-3"]').waitFor();await settle();
 const stage=await page.locator(".workspace-stage").boundingBox(),seam=await page.locator(".workspace-separator.is-x").boundingBox();
 await page.mouse.move(seam.x+5,seam.y+seam.height/2);await page.mouse.down();await page.mouse.move(stage.x+stage.width/3,seam.y+seam.height/2,{steps:10});await page.mouse.up();await settle();
 const upper=await box("window-2");
 await drag("window-3",{x:upper.x+70,y:upper.y+upper.height*.2},"bottom-to-top");
 check("The lower Lounge moves above Aiko",(await box("window-3")).y<(await box("window-2")).y);
 const lower=await box("window-2");
 await drag("window-3",{x:lower.x+70,y:lower.y+lower.height*.8},"top-to-bottom");
 check("The upper Lounge moves below Aiko",(await box("window-3")).y>(await box("window-2")).y);
 check("Both moves preserve the other column and do not float panes",await page.locator("[data-workspace-window]").count()===3&&Object.keys((await snapshot()).floating).length===0);
 check("No JavaScript errors",errors.length===0);console.log(JSON.stringify({passed:checks.length,frames:frames.length}));
}catch(error){errors.push(String(error));console.error(error);process.exitCode=1;}
finally{await writeFile(path.join(output,"checks.json"),JSON.stringify({checks,errors},null,2));await writeFile(path.join(output,"frames.json"),JSON.stringify(frames,null,2));await browser.close();}
