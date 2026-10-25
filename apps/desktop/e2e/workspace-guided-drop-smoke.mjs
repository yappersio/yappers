// The user's right-top → left-bottom gesture, visible intent, seam ownership, and safe fallback.
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { waitForMotionLockFree } from "./preview/motion.mjs";

const look = process.argv.find(arg => arg.startsWith("--look="))?.slice(7) ?? "night-dark";
const cases = (process.argv.find(arg => arg.startsWith("--case="))?.slice(7) ?? "below,swap,invalid,seam").split(",");
const output = path.resolve("../../target/workspace-guided-drop", look, cases.join("-"));
await mkdir(output,{recursive:true}); await waitForMotionLockFree();
const browser = await chromium.launch({ executablePath:"C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",headless:true });
const page = await browser.newPage({viewport:{width:1180,height:900}}), checks=[], errors=[];
page.on("pageerror",e=>errors.push(e.message));
const check=(name,pass)=>{ checks.push({name,pass:Boolean(pass)}); if(!pass)throw new Error(name); };
const box=id=>page.locator(`[data-workspace-window="${id}"]`).boundingBox();
const settle=()=>page.waitForTimeout(350);
const near=(a,b)=>Math.abs(a-b)<1.5;
const state=()=>page.evaluate(key=>{const d=JSON.parse(localStorage.getItem(key));return d.workspaces[d.activeWorkspaceId];},`hub.workspaces.v1.${encodeURIComponent(previewIds.localAccountId)}`);
async function reset(){await page.goto(`http://127.0.0.1:1460/?scenario=workspaces-three&look=${look}&locale=tr`);await page.locator('[data-destination="workspaces"] a').click();await page.locator('[data-workspace-window="window-3"]').waitFor();await settle();}
async function drag(id,point){const h=await page.locator(`[data-workspace-grip="${id}"]`).boundingBox();await page.mouse.move(h.x+70,h.y+h.height/2);await page.mouse.down();await page.mouse.move(point.x,point.y,{steps:14});await settle();}
async function drop(){await page.mouse.up();await settle();}
const guide=()=>page.locator(".workspace-drop-guide");

