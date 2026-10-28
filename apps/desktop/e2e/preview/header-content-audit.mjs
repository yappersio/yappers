/** Header containment and maximal horizontal fit, measured from the rendered row. */
export function collectHeaderContent() {
  const header=document.querySelector('header[data-region="banner"]'),issues=[],children=[],fit=[];
  if(!header)return {children,fit,issues:[{kind:'missing-header'}]};
  const shell=header.closest('[data-scope="shell"][data-part="root"]'),scale=shell.getBoundingClientRect().width/shell.clientWidth;
  const visible=n=>!n.closest('[inert],[data-fit-hidden],[data-far]')&&n.checkVisibility({opacityProperty:true,visibilityProperty:true})&&n.getBoundingClientRect().width>.5;
  const rect=n=>{const r=n.getBoundingClientRect();return {left:r.left,right:r.right,top:r.top,bottom:r.bottom,width:r.width,height:r.height};};
  const num=v=>parseFloat(v)||0;
  const selectors=['[data-header-cluster]','[data-header-middle]','[data-region="sysnav"]','[data-region="sysnav"] [data-part="list"]','[data-region="sysnav"] [data-part="entry"]','[data-region="sysnav"] button','[data-region="sysnav"] a[href]','[data-scope="search-pill"][data-part="root"]'];
  for(const parent of header.querySelectorAll(selectors.join(','))){
    if(!visible(parent))continue;const p=rect(parent);
    for(const child of parent.children){
      if(!visible(child)||child.matches('[data-part="indicator"]'))continue;
      const css=getComputedStyle(child);
      // The look's vertical rails intentionally leave the titlebar. Their own rows are audited.
      if(parent.matches('[data-header-middle]')&&['absolute','fixed'].includes(css.position))continue;
      const c=rect(child);
      // Typography reserves transparent vertical ink room, offset by equal negative margins.
      if(child.hasAttribute('data-type')){c.top+=Math.min(num(css.paddingTop),-Math.min(0,num(css.marginTop)))*scale;c.bottom-=Math.min(num(css.paddingBottom),-Math.min(0,num(css.marginBottom)))*scale;}
      const record={parent:parent.dataset.scope||parent.className,child:child.dataset.scope||child.tagName,part:child.dataset.part,frame:p,box:c};children.push(record);
      if(c.left<p.left-.5||c.right>p.right+.5||c.top<p.top-.5||c.bottom>p.bottom+.5)issues.push({kind:'header-child-outside-container',...record});
    }
  }
  const search=header.querySelector('[data-scope="search-pill"][data-part="root"]');
  if(search){
    const css=getComputedStyle(search),right=search.closest('[data-header-cluster="right"]'),captions=right?.querySelector('[data-scope="window-controls"] button');
    // Some looks paint field chrome in a separate world layer, below a transparent button.
    const centre=rect(search),point={x:(centre.left+centre.right)/2,y:(centre.top+centre.bottom)/2};
    for(const pane of document.querySelectorAll('[data-scope="world"][data-part="glass"]:not([data-pane]),[data-part="glass"][data-pane="pills"]')){
      if(!visible(pane))continue;
      const css=getComputedStyle(pane),p=rect(pane),path=css.clipPath.match(/^path\(["'](.*)["']\)$/);
      if(!path)continue;
      const context=document.createElement('canvas').getContext('2d');
      const localScale=pane.offsetWidth?p.width/pane.offsetWidth:1;
      if(context.isPointInPath(new Path2D(path[1]),(point.x-p.left)/localScale,(point.y-p.top)/localScale))issues.push({kind:'search-has-baked-plate',clip:css.clipPath});
    }
    if(search.querySelector('[data-part="placeholder"],[data-part="kbd"],input'))issues.push({kind:'search-field-content'});
    if(css.backgroundImage!=='none'||css.boxShadow!=='none'||num(css.borderTopWidth)>0||(!search.matches(':hover,:focus-visible')&&css.backgroundColor!=='rgba(0, 0, 0, 0)'))issues.push({kind:'search-has-chrome'});
    for(const pseudo of ['::before','::after'])if(getComputedStyle(search,pseudo).content!=='none')issues.push({kind:'search-pseudo-chrome',pseudo});
    if(num(css.marginRight)!==0)issues.push({kind:'search-extra-margin'});
    if(captions){const gap=(rect(captions).left-rect(search).right)/scale,small=num(getComputedStyle(right).columnGap);if(Math.abs(gap-small)>.5)issues.push({kind:'search-caption-gap',gap,small});const a=rect(search),b=rect(captions);const offset=Math.abs((a.top+a.bottom-b.top-b.bottom)/2/scale);if(offset>1)issues.push({kind:'search-caption-centre',offset});}
  }
  const nav=header.querySelector('[data-region="sysnav"][data-fit-axis="horizontal"]');
  if(nav){
    const list=nav.querySelector('[data-part="list"]'),nc=getComputedStyle(nav),lc=getComputedStyle(list),gap=num(lc.columnGap);
    const entries=[...list.children].filter(n=>n.dataset.destination&&getComputedStyle(n).display!=='none');
    const width=n=>rect(n).width/scale+(n.dataset.destination==='overflow'?0:num(getComputedStyle(n).marginLeft)+num(getComputedStyle(n).marginRight));
    const hidden=entries.filter(n=>n.dataset.destination!=='overflow'&&n.hasAttribute('data-fit-hidden'));
    const shown=entries.filter(n=>n.dataset.destination!=='overflow'&&!n.hasAttribute('data-fit-hidden'));
    const trigger=entries.find(n=>n.dataset.destination==='overflow');
    const dock=header.querySelector('[data-region="switcher"]');let yieldWidth=0;
    if(dock&&!['absolute','fixed'].includes(getComputedStyle(dock).position))yieldWidth=Math.max(0,rect(dock).width/scale-num(getComputedStyle(dock).getPropertyValue('--hub-header-dock-min')));
    const budget=rect(nav).width/scale-num(nc.paddingLeft)-num(nc.paddingRight)-num(nc.borderLeftWidth)-num(nc.borderRightWidth)-num(lc.paddingLeft)-num(lc.paddingRight)-num(lc.borderLeftWidth)-num(lc.borderRightWidth)+yieldWidth;
    const priority=['home','messages','people','activity','workspaces','spaces','devices','settings'];
    const next=hidden.sort((a,b)=>priority.indexOf(a.dataset.destination)-priority.indexOf(b.dataset.destination))[0];
    if(next&&trigger){
      const total=shown.reduce((s,n)=>s+width(n),0)+width(next)+(hidden.length>1?width(trigger):0)+Math.max(0,shown.length+Number(hidden.length>1))*gap;
      const rawGap=search?(rect(search).left-rect(trigger).right)/scale:0;
      const boundaryGap=num(getComputedStyle(header).columnGap);
      const freeAfter=rawGap-boundaryGap;
      const record={next:next.dataset.destination,nextWidth:width(next),budget,withNext:total,rawGap,availableGap:freeAfter,triggerWidth:width(trigger),yieldWidth};fit.push(record);
      for(const item of hidden){
        const candidate=shown.reduce((s,n)=>s+width(n),0)+width(item)+(hidden.length>1?width(trigger):0)+Math.max(0,shown.length+Number(hidden.length>1))*gap;
        if(candidate<=budget+.1)issues.push({kind:'nav-hides-fitting-item',...record,next:item.dataset.destination,withNext:candidate});
      }
      if(rawGap>=width(next)+.1)issues.push({kind:'nav-unused-gap',...record});
      // Subtract the mandatory look gap: it is separation, not room an item can occupy.
      if(freeAfter>=width(next)+gap+.1)issues.push({kind:'nav-unused-gap',...record});
    }
  }
  return {children,fit,issues};
}
