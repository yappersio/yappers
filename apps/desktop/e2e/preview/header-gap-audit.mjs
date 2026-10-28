/** Page-side checks for the owner order: left edge, flexible middle, search + captions. */
export function collectHeaderGaps() {
  const header = document.querySelector('header[data-region="banner"]');
  if (!header) return { gaps: [], issues: [{kind:'missing-header'}] };
  const shell = header.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  const css = getComputedStyle(header);
  const token = parseFloat(css.getPropertyValue('--hub-header-gap')) || parseFloat(css.columnGap) || 8;
  const visible = node => node && !node.closest('[inert],[data-fit-hidden],[data-far]') &&
    node.checkVisibility({opacityProperty:true,visibilityProperty:true}) && node.getBoundingClientRect().width > .5;
  const box = node => { const r=node.getBoundingClientRect();return {name:node.getAttribute('aria-label')||node.dataset.part||node.textContent.trim(),left:r.left,right:r.right,top:r.top,bottom:r.bottom,width:r.width}; };
  const brand=header.querySelector('[data-header-cluster="left"]');
  const middle=header.querySelector('[data-header-middle]');
  const right=header.querySelector('[data-header-cluster="right"]');
  const search=header.querySelector('[data-shell-part="search"]');
  const issues=[],gaps=[];
  const gap=(cluster,a,b)=>{const value=Number(((b.left-a.right)/scale).toFixed(2));gaps.push({cluster,from:a.name,to:b.name,gap:value,token,limit:token+4});return value;};
  const adjacent=(cluster,nodes)=>{const row=nodes.filter(visible).map(box).sort((a,b)=>a.left-b.left);for(let i=1;i<row.length;i++)gap(cluster,row[i-1],row[i]);};
  if(!brand||!middle||!right||!search) return {gaps,issues:[{kind:'missing-header-region'}]};
  if(header.querySelector('[data-header-space]'))issues.push({kind:'detached-flexible-spacer'});
  if(!(brand.compareDocumentPosition(middle)&Node.DOCUMENT_POSITION_FOLLOWING)||!(middle.compareDocumentPosition(right)&Node.DOCUMENT_POSITION_FOLLOWING))issues.push({kind:'header-dom-order'});
  const b=box(brand),m=box(middle),r=box(right),s=box(search),h=box(header);
  adjacent('left-edge',[...brand.querySelectorAll('[data-shell-part="drawer-toggle"],[data-scope="shell"][data-part="wordmark"]')]);
  adjacent('right-edge',[search,...right.querySelectorAll('[data-scope="window-controls"] button')]);
  const start=gap('middle-start',b,m),end=gap('middle-end',m,s);
  if(Math.abs(start-token)>4||Math.abs(end-token)>4)issues.push({kind:'middle-boundary-gap',start,end,token});
  const children=[...middle.querySelectorAll('a[href],button')].filter(visible).map(node=>({node,...box(node)})).filter(c=>c.top<h.bottom&&c.bottom>h.top);
  // Scroll-clipped entries do not define the start of the visible dock.
  const first=children.filter(c=>{const clip=c.node.closest('[data-scroller]')?.getBoundingClientRect();return !clip||c.right>clip.left&&c.left<clip.right;}).sort((a,b)=>a.left-b.left)[0];
  const arc = dockIsArc();
  function dockIsArc() { return !!middle.closest('[data-layout="horizon"]'); }
  if (first && !arc) {
    // The brand's decorative rule is a real middle item, not a spacer.
    const divider = middle.querySelector('[data-scope="sky-bar"], [data-scope="night-route"]');
    const edge = divider && visible(divider) ? box(divider) : first;
    const lead = gap('logo-to-content', b, edge);
    if (lead < -.5) issues.push({kind: 'middle-before-logo'});
  }
  const nav=middle.querySelector('[data-region="sysnav"][data-fit-axis="horizontal"]');
  if(nav&&box(nav).right>s.left+.5)issues.push({kind:'search-before-nav'});
  const dock=middle.querySelector('[data-region="switcher"]');
  if(nav&&dock&&getComputedStyle(dock).position!=='absolute'&&!(dock.compareDocumentPosition(nav)&Node.DOCUMENT_POSITION_FOLLOWING))issues.push({kind:'dock-nav-order'});
  // Audit every packed group inside the middle. Only the flexible dock's trailing
  // room may grow; its entries, actions and navigation never distribute spare space.
  for (const group of middle.querySelectorAll('[data-part="actions"], [data-region="sysnav"] [data-part="list"]')) {
    const row = [...group.children].filter(visible).filter(node =>
      getComputedStyle(node).position !== 'absolute');
    const before = gaps.length;
    adjacent('middle-' + group.dataset.part, row);
    const allowed = (parseFloat(getComputedStyle(group).columnGap) || 0) + 4;
    for (const entry of gaps.slice(before)) entry.limit = allowed;
  }
  const middleItems = [...middle.children].filter(visible).filter(node =>
    !['absolute', 'fixed'].includes(getComputedStyle(node).position));
  adjacent('middle-items', middleItems);
  if (dock && !arc) {
    const scroller = dock.querySelector('[data-scroller]');
    const actions = dock.querySelector('[data-part="actions"]');
    if (visible(scroller) && visible(actions)) {
      const items = [...scroller.children].filter(visible);
      const visibleEdge = items.map(box).filter(item => item.right <= box(scroller).right + .5)
        .sort((a, b) => b.right - a.right)[0];
      if (visibleEdge && scroller.scrollWidth <= scroller.clientWidth + 1) {
        const entry = gap('middle-dock-actions', visibleEdge, box(actions));
        if (entry > token + 4) issues.push({kind: 'middle-dock-hole', gap: entry, token});
      }
    }
  }
  const controls=[...right.querySelectorAll('[data-scope="window-controls"] button')].filter(visible);
  if(controls.length&&box(controls[0]).left<s.right-.5)issues.push({kind:'search-window-order'});
  const paddingRight=parseFloat(css.paddingRight)||0;
  if(Math.abs((h.right-r.right)/scale-paddingRight)>1)issues.push({kind:'right-edge-detached'});
  if((s.width/scale)>44)issues.push({kind:'search-not-icon',width:s.width/scale});
  const expectedWidth=(header.clientWidth-(parseFloat(css.paddingLeft)||0)-paddingRight)-b.width/scale-r.width/scale-2*token;
  if(Math.abs(m.width/scale-expectedWidth)>4)issues.push({kind:'middle-not-flexible',width:m.width/scale,expected:expectedWidth});
  const overflow=middle.querySelector('[data-destination="overflow"] button');
  const more=document.documentElement.lang.startsWith('tr')?'Di\u011fer':'More';
  if(visible(overflow)&&!overflow.getAttribute('aria-label')?.startsWith(more))issues.push({kind:'overflow-name',expected:more,actual:overflow.getAttribute('aria-label')});
  issues.push(...gaps.filter(g=>g.gap>g.limit).map(g=>({kind:'header-gap',...g})));
  return {gaps,issues,regions:{brand:b,middle:m,right:r,search:s}};
}