try{
  if(cases.includes("below")){
    await reset();const general=await box("window-1"),stage=await page.locator(".workspace-stage").boundingBox();
    await drag("window-2",{x:general.x+general.width*.2,y:general.y+general.height*.65});
    check("Lower body means below, even near the left side of a tall pane",await guide().getAttribute("data-drop-edge")==="bottom"&&await guide().getAttribute("data-drop-kind")==="window");
    check("The guide names the exact drop action and destination",(await guide().textContent()).includes("Altına yerleştir")&&(await guide().textContent()).includes("general"));
    const first=await page.locator(".workspace-drop-guide-destination").boundingBox();
    check("Guide does not intercept pointer input",await guide().evaluate(e=>getComputedStyle(e).pointerEvents)==="none");
    check("The live dragged pane stays above its guide wash while the label remains legible",await page.evaluate(()=>{
      const layer=selector=>Number(getComputedStyle(document.querySelector(selector)).zIndex);
      return layer(".workspace-window.is-moving")>layer(".workspace-drop-guide-destination")&&layer(".workspace-drop-guide-label")>layer(".workspace-window.is-moving");
    }));
    await page.screenshot({path:path.join(output,"below-guide.png")});
    await page.mouse.move(general.x+general.width*.24,general.y+general.height*.68);await settle();
    check("The below intent stays stable while the target visibly shrinks",await guide().getAttribute("data-drop-edge")==="bottom");
    await drop();const aiko=await box("window-2"),left=await box("window-1"),lounge=await box("window-3");
    check("Release commits exactly the highlighted landing rectangle",["x","y","width","height"].every(k=>near(aiko[k],first[k])));
    check("Aiko lands below General while Lounge fills the other column",near(aiko.x,left.x)&&near(aiko.width,left.width)&&aiko.y>=left.y+left.height-1.5&&near(lounge.height,stage.height)&&lounge.x>=left.x+left.width-1.5);
    check("All source identities stay visible and the guide disappears",await page.locator("[data-workspace-window]").count()===3&&await guide().count()===0&&Object.keys((await state()).floating).length===0);
    await page.screenshot({path:path.join(output,"below-settled.png")});
  }
  if(cases.includes("swap")){
    await reset();const original=await box("window-1");
    await drag("window-2",{x:original.x+original.width/2,y:original.y+original.height/2});
    check("The small explicit center target still offers Swap",await guide().getAttribute("data-drop-edge")==="center"&&(await guide().textContent()).includes("Yer değiştir"));
    await drop();const moved=await box("window-2");
    check("Center drop swaps into the original target slot",["x","y","width","height"].every(k=>near(moved[k],original[k])));
  }
  if(cases.includes("invalid")){
    await reset();const original=await state(),aiko=await box("window-2");
    await drag("window-2",{x:aiko.x+90,y:aiko.y+100});
    check("An unrecognized tile drop has no misleading guide",await guide().count()===0);
    await drop();const after=await state();
    check("An unrecognized drop restores tiles instead of silently floating",JSON.stringify(after.root)===JSON.stringify(original.root)&&Object.keys(after.floating).length===0);
  }
  if(cases.includes("seam")){
    await reset();
    const geometry=await page.evaluate(()=>{
      const nav=document.querySelector('[data-scope="shell"][data-part="nav"]')?.getBoundingClientRect();
      const route=document.querySelector(".workspace-route").getBoundingClientRect(),stage=document.querySelector(".workspace-stage").getBoundingClientRect();
      const pane=document.querySelector('[data-workspace-window="window-1"]').getBoundingClientRect();
      const x=route.left+(stage.left-route.left)/2,y=stage.top+stage.height*.4;
      return{nav:nav?.toJSON(),route:route.toJSON(),stage:stage.toJSON(),pane:pane.toJSON(),point:{x,y},owned:document.elementFromPoint(x,y)?.closest(".workspace-route")!==null};
    });
    check("Workspace panes align with the navigation panel top",near(geometry.pane.y,geometry.nav.y));
    check("The former sidebar gap is owned by Workspace padding",near(geometry.route.left,geometry.nav.right)&&geometry.owned);
    if(geometry.stage.left>geometry.route.left+1){
      await page.mouse.click(geometry.point.x,geometry.point.y,{button:"right"});
      await page.getByRole("menuitem",{name:"Pencere ekle",exact:true}).waitFor();
      check("Right click works in the owned left seam",true);await page.keyboard.press("Escape");
      await drag("window-2",geometry.point);
      check("The owned seam advertises a full left-column drop",await guide().getAttribute("data-drop-kind")==="outer"&&await guide().getAttribute("data-drop-edge")==="left");
      await drop();const aiko=await box("window-2");
      check("Dropping in the seam creates the indicated full-height column",near(aiko.x,geometry.stage.x)&&near(aiko.height,geometry.stage.height));
    }
    await page.screenshot({path:path.join(output,"alignment-and-seam.png")});
  }
  if(cases.includes("empty")){
    await reset();await page.locator(".workspace-slots button").nth(8).click();await settle();
    const source=await page.locator(".workspace-nav .workspace-source-row").getByText("Aiko Tanaka",{exact:true}).boundingBox();
    const stage=await page.locator(".workspace-stage").boundingBox();
    await page.mouse.move(source.x+source.width/2,source.y+source.height/2);await page.mouse.down();
    await page.mouse.move(stage.x+stage.width/2,stage.y+stage.height/2,{steps:14});await settle();await drop();
    const after=await state(),ids=Object.keys(after.windows),pane=await box(ids[0]);
    check("Dragging a first source into an empty slot creates a tile",ids.length===1&&Object.keys(after.floating).length===0&&["x","y","width","height"].every(k=>near(pane[k],stage[k])));
  }
  check("No JavaScript errors",errors.length===0);console.log(JSON.stringify({look,cases,passed:checks.length}));
}catch(error){errors.push(String(error));console.error(error);process.exitCode=1;await page.screenshot({path:path.join(output,"failure.png")});}
finally{await writeFile(path.join(output,"checks.json"),JSON.stringify({checks,errors},null,2));await browser.close();}
